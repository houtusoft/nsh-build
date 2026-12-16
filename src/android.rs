use crate::{
    MobileOptions,
    devices::{self, Device},
    nsh, one_file, output, progress,
};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

pub(crate) fn adb() -> Command {
    for key in ["ANDROID_HOME", "ANDROID_SDK_ROOT"] {
        if let Some(dir) = env::var_os(key) {
            let exe = PathBuf::from(dir)
                .join("platform-tools")
                .join(if cfg!(windows) { "adb.exe" } else { "adb" });
            if exe.is_file() {
                return Command::new(exe);
            }
        }
    }
    Command::new("adb")
}

pub(crate) fn list() -> Result<Vec<Device>> {
    let data = output(adb().args(["devices", "-l"]))?;
    if data.lines().any(|l| l.contains("unauthorized")) {
        eprintln!("部分设备尚未授权，请在手机上允许 USB 调试。");
    }
    Ok(devices::android(&data))
}

fn gradle(root: &Path) -> Result<Command> {
    let project = root.join("platform/android");
    let mut cmd = Command::new(project.join(if cfg!(windows) {
        "gradlew.bat"
    } else {
        "gradlew"
    }));
    cmd.env("NSH_BUILD_BIN", env::current_exe()?)
        .env("CARGO_TERM_COLOR", progress::cargo_color())
        .current_dir(project)
        .args(["--console=plain", "--max-workers=4"]);
    Ok(cmd)
}

fn apk(root: &Path, mode: &str) -> Result<(PathBuf, String)> {
    let dir = root
        .join("platform/android/app/build/outputs/apk")
        .join(mode);
    let meta: Value = serde_json::from_slice(&fs::read(dir.join("output-metadata.json"))?)?;
    let app_id = meta["applicationId"].as_str().context("APK 缺少应用 ID")?;
    let files = meta["elements"].as_array().context("缺少 APK 产物")?;
    ensure!(
        files.len() == 1,
        "请选择单个通用 APK，当前生成了 {} 个产物",
        files.len()
    );
    let file = dir.join(files[0]["outputFile"].as_str().context("APK 缺少文件名")?);
    ensure!(file.is_file(), "{} 不存在", file.display());
    Ok((file, app_id.into()))
}

fn install(device: &Device, file: &Path, id: &str, verbose: bool) -> Result<()> {
    let mut install = adb();
    install.args(["-s", &device.id, "install", "-r"]).arg(file);
    progress::stream(&format!("安装 {id}"), install, verbose)
}

// 冷启动崩溃时进程可能已经消失。仅在能确认本次启动时间和应用 UID 时补取日志。
fn startup_log(device: &Device, id: &str, since: &str) -> Option<String> {
    let packages = output(adb().args([
        "-s", &device.id, "shell", "cmd", "package", "list", "packages", "-U", id,
    ]))
    .ok()?;
    let exact = format!("package:{id} uid:");
    let uid = packages
        .lines()
        .find_map(|s| s.strip_prefix(&exact)?.parse::<u32>().ok())?;
    let log = output(adb().args([
        "-s",
        &device.id,
        "logcat",
        "-d",
        "-v",
        "brief",
        &format!("--uid={uid}"),
        "-T",
        since,
        "nsh:I",
        "AndroidRuntime:E",
        "*:W",
    ]))
    .ok()?;
    (!log.is_empty()).then_some(log)
}

pub(crate) fn dev(
    root: &Path,
    device: &Device,
    options: MobileOptions,
    lock: fs::File,
) -> Result<()> {
    let target = || {
        let mut cmd = adb();
        cmd.args(["-s", &device.id]);
        cmd
    };
    let abi = progress::phase("读取设备架构", || {
        output(target().args(["shell", "getprop", "ro.product.cpu.abi"]))
    })?;
    nsh::abi(&abi)?;
    let mut build = gradle(root)?;
    build
        .arg(":app:assembleDebug")
        .arg(format!("-Pnsh.devAbi={abi}"));
    progress::stream(
        &format!("Gradle · 构建 Debug ({abi})"),
        build,
        options.verbose,
    )?;
    let (file, id) = apk(root, "debug")?;
    install(device, &file, &id, options.verbose)?;
    let component = format!("{id}/com.longbridge.nsh.AppActivity");
    // 使用设备时间回放本次冷启动的日志，避免清空设备上已有的日志。
    let since = if options.no_logs {
        None
    } else {
        output(target().args(["shell", "date", "+%s.%3N"]))
            .ok()
            .filter(|s| {
                s.split_once('.').is_some_and(|(sec, ms)| {
                    sec.parse::<u64>().is_ok() && ms.parse::<u32>().is_ok()
                })
            })
    };
    let launch = progress::phase("启动 Android 应用", || {
        let result = output(target().args(["shell", "am", "start", "-W", "-S", "-n", &component]))?;
        ensure!(
            result.contains("Status: ok") && !result.contains("Error:"),
            "启动失败\n{result}"
        );
        std::thread::sleep(Duration::from_millis(1500));
        let pid = output(target().args(["shell", "pidof", &id]))
            .context("应用已退出，请检查 adb logcat")?;
        pid.parse::<u32>().context("无法识别 Android 应用 PID")
    });
    if launch.is_err()
        && let Some(log) = since
            .as_deref()
            .and_then(|time| startup_log(device, &id, time))
    {
        eprintln!("{log}");
    }
    let pid = launch?;
    println!("已启动 {id} · PID {pid} · {}", device.label);
    drop(lock);
    if options.no_logs {
        return Ok(());
    }
    let mut logs = target();
    logs.args(["logcat", "-v", "brief"])
        .arg(format!("--pid={pid}"));
    if let Some(time) = since {
        logs.args(["-T", &time]);
    }
    if !options.verbose {
        logs.args(["nsh:I", "AndroidRuntime:E", "libc:F", "*:S"]);
    }
    println!("› 实时日志 · Ctrl+C 停止监听");
    let mut child = logs.spawn().context("无法启动 adb logcat")?;
    loop {
        std::thread::sleep(Duration::from_millis(1200));
        if let Some(status) = child.try_wait()? {
            ensure!(status.success(), "adb logcat 退出 ({status})");
            return Ok(());
        }
        if !output(target().args(["shell", "pidof", &id])).is_ok_and(|s| s == pid.to_string()) {
            let _ = child.kill();
            child.wait()?;
            println!("› 应用进程 {pid} 已结束或设备已断开");
            return Ok(());
        }
    }
}

pub(crate) fn release(
    root: &Path,
    package: bool,
    device: Option<&Device>,
    verbose: bool,
) -> Result<()> {
    let local = env::var("NSH_ANDROID_KEYSTORE")
        .unwrap_or_default()
        .trim()
        .is_empty();
    if local {
        ensure!(
            env::var_os("NSH_REQUIRE_DISTRIBUTION").is_none(),
            "要求发布签名，请先配置 NSH_ANDROID_KEYSTORE"
        );
        eprintln!("注意：Release 使用本机开发签名，仅供本地验收，不可上架。");
    }
    let mut cmd = gradle(root)?;
    cmd.arg(":app:assembleRelease");
    if package {
        cmd.arg(":app:bundleRelease");
    }
    progress::stream(
        if package {
            "Gradle · 构建 Release APK 和 AAB"
        } else {
            "Gradle · 构建 Release APK"
        },
        cmd,
        verbose,
    )?;
    let (file, id) = apk(root, "release")?;
    println!("已构建 {id} · {}", file.display());
    if let Some(device) = device {
        install(device, &file, &id, verbose)?;
    }
    if package {
        let outputs = root.join("platform/android/app/build/outputs");
        let bundle = one_file(&outputs.join("bundle/release"), "aab")?;
        let dest = root
            .join("dist/android")
            .join(if local { "local" } else { "distribution" });
        fs::create_dir_all(&dest)?;
        let stage = tempfile::tempdir_in(&dest)?;
        fs::copy(file, stage.path().join("app-release.apk"))?;
        fs::copy(bundle, stage.path().join("app-release.aab"))?;
        let symbols = outputs.join("native-debug-symbols/release/native-debug-symbols.zip");
        fs::copy(&symbols, stage.path().join("native-debug-symbols.zip"))
            .with_context(|| format!("缺少原生符号 {}", symbols.display()))?;
        let jni = root.join("platform/android/app/build/generated/nsh/release/jniLibs");
        progress::phase("校验 APK、AAB 和原生调试符号", || {
            crate::artifacts::android(&jni, stage.path(), &id)
        })?;
        crate::publish(stage.path(), &dest)?;
        println!("APK、AAB 和调试符号已导出至 {}", dest.display());
    }
    Ok(())
}
