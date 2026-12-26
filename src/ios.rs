use crate::{
    MobileOptions, Platform, checked,
    devices::{self, Device},
    host::{self, HostKind, HostLayout},
    one_file, output, progress,
};
use anyhow::{Context, Result, ensure};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

pub(crate) fn list() -> Result<Vec<Device>> {
    let sims =
        output(Command::new("xcrun").args(["simctl", "list", "devices", "available", "--json"]))?;
    let phones = output(Command::new("xcrun").args(["xcdevice", "list", "--timeout", "2"]))
        .unwrap_or_else(|err| {
            eprintln!("无法列出真机：{err}");
            "[]".into()
        });
    devices::ios(&phones, &sims)
}

fn xcode(layout: &HostLayout, configuration: &str, destination: &str) -> Result<Command> {
    let project = one_file(&layout.project_dir(), "xcodeproj")?;
    let scheme = project.file_stem().context("找不到共享方案")?;
    let mut cmd = Command::new("xcodebuild");
    cmd.current_dir(&layout.host_root)
        .arg("-project")
        .arg(&project)
        .arg("-scheme")
        .arg(scheme)
        .args([
            "-configuration",
            configuration,
            "-destination",
            destination,
            "-derivedDataPath",
        ])
        .arg(layout.derived_data())
        .arg(format!("NSH_APP_ROOT={}", layout.app_root.display()))
        .arg("-disableAutomaticPackageResolution");
    if let Ok(team) = env::var("NSH_IOS_TEAM") {
        cmd.arg(format!("DEVELOPMENT_TEAM={team}"));
    }
    Ok(cmd)
}

// xcodebuild 会缓存 Run Script 的全部输出。只在 CLI 构建时让原生回调将
// Cargo/NSH 输出写入独立文件，避免改变已有工程的脚本和 IDE 构建行为。
#[cfg(unix)]
fn run_xcode(name: &str, mut cmd: Command, verbose: bool) -> Result<()> {
    use std::{
        io::{BufRead, BufReader},
        os::unix::fs::{PermissionsExt, symlink},
        sync::mpsc,
        thread,
        time::Duration,
    };
    let dir = tempfile::tempdir()?;
    let tool = dir.path().join("nsh-build");
    symlink(env::current_exe()?, tool.with_extension("bin"))?;
    // 原生脚本通过 env -i 清空环境，在转发器内恢复外层的 Cargo 颜色设置。
    let color = progress::cargo_color();
    fs::write(
        &tool,
        format!(
            r#"#!/bin/sh
export CARGO_TERM_COLOR={color}
exec "$0.bin" "$@" >>"$0.log" 2>&1
"#
        ),
    )?;
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o700))?;
    let file = fs::File::options()
        .create_new(true)
        .read(true)
        .write(true)
        .open(tool.with_extension("log"))?;
    cmd.arg(format!("NSH_BUILD_BIN={}", tool.display()));
    thread::scope(|scope| {
        let (tx, rx) = mpsc::channel::<()>();
        let tail = scope.spawn(move || -> Result<()> {
            let mut reader = BufReader::new(file);
            let mut bytes = Vec::new();
            let mut done = false;
            loop {
                let n = reader.read_until(b'\n', &mut bytes)?;
                if bytes.ends_with(b"\n") || (done && n == 0 && !bytes.is_empty()) {
                    progress::line(&bytes, verbose)?;
                    bytes.clear();
                }
                if n == 0 {
                    if done {
                        return Ok(());
                    }
                    done = rx.recv_timeout(Duration::from_millis(80))
                        != Err(mpsc::RecvTimeoutError::Timeout);
                }
            }
        });
        let result = progress::stream(name, cmd, verbose);
        drop(tx);
        tail.join().expect("Rust 编译日志线程异常")?;
        result
    })
}

#[cfg(not(unix))]
fn run_xcode(name: &str, mut cmd: Command, verbose: bool) -> Result<()> {
    cmd.arg(format!("NSH_BUILD_BIN={}", env::current_exe()?.display()));
    progress::stream(name, cmd, verbose)
}

fn app_path(layout: &HostLayout, configuration: &str, sdk: &str) -> Result<PathBuf> {
    one_file(
        &layout
            .derived_data()
            .join(format!("Build/Products/{configuration}-{sdk}")),
        "app",
    )
}

fn build_app(
    layout: &HostLayout,
    device: Option<&Device>,
    mode: &str,
    options: MobileOptions,
) -> Result<PathBuf> {
    if let Some(device) = device.filter(|d| d.simulator) {
        let mut boot = Command::new("xcrun");
        boot.args(["simctl", "bootstatus", &device.id, "-b"]);
        progress::stream("等待 iOS 模拟器就绪", boot, options.verbose)?;
        // Xcode 27 使用 DeviceHub，模拟器也可以在没有图形会话的环境中运行。
        let developer = output(Command::new("xcode-select").arg("-p"))?;
        let dir = Path::new(&developer);
        if let Some(gui) = [
            dir.join("Applications/Simulator.app"),
            dir.join("../Applications/DeviceHub.app"),
        ]
        .iter()
        .find(|p| p.exists())
        {
            let _ = Command::new("open")
                .arg(gui)
                .args(["--args", "-CurrentDeviceUDID", &device.id])
                .status();
        }
    }
    let destination =
        device.map_or_else(|| "generic/platform=iOS".into(), |d| format!("id={}", d.id));
    let mut build = xcode(layout, mode, &destination)?;
    if device.is_some_and(|d| d.simulator) {
        build.arg("ONLY_ACTIVE_ARCH=YES");
    }
    if mode == "Release" {
        // 由 Xcode 先提取 dSYM，再剥离并签名。build 仍输出到原来的 Products 目录。
        build.args([
            "DEPLOYMENT_LOCATION=NO",
            "DEBUG_INFORMATION_FORMAT=dwarf-with-dsym",
        ]);
        if options.keep_symbols {
            build.args(["DEPLOYMENT_POSTPROCESSING=NO", "STRIP_INSTALLED_PRODUCT=NO"]);
        } else {
            build.args([
                "DEPLOYMENT_POSTPROCESSING=YES",
                "STRIP_INSTALLED_PRODUCT=YES",
                "STRIP_STYLE=all",
            ]);
        }
    }
    build.arg("build");
    run_xcode(&format!("Xcode · 构建 {mode}"), build, options.verbose)?;
    app_path(
        layout,
        mode,
        if device.is_some_and(|d| d.simulator) {
            "iphonesimulator"
        } else {
            "iphoneos"
        },
    )
}

fn verify_app(layout: &HostLayout, path: &Path) -> Result<String> {
    if layout.kind == HostKind::Managed {
        host::no_links(&layout.app_root, &path.join("Info.plist"))?;
    }
    let field = |key| {
        output(
            Command::new("plutil")
                .args(["-extract", key, "raw", "-o", "-"])
                .arg(path.join("Info.plist")),
        )
    };
    let id = field("CFBundleIdentifier")?;
    if layout.kind == HostKind::Managed {
        let assets = path.join("nsh/app.json");
        host::no_links(&layout.app_root, &assets)?;
        layout.verify_identity(
            &id,
            &field("CFBundleShortVersionString")?,
            &field("CFBundleVersion")?,
            &serde_json::from_slice(&fs::read(assets)?)?,
        )?;
    }
    Ok(id)
}

fn install(layout: &HostLayout, path: &Path, device: &Device, verbose: bool) -> Result<String> {
    let id = verify_app(layout, path)?;
    let mut install = Command::new("xcrun");
    if device.simulator {
        install.args(["simctl", "install", &device.id]);
    } else {
        install.args([
            "devicectl",
            "device",
            "install",
            "app",
            "--device",
            &device.id,
        ]);
    }
    install.arg(path);
    let label = format!("安装 {id}");
    if verbose {
        progress::stream(&label, install, true)?;
    } else {
        progress::phase(&label, || output(&mut install))?;
    }
    Ok(id)
}

pub(crate) fn dev(
    layout: &HostLayout,
    device: &Device,
    options: MobileOptions,
    lock: fs::File,
    _allow_exec: bool,
) -> Result<()> {
    let path = build_app(layout, Some(device), "Debug", options)?;
    let id = install(layout, &path, device, options.verbose)?;
    let mut launch = Command::new("xcrun");
    if device.simulator {
        launch.env("SIMCTL_CHILD_NSH_DEVELOPMENT", "1").args([
            "simctl",
            "launch",
            "--terminate-running-process",
        ]);
        if !options.no_logs {
            launch.arg("--console");
        }
        launch.arg(&device.id);
    } else {
        launch.args([
            "devicectl",
            "device",
            "process",
            "launch",
            "--device",
            &device.id,
            "--terminate-existing",
            "--environment-variables",
            r#"{"NSH_DEVELOPMENT":"1"}"#,
        ]);
        if !options.no_logs {
            launch.arg("--console");
        }
    }
    launch.arg(&id);
    if !options.no_logs {
        println!("› 启动 {id} · 实时日志 · Ctrl+C 结束调试");
        // 用控制台替换 CLI，Shell 会等它处理完 SIGINT 和最后一行日志。构建锁随 exec 关闭。
        #[cfg(unix)]
        if _allow_exec {
            use std::os::unix::process::CommandExt;
            return Err(launch.exec()).context("无法启动 iOS 应用控制台");
        }
        let mut console = launch.spawn().context("无法启动 iOS 应用控制台")?;
        // 控制台会持续占用进程，安装完成后允许在另一个终端重新构建。
        drop(lock);
        let status = console.wait()?;
        ensure!(status.success(), "iOS 应用控制台退出 ({status})");
        return Ok(());
    }
    progress::phase("启动 iOS 应用", || {
        let result = output(&mut launch)?;
        if device.simulator {
            // 无控制台时 simctl 会提前返回，等待 UIKit 启动后再次确认进程存活。
            let pid = result
                .split_whitespace()
                .last()
                .and_then(|v| v.parse::<u32>().ok())
                .filter(|pid| *pid > 0)
                .with_context(|| format!("无法读取模拟器应用 PID，{result}"))?;
            std::thread::sleep(std::time::Duration::from_secs(1));
            checked(Command::new("/bin/kill").arg("-0").arg(pid.to_string()))
                .context("应用在启动时退出，请用 Xcode 查看启动日志")?;
        }
        Ok(())
    })?;
    println!("已启动 {id} · {}", device.label);
    Ok(())
}

pub(crate) fn export_method(
    options: &serde_json::Value,
    require_distribution: bool,
) -> Result<&str> {
    ensure!(
        options
            .get("destination")
            .is_none_or(|dest| dest == "export"),
        "package 仅支持导出本地 IPA，请将 destination 设置为 export"
    );
    let method = options["method"]
        .as_str()
        .context("ExportOptions.plist 缺少 method")?;
    ensure!(
        matches!(
            method,
            "debugging" | "release-testing" | "app-store-connect" | "enterprise"
        ),
        "不支持的 IPA 导出方式 {method}"
    );
    ensure!(
        method != "debugging" || !require_distribution,
        "要求发布签名，请指定 NSH_IOS_EXPORT_OPTIONS"
    );
    Ok(method)
}

pub(crate) fn release(
    root: &Path,
    package: bool,
    device: Option<&Device>,
    options: MobileOptions,
) -> Result<()> {
    let verbose = options.verbose;
    let layout = HostLayout::resolve(root, Platform::Ios, HostKind::Owned)?;
    if !package {
        let path = build_app(&layout, device, "Release", options)?;
        println!("已构建 {}", path.display());
        if let Some(device) = device {
            install(&layout, &path, device, verbose)?;
        }
        return Ok(());
    }
    let mut cmd = xcode(&layout, "Release", "generic/platform=iOS")?;
    let plist = env::var_os("NSH_IOS_EXPORT_OPTIONS")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("platform/ios/ExportOptions.plist"));
    let options = serde_json::from_str(&output(
        Command::new("plutil")
            .args(["-convert", "json", "-o", "-"])
            .arg(&plist),
    )?)?;
    let method = export_method(&options, env::var_os("NSH_REQUIRE_DISTRIBUTION").is_some())?;
    if method == "debugging" {
        eprintln!("Release 使用 Apple 开发签名，只供描述文件允许的设备安装。");
    }
    let dest = root.join("dist/ios").join(method);
    fs::create_dir_all(&dest)?;
    let stage = tempfile::tempdir_in(&dest)?;
    let archive = stage.path().join("App.xcarchive");
    cmd.arg("-archivePath").arg(&archive).arg("archive");
    run_xcode("Xcode · 归档 Release", cmd, verbose)?;
    let export = tempfile::tempdir_in(&dest)?;
    let mut cmd = Command::new("xcodebuild");
    cmd.args(["-exportArchive", "-archivePath"])
        .arg(&archive)
        .arg("-exportPath")
        .arg(export.path())
        .arg("-exportOptionsPlist")
        .arg(plist);
    progress::stream(&format!("Xcode · 导出 IPA ({method})"), cmd, verbose)?;
    let file = one_file(export.path(), "ipa")?;
    progress::phase("校验 IPA 签名和 dSYM", || {
        crate::artifacts::ios(&archive, &file)
    })?;
    let name = file.file_name().context("缺少 IPA 文件名")?;
    fs::rename(&file, stage.path().join(name))?;
    crate::publish(stage.path(), &dest)?;
    println!(
        "已导出 {method} 签名的 {}，符号保存在 {}",
        dest.join(name).display(),
        dest.join("App.xcarchive/dSYMs").display()
    );
    Ok(())
}

#[cfg(test)]
#[test]
#[ignore = "需要 NSH_TEST_APP、NSH_BUILD_BIN 和 Xcode，无安装"]
fn managed_simulator_debug() -> Result<()> {
    let app = PathBuf::from(env::var_os("NSH_TEST_APP").context("请指定测试应用")?);
    let layout = HostLayout::resolve(&app, Platform::Ios, HostKind::Managed)?;
    let _lock = crate::platform_lock(&layout.app_root, layout.platform)?;
    layout.materialize()?;
    let mut cmd = xcode(&layout, "Debug", "generic/platform=iOS Simulator")?;
    cmd.arg("CODE_SIGNING_ALLOWED=NO")
        .arg(format!("NSH_BUILD_BIN={}", env::var("NSH_BUILD_BIN")?))
        .arg("build");
    checked(&mut cmd)?;
    let path = app_path(&layout, "Debug", "iphonesimulator")?;
    println!("{} · {}", verify_app(&layout, &path)?, path.display());
    ensure!(!app.join("platform/ios").exists(), "不应生成自有工程");
    Ok(())
}
