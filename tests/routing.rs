#![cfg(unix)]
use std::{fs, os::unix::fs::PermissionsExt, process::Command};
fn fixture() -> (tempfile::TempDir, Command) {
    let t = tempfile::tempdir().unwrap();
    let root = t.path();
    fs::create_dir(root.join("sub")).unwrap();
    fs::write(
        root.join("nsh.json"),
        r#"{"name":"Example","id":"org.example.app","version":"1.0.0","build":1,"rust":"app"}"#,
    )
    .unwrap();
    let nsh = root.join("nsh");
    fs::write(&nsh,"#!/bin/sh\nif [ \"$1\" = --version ]; then echo 'nsh 0.10.1'; exit 0;fi\nprintf '%s ' \"$@\";exit 37\n").unwrap();
    fs::set_permissions(&nsh, fs::Permissions::from_mode(0o755)).unwrap();
    let mut cli = Command::new(env!("CARGO_BIN_EXE_nsh-build"));
    cli.current_dir(root.join("sub"))
        .env("PATH", format!("{}:/usr/bin:/bin", root.display()));
    (t, cli)
}
#[test]
fn desktop_target_matrix() {
    for (argv, expected) in [
        ("dev", "run "),
        ("run mac", "run --target macos "),
        ("dev gpui", "run --target gpui "),
        ("dev --fps", "run --fps "),
        ("build win", "package --target windows "),
        (
            "package linux -- --format deb",
            "package --target linux --format deb ",
        ),
    ] {
        let (_t, mut c) = fixture();
        let o = c.args(argv.split_whitespace()).output().unwrap();
        assert_eq!(o.status.code(), Some(37), "{o:?}");
        assert_eq!(String::from_utf8_lossy(&o.stdout), expected);
    }
}
#[test]
fn desktop_announces_target_without_echoing_forwarded_arguments() {
    for (args, action, target) in [
        ("dev", "run", std::env::consts::OS),
        ("build win", "package", "windows"),
        ("package linux", "package", "linux"),
    ] {
        let (_t, mut cli) = fixture();
        let out = cli
            .args(args.split_whitespace())
            .args(["--", "--verbose", "--name", "private-value"])
            .output()
            .unwrap();
        let log = String::from_utf8_lossy(&out.stderr);
        assert!(
            log.contains(&format!("nsh {action}")) && log.contains(target),
            "{log:?}"
        );
        assert!(!log.contains("private-value") && !log.contains('\x1b'));
        assert!(out.stdout.ends_with(b"--verbose --name private-value "));
        assert_eq!(out.status.code(), Some(37));
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn desktop_waits_only_until_first_terminal_output() {
    use std::{fs::File, io::Read};
    let (t, mut cli) = fixture();
    fs::write(
        t.path().join("nsh"),
        r#"#!/bin/sh
test -t 2 || exit 1
sleep 4
printf '\r\033[32mBuilding\033[0m' >&2
sleep 1
printf 'result'
exit 37
"#,
    )
    .unwrap();
    let tty = nix::pty::openpty(None, None).unwrap();
    let out = cli
        .arg("dev")
        .env("TERM", "xterm")
        .stderr(tty.slave)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(37));
    assert_eq!(out.stdout, b"result");
    // 保留 cli 的写端，避免 macOS 关闭终端时丢弃还没读出的末尾字节。
    let mut reader = File::from(tty.master);
    use nix::fcntl::{FcntlArg, OFlag, fcntl};
    fcntl(&reader, FcntlArg::F_SETFL(OFlag::O_NONBLOCK)).unwrap();
    let mut buf = Vec::new();
    let error = reader.read_to_end(&mut buf).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::WouldBlock);
    let log = String::from_utf8(buf).unwrap();
    assert!(
        log.starts_with("› nsh run") && log.contains("3s"),
        "{log:?}"
    );
    assert!(
        log.ends_with("\r\x1b[2K\r\x1b[32mBuilding\x1b[0m"),
        "{log:?}"
    );
}

#[test]
fn reject_override() {
    for args in [
        "build --target linux",
        "dev ios --fps",
        "dev android --no-install",
        "dev ios --keep-symbols",
        "package android --keep-symbols",
        "build ios --no-logs",
        "package android --no-install",
        "build gpui",
        "package gpui",
        "--project-root . dev",
        "native ios --protocol 2",
    ] {
        let (_t, mut c) = fixture();
        let o = c.args(args.split_whitespace()).output().unwrap();
        assert!(!o.status.success());
        assert_ne!(o.status.code(), Some(37));
    }
}
#[test]
fn desktop_only() {
    let (_t, mut c) = fixture();
    assert!(c.arg("doctor").output().unwrap().status.success());
}
#[test]
fn template_protocol() {
    for os in ["android", "ios"] {
        let (t, mut c) = fixture();
        let out = c.args(["init", os]).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        let p = t.path().join("platform").join(os);
        assert!(
            fs::read_to_string(p.join("nsh/manifest.json"))
                .unwrap()
                .contains("nativeProtocol")
        );
        let hook = fs::read_to_string(p.join(if os == "ios" {
            "nsh/build.sh"
        } else {
            "nsh/mobile.gradle"
        }))
        .unwrap();
        assert!(
            hook.contains("NSH_BUILD_BIN")
                && hook.contains("--protocol")
                && !hook.contains("tools/Cargo")
        );
        assert!(!c.output().unwrap().status.success());
    }
}
#[test]
fn native_protocol_mismatch_preserves_output() {
    let (t, mut c) = fixture();
    let output = t.path().join("DerivedSources/NshMobile");
    fs::create_dir_all(&output).unwrap();
    fs::write(output.join("sentinel"), "keep").unwrap();
    let o = c
        .args([
            "native",
            "ios",
            "--protocol",
            "9",
            "--mode",
            "debug",
            "--id",
            "org.example.demo",
            "--version-name",
            "1.0.0",
            "--build-number",
            "1",
            "--arch",
            "arm64",
            "--sdk",
            "iphonesimulator",
            "--output-dir",
        ])
        .arg(&output)
        .output()
        .unwrap();
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("协议"));
    assert_eq!(fs::read(output.join("sentinel")).unwrap(), b"keep");
    assert!(!t.path().join(".nsh").exists());
}
#[test]
fn managed_callbacks_use_app_root() {
    let (t, mut cli) = fixture();
    let root = t.path();
    assert!(cli.args(["init", "ios"]).output().unwrap().status.success());
    let fake = root.join("my tool");
    fs::write(
        &fake,
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$HOME/record\"\nexit 39\n",
    )
    .unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    let mut sh = Command::new("sh");
    sh.arg(root.join("platform/ios/nsh/build.sh"))
        .env("HOME", root)
        .env("NSH_BUILD_BIN", &fake)
        .env("SRCROOT", root.join("platform/ios"))
        .env("CONFIGURATION", "Debug")
        .env("PLATFORM_NAME", "iphonesimulator")
        .env("ARCHS", "arm64")
        .env("DERIVED_FILE_DIR", root)
        .env("INFOPLIST_FILE", root.join("NshMobile/Info.plist"))
        .env(
            "CODE_SIGN_ENTITLEMENTS",
            root.join("NshMobile/App.entitlements"),
        )
        .env(
            "OTHER_LDFLAGS",
            format!("@{}/NshMobile/link.rsp", root.display()),
        )
        .env("TMPDIR", root);
    for name in [
        "USER",
        "DEVELOPER_DIR",
        "IPHONEOS_DEPLOYMENT_TARGET",
        "PRODUCT_BUNDLE_IDENTIFIER",
        "MARKETING_VERSION",
        "CURRENT_PROJECT_VERSION",
    ] {
        sh.env(name, "placeholder");
    }
    assert_eq!(sh.output().unwrap().status.code(), Some(39));
    assert!(
        fs::read_to_string(root.join("record"))
            .unwrap()
            .contains("native\nios\n--protocol\n2\n--host-root\n")
    );
    let app = root.join("应用 根");
    fs::create_dir(&app).unwrap();
    assert_eq!(
        sh.env("NSH_APP_ROOT", &app).output().unwrap().status.code(),
        Some(39)
    );
    let args = fs::read_to_string(root.join("record")).unwrap();
    assert_eq!(args.lines().nth(1), app.to_str());
    assert_eq!(args.lines().nth(7), root.canonicalize().unwrap().to_str());
    let mut legacy = Command::new("sh");
    legacy.arg(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/template2/build.sh"
    ));
    for (key, val) in sh.get_envs() {
        legacy.env(key, val.unwrap());
    }
    assert_eq!(legacy.output().unwrap().status.code(), Some(39));
    assert!(
        fs::read_to_string(root.join("record"))
            .unwrap()
            .starts_with("native\nios\n--protocol\n1\n--mode\ndebug\n")
    );
    let o = sh
        .env("NSH_BUILD_BIN", root.join("missing"))
        .output()
        .unwrap();
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("NSH_BUILD_BIN"));
}
#[test]
fn no_platform_forwards_explicit_help() {
    let (_t, mut cli) = fixture();
    let o = cli.args(["dev", "--", "--help"]).output().unwrap();
    assert_eq!(o.status.code(), Some(37), "{o:?}");
    assert_eq!(o.stdout, b"run --help ");
    assert!(o.stderr.is_empty());
}

// 仅替换外部 SDK，实际运行 CLI、选择设备、读取产物并检查终端输出和退出状态。
fn mobile_cli(verb: &str, os: &str, extra: &[&str], fail: bool) -> std::process::Output {
    use std::{io::Write, process::Stdio};
    let (t, mut cli) = fixture();
    let root = t.path();
    let init = Command::new(cli.get_program())
        .current_dir(root)
        .env("PATH", format!("{}:/usr/bin:/bin", root.display()))
        .args(["init", os])
        .output()
        .unwrap();
    assert!(init.status.success(), "{init:?}");
    let tool = |name: &str, source: &str| {
        let path = root.join(name);
        fs::write(&path, format!("#!/bin/sh\nset -eu\n{source}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    };
    if os == "ios" {
        tool(
            "xcrun",
            r#"case "$*" in
            'simctl list devices available --json') echo '{"devices":{}}';;
            'xcdevice list --timeout 2') echo '[{"platform":"com.apple.platform.iphoneos","available":true,"simulator":false,"identifier":"A","name":"Phone"}]';;
            'devicectl device install app '*) echo Installed;;
            'devicectl device process launch '*--console*) echo 'Rust [ios]';;
            'devicectl device process launch '*) echo Detached;;
            *) exit 9;; esac"#,
        );
        tool(
            "xcodebuild",
            r#"case " $* " in *' -quiet '*) exit 0;; esac
            echo '    export BUILD_PATH=ignored'
            echo '    ONLY_ACTIVE_ARCH = YES'
            echo '    Provisioning Profile: "Example"'
            echo '                          (00000000-1111-2222-3333-444444444444)'
            echo 'WriteAuxiliaryFile /sample/target/mobile/ios/Build/ignore.rsp'
            echo 'Ld /sample/target/mobile/ios/Build/Example.app/Example normal'
            echo '/sample/target/mobile/ios/Build/main.swift:1:2: warning: missing docs'
            echo '   Compiling my_crate v1.0'
            if [ "$FAIL" = 1 ]; then echo 'error[E0308]: mismatched types' >&2; exit 65; fi
            echo '** BUILD SUCCEEDED **'"#,
        );
        tool(
            "plutil",
            r#"case "$*" in *-convert*) echo '{"method":"debugging"}';; *) echo org.example.app.nshdebug;; esac"#,
        );
        fs::create_dir_all(
            root.join("target/mobile/ios/Build/Products/Release-iphoneos/Example.app"),
        )
        .unwrap();
        fs::create_dir_all(
            root.join("target/mobile/ios/Build/Products/Debug-iphoneos/Example.app"),
        )
        .unwrap();
    } else {
        cli.env_remove("ANDROID_HOME")
            .env_remove("ANDROID_SDK_ROOT");
        tool(
            "adb",
            r#"case "$*" in
            'devices -l') echo 'A device model:Pixel';;
            '-s A shell getprop '*) echo arm64-v8a;;
            '-s A install -r '*) echo Success;;
            '-s A shell am start '*) echo 'Status: ok';;
            '-s A shell pidof org.example.app.nshdebug') if [ "$FAIL" = 1 ]; then exit 1; fi; echo 4321;;
            '-s A shell cmd package list packages -U org.example.app.nshdebug') echo 'package:org.example.app.nshdebug.test uid:10005';echo 'package:org.example.app.nshdebug uid:10006';;
            '-s A logcat '*--uid=10006*' -T 1797359525.582'*) echo 'panic in app startup';;
            '-s A shell date '*) echo 1797359525.582;;
            '-s A logcat '*--pid=4321*) echo 'Rust [android]';;
            *) exit 9;; esac"#,
        );
        tool(
            "platform/android/gradlew",
            r#"echo '> Task :app:compileNsh'
            if [ "$FAIL" = 1 ]; then case "$*" in *Release*) echo 'error[E0308]: mismatched types' >&2; exit 1;; esac; fi"#,
        );
        let apk = root
            .join("platform/android/app/build/outputs/apk")
            .join(if verb == "dev" { "debug" } else { "release" });
        fs::create_dir_all(&apk).unwrap();
        fs::write(apk.join("output-metadata.json"),r#"{"applicationId":"org.example.app.nshdebug","elements":[{"outputFile":"example.apk"}]}"#).unwrap();
        fs::write(apk.join("example.apk"), []).unwrap();
    }
    let mut child = cli
        .args([verb, os])
        .args(extra)
        .env_remove("NSH_IOS_EXPORT_OPTIONS")
        .env_remove("NSH_REQUIRE_DISTRIBUTION")
        .env_remove("NSH_ANDROID_KEYSTORE")
        .env("FAIL", if fail { "1" } else { "0" })
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"1\n").unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn dev_streams_device_logs_and_can_detach() {
    for os in ["ios", "android"] {
        let out = mobile_cli("dev", os, &[], false);
        let log = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && log.contains(&format!("Rust [{os}]")),
            "{out:?}"
        );
        assert!(!log.contains('\x1b') && !log.contains("BUILD_PATH=ignored"));
        if os == "ios" {
            assert!(
                !log.contains("ignore.rsp")
                    && !log.contains("Build/Example.app/Example")
                    && !log.contains("ONLY_ACTIVE_ARCH = YES")
                    && !log.contains("00000000-1111-2222-3333-444444444444"),
                "{log}"
            );
            assert!(
                log.contains("链接") && log.contains("main.swift:1:2: warning: missing docs"),
                "{log}"
            );
        }
        let out = mobile_cli("dev", os, &["--no-logs"], false);
        assert!(out.status.success(), "{out:?}");
        let log = String::from_utf8_lossy(&out.stdout);
        assert!(!log.contains("Rust [") && log.contains("已启动"), "{log}");
    }
}

#[test]
fn ios_build_failure_shows_cargo_diagnostics_and_skips_install() {
    let out = mobile_cli("dev", "ios", &[], true);
    let log = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        !out.status.success()
            && log.contains("Compiling my_crate")
            && log.contains("error[E0308]")
            && !log.contains("Installed"),
        "{log}"
    );
}

#[test]
fn verbose_includes_full_build_output() {
    let out = mobile_cli("dev", "ios", &["--verbose", "--no-logs"], false);
    assert!(
        out.status.success()
            && String::from_utf8_lossy(&out.stdout).contains("BUILD_PATH=ignored")
            && String::from_utf8_lossy(&out.stdout)
                .contains("00000000-1111-2222-3333-444444444444"),
        "{out:?}"
    );
}

#[test]
fn release_build_supports_headless_and_opt_out_on_both_platforms() {
    for os in ["ios", "android"] {
        for args in [
            &[][..],
            &["--no-install", "--verbose"],
            &["--keep-symbols", "--no-install"],
        ] {
            let out = mobile_cli("build", os, args, false);
            let log = String::from_utf8_lossy(&out.stdout);
            assert!(
                out.status.success()
                    && log.contains("已构建")
                    && !log.contains("选择设备")
                    && !log.contains("安装 "),
                "{out:?}"
            );
            assert!(
                log.contains(if os == "ios" {
                    "Compiling my_crate"
                } else {
                    "compileNsh"
                }),
                "{log}"
            );
        }
    }
}

#[test]
fn package_is_noninteractive_and_forwards_build_failures() {
    for os in ["ios", "android"] {
        let out = mobile_cli("package", os, &["--verbose"], true);
        let log = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            !out.status.success() && !log.contains("选择设备") && log.contains("error[E0308]"),
            "{log}"
        );
    }
}

#[test]
fn native_output_reaches_terminal_before_xcode_flushes_script_results() {
    let (t, mut cli) = fixture();
    let root = t.path();
    let init = Command::new(cli.get_program())
        .current_dir(root)
        .env("PATH", format!("{}:/usr/bin:/bin", root.display()))
        .args(["init", "ios"])
        .output()
        .unwrap();
    assert!(init.status.success(), "{init:?}");
    let sdk = root.join("xcodebuild");
    fs::write(
        &sdk,
        r#"#!/bin/sh
set -eu
for arg in "$@"; do case "$arg" in NSH_BUILD_BIN=*) tool="${arg#*=}";; esac; done
# 模拟 Xcode 将脚本输出暂存在缓冲区的行为。
buffered=$("$tool" --version 2>&1)
for n in 1 2 3 4 5 6 7 8 9 10; do
    if grep -q 'nsh-build 0\.' terminal.log; then break; fi
    sleep 0.1
done
echo 'Xcode flush'
echo "$buffered"
exit 65
"#,
    )
    .unwrap();
    fs::set_permissions(sdk, fs::Permissions::from_mode(0o755)).unwrap();
    let log = root.join("terminal.log");
    let out = cli
        .args(["build", "ios"])
        .stdout(fs::File::create(&log).unwrap())
        .output()
        .unwrap();
    assert!(!out.status.success());
    let text = fs::read_to_string(log).unwrap();
    assert!(
        text.find("nsh-build 0.").unwrap() < text.find("Xcode flush").unwrap(),
        "{text}"
    );
}

#[test]
fn android_early_crash_reports_only_the_current_app_and_launch() {
    let out = mobile_cli("dev", "android", &[], true);
    let log = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        !out.status.success() && log.contains("panic in app startup"),
        "{log}"
    );
}

#[test]
fn selected_simulator_builds_only_its_active_architecture() {
    use std::{io::Write, process::Stdio};
    let (t, mut cli) = fixture();
    let root = t.path();
    let init = Command::new(cli.get_program())
        .current_dir(root)
        .env("PATH", format!("{}:/usr/bin:/bin", root.display()))
        .args(["init", "ios"])
        .output()
        .unwrap();
    assert!(init.status.success());
    for (name, body) in [
        (
            "xcrun",
            r#"case "$*" in
        'simctl list devices available --json') echo '{"devices":{"com.apple.CoreSimulator.SimRuntime.iOS-26-4":[{"udid":"SIM","name":"iPhone","state":"Booted","isAvailable":true}]}}';;
        'xcdevice list --timeout 2') echo '[]';;
        'simctl bootstatus SIM -b') exit 0;;
        'simctl install SIM '*) exit 0;;
        'simctl launch '*--console*' SIM org.example.app.nshdebug') echo simulator console $$;;
        *) exit 9;; esac"#,
        ),
        ("xcode-select", "echo /fake"),
        ("plutil", "echo org.example.app.nshdebug"),
        (
            "xcodebuild",
            r#"case " $* " in *' ONLY_ACTIVE_ARCH=YES '*) exit 0;; *) echo 'Simulator unnecessarily builds all architectures';exit 1;; esac"#,
        ),
    ] {
        let file = root.join(name);
        fs::write(&file, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(file, fs::Permissions::from_mode(0o755)).unwrap();
    }
    fs::create_dir_all(
        root.join("target/mobile/ios/Build/Products/Debug-iphonesimulator/Example.app"),
    )
    .unwrap();
    let mut child = cli
        .args(["dev", "ios"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(b"1\n").unwrap();
    let pid = child.id();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success()
            && String::from_utf8_lossy(&out.stdout).contains(&format!("simulator console {pid}")),
        "{out:?}"
    );
}

fn fake_tool(root: &std::path::Path, name: &str, script: &str) {
    let path = root.join(name);
    fs::write(&path, format!("#!/bin/sh\nset -eu\n{script}\n")).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn managed_fixture() -> (tempfile::TempDir, Command) {
    let (t, mut cli) = fixture();
    let root = t.path();
    cli.env_remove("ANDROID_HOME")
        .env_remove("ANDROID_SDK_ROOT")
        .env("RECORD", root);
    fake_tool(
        root,
        "rustup",
        "printf '%s\\n' aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios aarch64-linux-android armv7-linux-androideabi x86_64-linux-android",
    );
    fake_tool(root, "java", "exit 0");
    fake_tool(
        root,
        "xcodebuild",
        r#"if [ "$1" = -version ]; then exit 0; fi
printf '%s\n' "$PWD" "$@" > "$RECORD/build"
echo 'signing failed' >&2
exit 65"#,
    );
    fake_tool(
        root,
        "adb",
        r#"case "$*" in
        'devices -l') echo 'A device model:Pixel';;
        'version') exit 0;;
        '-s A shell getprop '*) echo arm64-v8a;;
        *) touch "$RECORD/install"; exit 9;; esac"#,
    );
    fake_tool(
        root,
        "xcrun",
        r#"case "$*" in
        'simctl list devices available --json') echo '{"devices":{}}';;
        'xcdevice list --timeout 2') echo '[{"platform":"com.apple.platform.iphoneos","available":true,"simulator":false,"identifier":"A","name":"Phone"}]';;
        *) touch "$RECORD/install"; exit 9;; esac"#,
    );
    (t, cli)
}

#[test]
fn managed_route_matrix() {
    for (args, success, expected) in [
        ("dev ios --help", true, "--managed"),
        ("build android --help", true, "--keep-symbols"),
        ("build ios --help", true, "--keep-symbols"),
        ("run android --managed --help", true, "--no-logs"),
        ("doctor ios --managed", true, ".nsh/mobile/hosts/ios"),
        (
            "--project-root .. doctor android --managed",
            true,
            ".nsh/mobile/hosts/android",
        ),
        ("dev ios --managed --no-logs --verbose", false, "未安装应用"),
        ("run android --verbose --managed", false, "未安装应用"),
        ("dev android", false, "--managed"),
        ("doctor --managed", false, "ios"),
        ("doctor linux --managed", false, "android"),
        ("build ios --managed", false, "Debug"),
        ("package android --managed", false, "Debug"),
        ("init ios --managed", false, "--managed"),
        (
            "dev mac -- --managed",
            false,
            "run --target macos --managed",
        ),
    ] {
        let (t, mut cli) = managed_fixture();
        let out = cli.args(args.split_whitespace()).output().unwrap();
        let log = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            out.status.success() == success && log.contains(expected),
            "{args}: {out:?}"
        );
        for dir in ["platform", ".nsh", "target", "build", "install"] {
            assert!(!t.path().join(dir).exists(), "{args}: {dir}");
        }
    }
}

#[test]
fn managed_conflict_preserves_source() {
    use std::os::unix::fs::symlink;
    for case in [
        "empty", "file", "broken", "symlink", "parent", "other", "owned",
    ] {
        let (t, mut cli) = managed_fixture();
        let parent = t.path().join("platform");
        let path = parent.join("ios");
        fs::create_dir(&parent).unwrap();
        match case {
            "empty" => fs::create_dir(&path).unwrap(),
            "file" => fs::write(&path, "user").unwrap(),
            "broken" => fs::create_dir_all(path.join("nsh")).unwrap(),
            "symlink" => symlink("missing", &path).unwrap(),
            "parent" => {
                fs::remove_dir(&parent).unwrap();
                symlink("sub", &parent).unwrap()
            }
            "other" => fs::create_dir(parent.join("android")).unwrap(),
            _ => {
                assert!(cli.args(["init", "ios"]).output().unwrap().status.success());
                let mut new = Command::new(cli.get_program());
                new.current_dir(t.path())
                    .env("PATH", format!("{}:/usr/bin:/bin", t.path().display()));
                cli = new;
            }
        }
        let out = cli.args(["doctor", "ios", "--managed"]).output().unwrap();
        if case == "other" {
            assert!(out.status.success(), "{out:?}");
            continue;
        }
        assert!(
            !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("platform"),
            "{case}: {out:?}"
        );
        if case == "file" {
            assert_eq!(fs::read(path).unwrap(), b"user");
        } else if case == "parent" {
            assert!(parent.is_symlink())
        } else {
            assert!(path.symlink_metadata().is_ok())
        }
        assert!(!t.path().join(".nsh").exists());
    }
}

fn managed_select(mut cli: Command, os: &str, input: &str) -> std::process::Output {
    use std::{io::Write, process::Stdio};
    let mut child = cli
        .args(["dev", os, "--managed", "--no-logs", "--verbose"])
        .env_remove("JAVA_HOME")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn managed_cancel_and_build_failure() {
    for os in ["ios", "android"] {
        for input in ["q\n", "1\n"] {
            let (t, cli) = managed_fixture();
            let root = t.path().canonicalize().unwrap();
            fake_tool(
                &root,
                "java",
                r#"printf '%s\n' "$PWD" "$@" > "$RECORD/build"
echo 'gradle failed' >&2
exit 1"#,
            );
            let out = managed_select(cli, os, input);
            assert!(
                !out.status.success()
                    && !root.join("platform").exists()
                    && !root.join("install").exists(),
                "{out:?}"
            );
            if input == "q\n" {
                assert!(String::from_utf8_lossy(&out.stderr).contains("已取消"));
                assert!(!root.join("build").exists() && !root.join(".nsh").exists());
                continue;
            }
            let args = fs::read_to_string(root.join("build")).unwrap_or_else(|_| panic!("{out:?}"));
            let host = root.join(".nsh/mobile/hosts").join(os);
            let host = fs::read_dir(host).unwrap().next().unwrap().unwrap().path();
            let project = host.join("platform").join(os);
            if os == "ios" {
                assert!(
                    args.contains(&format!("NSH_APP_ROOT={}\n", root.display()))
                        && args.contains(&project.display().to_string()),
                    "{args}"
                );
                assert!(args.contains(&format!(
                    "target/mobile/managed/ios/{}",
                    host.file_name().unwrap().to_string_lossy()
                )));
            } else {
                assert!(
                    args.starts_with(&project.display().to_string())
                        && args.contains(&format!("-Pnsh.appRoot={}\n", root.display()))
                        && args.contains("-Pnsh.devAbi=arm64-v8a"),
                    "{args}"
                );
            }
        }
    }
}

#[test]
fn managed_output_stays_in_host() {
    let (t, cli) = managed_fixture();
    let root = t.path().canonicalize().unwrap();
    let out = managed_select(cli, "ios", "1\n");
    assert!(root.join("build").exists(), "{out:?}");
    let host = fs::read_dir(root.join(".nsh/mobile/hosts/ios"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let dir = root.join("wrong/DerivedSources/NshMobile");
    for (protocol, host_root, expected) in [
        ("1", &host, "协议"),
        ("2", &root.join("sub"), "宿主"),
        ("2", &host, "DerivedData"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_nsh-build"))
            .current_dir(&root)
            .env("PATH", format!("{}:/usr/bin:/bin", root.display()))
            .args([
                "native",
                "ios",
                "--arch",
                "arm64",
                "--mode",
                "debug",
                "--sdk",
                "iphonesimulator",
                "--version-name",
                "1.0.0",
                "--id",
                "org.example.app.nshdebug",
                "--build-number",
                "1",
                "--protocol",
                protocol,
                "--host-root",
            ])
            .arg(host_root)
            .arg("--output-dir")
            .arg(&dir)
            .output()
            .unwrap();
        assert!(
            !output.status.success() && String::from_utf8_lossy(&output.stderr).contains(expected),
            "{output:?}"
        );
        assert!(!dir.exists() && !root.join(".nsh/mobile/ios/debug").exists());
    }
}

#[test]
fn managed_wrong_product_never_installs() {
    let (t, cli) = managed_fixture();
    let root = t.path();
    fake_tool(
        root,
        "xcodebuild",
        r#"while [ "$1" != "-derivedDataPath" ]; do shift; done
dir="$2/Build/Products/Debug-iphoneos/Example.app"
mkdir -p "$dir/nsh"
echo '{"id":"org.example.app.nshdebug"}' > "$dir/nsh/app.json"
touch "$dir/Info.plist""#,
    );
    fake_tool(root, "plutil", "echo com.wrong");
    let out = managed_select(cli, "ios", "1\n");
    assert!(
        !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("身份"),
        "{out:?}"
    );
    assert!(!root.join("install").exists());
    let (t, cli) = managed_fixture();
    fake_tool(
        t.path(),
        "java",
        r#"mkdir -p app/build/outputs/apk/debug
echo '{"applicationId":"org.example.app.nshdebug","elements":[{"outputFile":"../../../../../../../../../wrong.apk"}]}' > app/build/outputs/apk/debug/output-metadata.json"#,
    );
    let out = managed_select(cli, "android", "1\n");
    assert!(
        !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("APK 文件名"),
        "{out:?}"
    );
    assert!(!t.path().join("install").exists());
}

fn check_managed_package(os: &str, id: &str, version: &str, build: &str, accepted: bool) {
    use std::io::Write;
    let (t, mut cli) = managed_fixture();
    let root = t.path();
    let dir = root.join(".nsh/mobile").join(os).join("debug");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("identity.json"), r#"{"name":"Example","id":"org.example.app.nshdebug","version":"1.0.0","build":1,"development":true}"#).unwrap();
    cli.env("PRODUCT_ID", id)
        .env("PRODUCT_VERSION", version)
        .env("PRODUCT_BUILD", build);
    if os == "ios" {
        fake_tool(
            root,
            "xcodebuild",
            r#"while [ "$1" != "-derivedDataPath" ]; do shift; done
dir="$2/Build/Products/Debug-iphoneos/Example.app"
mkdir -p "$dir/nsh"
echo '{"id":"org.example.app.nshdebug"}' > "$dir/nsh/app.json"
touch "$dir/Info.plist""#,
        );
        fake_tool(
            root,
            "plutil",
            r#"case "$2" in
    CFBundleIdentifier) echo "$PRODUCT_ID";;
    CFBundleShortVersionString) echo "$PRODUCT_VERSION";;
    CFBundleVersion) echo "$PRODUCT_BUILD";;
    *) exit 2;; esac"#,
        );
    } else {
        let mut apk = zip::ZipWriter::new(fs::File::create(root.join("app.apk")).unwrap());
        for (file, contents) in [
            (
                "assets/nsh/app.json",
                r#"{"id":"org.example.app.nshdebug"}"#,
            ),
            ("lib/arm64-v8a/libnsh.so", "example"),
        ] {
            apk.start_file(file, zip::write::SimpleFileOptions::default())
                .unwrap();
            apk.write_all(contents.as_bytes()).unwrap();
        }
        apk.finish().unwrap();
        fake_tool(
            root,
            "java",
            r#"dir=app/build/outputs/apk/debug
mkdir -p "$dir"
cp "$RECORD/app.apk" "$dir/app.apk"
echo '{"applicationId":"org.example.app.nshdebug","elements":[{"outputFile":"app.apk","versionCode":1,"versionName":"1.0.0"}]}' > "$dir/output-metadata.json""#,
        );
        let sdk = root.join("sdk/build-tools/36.0.0");
        fs::create_dir_all(&sdk).unwrap();
        cli.env("ANDROID_HOME", root.join("sdk"));
        fake_tool(
            &sdk,
            "aapt2",
            r#"[ "$1" = dump ] && [ "$2" = badging ] && [ -f "$3" ] || exit 2
echo "package: name='$PRODUCT_ID' versionCode='$PRODUCT_BUILD' versionName='$PRODUCT_VERSION' platformBuildVersionCode='36'""#,
        );
    }
    let out = managed_select(cli, os, "1\n");
    // 假安装工具写入记录后主动失败，用以区分被拒绝的产物和已通过校验的产物。
    assert!(
        !out.status.success() && root.join("install").exists() == accepted,
        "{os} {id} {version} {build}: {out:?}"
    );
    if !accepted {
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("身份"),
            "{out:?}"
        );
    }
}

#[test]
fn managed_package_identity_before_install() {
    for os in ["ios", "android"] {
        let id = "org.example.app.nshdebug";
        check_managed_package(os, id, "1.0.0", "1", true);
        check_managed_package(os, id, "0.9.0", "1", false);
        check_managed_package(os, id, "1.0.0", "2", false);
        check_managed_package(os, "org.wrong.app", "1.0.0", "1", false);
    }
}
