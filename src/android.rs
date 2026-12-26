use crate::{
    MobileOptions, Platform,
    devices::{self, Device},
    host::{self, HostKind, HostLayout},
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

fn gradle(layout: &HostLayout) -> Result<Command> {
    let project = layout.project_dir();
    let mut cmd = Command::new(project.join(if cfg!(windows) {
        "gradlew.bat"
    } else {
        "gradlew"
    }));
    #[cfg(not(test))]
    cmd.env("NSH_BUILD_BIN", env::current_exe()?);
    #[cfg(test)]
    cmd.env("NSH_BUILD_BIN", env::var("NSH_BUILD_BIN")?);
    cmd.env("CARGO_TERM_COLOR", progress::cargo_color())
        .current_dir(project)
        .arg(format!("-Pnsh.appRoot={}", layout.app_root.display()))
        .args(["--console=plain", "--max-workers=4"]);
    Ok(cmd)
}

struct Apks {
    universal: PathBuf,
    by_abi: std::collections::BTreeMap<String, PathBuf>,
    id: String,
}

fn read_apks(dir: &Path, meta: &Value, split: bool) -> Result<Apks> {
    let id = meta["applicationId"]
        .as_str()
        .context("APK 缺少应用 ID")?
        .into();
    let files = meta["elements"].as_array().context("缺少 APK 产物")?;
    let mut universal = None;
    let mut by_abi = std::collections::BTreeMap::new();
    for file in files {
        let name = file["outputFile"].as_str().context("APK 缺少文件名")?;
        ensure!(
            Path::new(name).file_name() == Some(name.as_ref()) && name.ends_with(".apk"),
            "无效的 APK 文件名"
        );
        let path = dir.join(name);
        let filters = match file.get("filters") {
            None if !split && files.len() == 1 => &[][..],
            Some(Value::Array(items)) => items.as_slice(),
            _ => anyhow::bail!("APK 缺少有效的过滤条件"),
        };
        match filters {
            [] => ensure!(universal.replace(path).is_none(), "存在多个通用 APK"),
            [filter] if split && filter["filterType"] == "ABI" => {
                let abi = filter["value"].as_str().context("缺少 APK 架构")?;
                nsh::abi(abi)?;
                ensure!(
                    by_abi.insert(abi.to_owned(), path).is_none(),
                    "重复的 {abi} APK"
                );
            }
            _ => anyhow::bail!("不支持的 APK 分包条件 {filters:?}"),
        }
    }
    ensure!(
        !split || !by_abi.is_empty(),
        "缺少分架构 APK，请运行 nsh-build upgrade android 更新接入脚本"
    );
    Ok(Apks {
        universal: universal.context("缺少通用 APK")?,
        by_abi,
        id,
    })
}

fn apks(layout: &HostLayout, mode: &str, split: bool) -> Result<Apks> {
    let dir = layout.android_outputs().join("apk").join(mode);
    let metadata = dir.join("output-metadata.json");
    if layout.kind == HostKind::Managed {
        host::no_links(&layout.app_root, &metadata)?;
    }
    let files = read_apks(&dir, &serde_json::from_slice(&fs::read(metadata)?)?, split)?;
    for file in std::iter::once(&files.universal).chain(files.by_abi.values()) {
        if layout.kind == HostKind::Managed {
            host::no_links(&layout.app_root, file)?;
        }
        ensure!(file.is_file(), "{} 不存在", file.display());
    }
    Ok(files)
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

fn aapt2() -> Command {
    let tool = if cfg!(windows) { "aapt2.exe" } else { "aapt2" };
    for sdk in ["ANDROID_HOME", "ANDROID_SDK_ROOT"]
        .into_iter()
        .filter_map(env::var_os)
    {
        let Ok(versions) = fs::read_dir(PathBuf::from(sdk).join("build-tools")) else {
            continue;
        };
        let latest = versions
            .flatten()
            .filter_map(|entry| {
                let path = entry.path().join(tool);
                let version = entry
                    .file_name()
                    .to_str()?
                    .split('.')
                    .map(str::parse::<u32>)
                    .collect::<Result<Vec<_>, _>>()
                    .ok()?;
                path.is_file().then_some((version, path))
            })
            .max();
        if let Some((_, path)) = latest {
            return Command::new(path);
        }
    }
    Command::new(tool)
}

fn build_debug(layout: &HostLayout, abi: &str, verbose: bool) -> Result<(PathBuf, String)> {
    nsh::abi(abi)?;
    let mut build = gradle(layout)?;
    build
        .arg(":app:assembleDebug")
        .arg(format!("-Pnsh.devAbi={abi}"));
    progress::stream(&format!("Gradle · 构建 Debug ({abi})"), build, verbose)?;
    let Apks {
        universal: file,
        id,
        ..
    } = apks(layout, "debug", false)?;
    if layout.kind == HostKind::Managed {
        // Gradle 输出清单可能仍指向上一次构建的 APK，安装前再直接检查包内 Manifest。
        let badging = output(aapt2().args(["dump", "badging"]).arg(&file))
            .context("无法读取 APK 身份，请检查 Android SDK Build Tools 的 aapt2")?;
        let package = badging
            .lines()
            .find_map(|line| line.strip_prefix("package: "))
            .context("aapt2 未返回 APK 身份")?;
        let field = |key: &str| {
            package
                .split_ascii_whitespace()
                .find_map(|item| {
                    let (name, value) = item.split_once('=')?;
                    if name != key {
                        return None;
                    }
                    value.strip_prefix('\'')?.strip_suffix('\'')
                })
                .with_context(|| format!("APK 身份缺少 {key}"))
        };
        ensure!(field("name")? == id, "APK 身份与 Gradle 产物清单不一致");
        let mut apk = zip::ZipArchive::new(fs::File::open(&file)?)?;
        layout.verify_identity(
            &id,
            field("versionName")?,
            field("versionCode")?,
            &serde_json::from_reader(apk.by_name("assets/nsh/app.json")?)?,
        )?;
        let lib = format!("lib/{abi}/libnsh.so");
        ensure!(apk.by_name(&lib)?.size() > 0, "APK 缺少 {lib}");
        for name in apk.file_names() {
            let name = name?;
            ensure!(
                !name.ends_with("/libnsh.so") || name == lib,
                "APK 与设备 ABI 不一致"
            );
        }
    }
    Ok((file, id))
}

pub(crate) fn dev(
    layout: &HostLayout,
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
    let (file, id) = build_debug(layout, &abi, options.verbose)?;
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
    options: MobileOptions,
) -> Result<()> {
    let verbose = options.verbose;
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
    let layout = HostLayout::resolve(root, Platform::Android, HostKind::Owned)?;
    let mut cmd = gradle(&layout)?;
    if package || options.keep_symbols {
        let script = fs::read_to_string(layout.project_dir().join("nsh/mobile.gradle"))?;
        let flag = if package {
            "nsh.splitApks"
        } else {
            "nsh.keepSymbols"
        };
        ensure!(
            script.contains(flag),
            "当前接入脚本不支持 {flag}，请执行 {}",
            crate::project::upgrade_command(&env::current_dir()?, root, Platform::Android)
        );
        cmd.arg(format!("-P{flag}=true"));
    }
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
    let Apks {
        universal: file,
        id,
        by_abi,
    } = apks(&layout, "release", package)?;
    println!("已构建 {id} · {}", file.display());
    if let Some(device) = device {
        install(device, &file, &id, verbose)?;
    }
    if package {
        let outputs = layout.android_outputs();
        let bundle = one_file(&outputs.join("bundle/release"), "aab")?;
        let dest = root
            .join("dist/android")
            .join(if local { "local" } else { "distribution" });
        fs::create_dir_all(&dest)?;
        let stage = tempfile::tempdir_in(&dest)?;
        fs::copy(file, stage.path().join("app-release.apk"))?;
        for (abi, path) in &by_abi {
            fs::copy(path, stage.path().join(format!("app-{abi}-release.apk")))?;
        }
        fs::copy(bundle, stage.path().join("app-release.aab"))?;
        let symbols = outputs.join("native-debug-symbols/release/native-debug-symbols.zip");
        fs::copy(&symbols, stage.path().join("native-debug-symbols.zip"))
            .with_context(|| format!("缺少原生符号 {}", symbols.display()))?;
        let jni = root.join("platform/android/app/build/generated/nsh/release/jniLibs");
        progress::phase("校验 APK、AAB 和原生调试符号", || {
            crate::artifacts::android(&jni, stage.path(), &id, by_abi.len())
        })?;
        crate::publish(stage.path(), &dest)?;
        println!(
            "通用 APK、{} 个分架构 APK、AAB 和调试符号已导出至 {}",
            by_abi.len(),
            dest.display()
        );
    }
    Ok(())
}

#[cfg(test)]
#[test]
#[ignore = "需要 NSH_TEST_APP、NSH_BUILD_BIN 和 Android SDK，无安装"]
fn managed_android_debug() -> Result<()> {
    let app = PathBuf::from(env::var_os("NSH_TEST_APP").context("请指定测试应用")?);
    let layout = HostLayout::resolve(&app, Platform::Android, HostKind::Managed)?;
    let _lock = crate::platform_lock(&layout.app_root, layout.platform)?;
    layout.materialize()?;
    let (apk, id) = build_debug(&layout, "arm64-v8a", true)?;
    println!("{id} · {}", apk.display());
    ensure!(!app.join("platform/android").exists(), "不应生成自有工程");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn apk_filters_identify_outputs_independently_of_order_and_name() {
        let dir = Path::new("out");
        let meta = json!({"applicationId":"test", "elements":[
            {"outputFile":"one.apk","filters":[{"filterType":"ABI","value":"arm64-v8a"}]},
            {"outputFile":"all.apk","filters":[]},
            {"outputFile":"two.apk","filters":[{"filterType":"ABI","value":"x86_64"}]}
        ]});
        let apks = read_apks(dir, &meta, true).unwrap();
        assert_eq!(apks.universal, dir.join("all.apk"));
        assert_eq!(apks.by_abi["arm64-v8a"], dir.join("one.apk"));
        assert_eq!(apks.by_abi["x86_64"], dir.join("two.apk"));
        assert!(read_apks(dir, &meta, false).is_err());
    }

    #[test]
    fn incomplete_or_ambiguous_apks_are_not_exported() {
        let all = json!({"outputFile":"all.apk","filters":[]});
        let arm =
            json!({"outputFile":"one.apk","filters":[{"filterType":"ABI","value":"arm64-v8a"}]});
        for files in [
            json!([all]),
            json!([arm]),
            json!([all, arm, arm]),
            json!([all, all, arm]),
            json!([all, arm, {"outputFile":"../bad.apk","filters":[]}]),
            json!([all, arm, {"outputFile":"other.apk","filters":[{"filterType":"DENSITY","value":"mdpi"}]}]),
        ] {
            let meta = json!({"applicationId":"test", "elements":files});
            assert!(read_apks(Path::new("out"), &meta, true).is_err(), "{meta}");
        }
    }
}
