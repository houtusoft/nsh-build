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
    fs::write(&nsh,"#!/bin/sh\nif [ \"$1\" = --version ]; then echo 'nsh 0.9.0'; exit 0;fi\nprintf '%s ' \"$@\";exit 37\n").unwrap();
    fs::set_permissions(&nsh, fs::Permissions::from_mode(0o755)).unwrap();
    let mut cli = Command::new(env!("CARGO_BIN_EXE_nsh_build"));
    cli.current_dir(root.join("sub"))
        .env("PATH", format!("{}:/usr/bin:/bin", root.display()));
    (t, cli)
}
#[test]
fn desktop_target_matrix() {
    for (argv, expected) in [
        ("dev", "run "),
        ("run mac", "run --target macos "),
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
fn reject_override() {
    for args in [
        "build --target linux",
        "dev ios --fps",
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
fn explicit_ios_callback_and_invalid_override() {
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
}
