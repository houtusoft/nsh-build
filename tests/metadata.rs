#![cfg(unix)]
//! 替代 NSH 描述生成器，保留真实的 Cargo 解析、入口转换和 CLI 退出状态。
use serde_json::Value;
use std::{
    env, fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Output},
};

fn fixture(fields: &str) -> tempfile::TempDir {
    let tmp = tempfile::Builder::new()
        .prefix("移动 预检 ")
        .tempdir()
        .unwrap();
    let root = tmp.path();
    fs::write(
        root.join("nsh.json"),
        r#"{"name":"Sample","id":"org.example.preview","version":"1.0.0","build":1,"rust":"."}"#,
    )
    .unwrap();
    fs::write(
        root.join("Cargo.toml"),
        format!(
            r#"[package]
name="sample"
version="1.0.0"
edition="2024"
[lib]
path="lib.rs"
[workspace]
[features]
off=[]
{fields}
"#
        ),
    )
    .unwrap();
    fs::write(root.join("lib.rs"), "").unwrap();
    let nsh = root.join("nsh");
    fs::write(&nsh,r#"#!/bin/sh
set -eu
if [ "$1" = --version ]; then echo 'nsh 0.10.1 (b799cb0)'; exit 0; fi
test "$1" = build
echo '来自 NSH 的普通日志'
mkdir -p "$3"
echo '{}' > "$3/app.json"
base=.nsh/rust-describe
mkdir -p "$base"
printf 'version = 4\n[[package]]\nname="sample"\nversion="1.0.0"\n' > "$base/Cargo.lock"
for os in ios android; do
 dir="$base/rust-$os"
 mkdir -p "$dir"
 printf '[package]\nname="runner"\nversion="0.1.0"\nedition="2024"\n[dependencies]\nsample={path="%s"}\n' "$PWD" > "$dir/Cargo.toml"
 echo 'fn main(){}' > "$dir/build.rs"
 printf 'nsh::main!(app_root());\nfn main(){nsh_ios_app::run_rust(\n .app_id("a")\n .app_info_json("{}")\n);}\n' > "$dir/main.rs"
 cp "$dir/main.rs" "$dir/lib.rs"
done
"#).unwrap();
    fs::set_permissions(nsh, fs::Permissions::from_mode(0o755)).unwrap();
    tmp
}

fn inspect(root: &Path, args: &str) -> Output {
    let path = env::join_paths(
        std::iter::once(root.to_owned()).chain(env::split_paths(&env::var_os("PATH").unwrap())),
    )
    .unwrap();
    Command::new(env!("CARGO_BIN_EXE_nsh-build"))
        .current_dir(root)
        .env("PATH", path)
        .env("CARGO_NET_OFFLINE", "true")
        .arg("inspect")
        .args(args.split_whitespace())
        .arg("--json")
        .output()
        .unwrap()
}
fn report(output: &Output) -> Value {
    serde_json::from_slice(&output.stdout).unwrap_or_else(|e| panic!("{e}: {output:?}"))
}

#[test]
fn inspect_json() {
    let tmp = fixture(
        "[package.metadata.nsh.features.off.ios]\nlinkerArgs=['-ObjC']\n[package.metadata.nsh.android]\npermissions=['CAMERA']",
    );
    let out = inspect(tmp.path(), "ios --managed --target aarch64-apple-ios-sim");
    let r = report(&out);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(r["schemaVersion"], 1);
    assert_eq!(r["host"], "managed");
    assert_eq!(r["mode"], "debug");
    assert_eq!(r["target"], "aarch64-apple-ios-sim");
    let entries = r["entries"].as_array().unwrap();
    for status in ["inactive", "other-platform"] {
        assert!(entries.iter().any(|e| e["status"] == status), "{r}");
    }
    assert!(!tmp.path().join("platform").exists());
    assert!(!tmp.path().join(".nsh/mobile/hosts").exists());
}
#[test]
fn inspect_unknown_field_no_secret() {
    let tmp = fixture("[package.metadata.nsh.android]\nfutureField='DO_NOT_PRINT_123'");
    let out = inspect(
        tmp.path(),
        "android --managed --target aarch64-linux-android",
    );
    let r = report(&out);
    assert!(out.status.success(), "{out:?}");
    assert!(
        r["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["status"] == "unknown"),
        "{r}"
    );
    assert!(!r.to_string().contains("DO_NOT_PRINT_123"));
    assert!(!r.to_string().contains("移动 预检"));
}
#[test]
fn inspect_old_template() {
    let tmp = fixture("[package.metadata.nsh.ios]\nlinkerArgs=['-ObjC']");
    let nsh = tmp.path().join("nsh");
    fs::write(
        &nsh,
        fs::read_to_string(&nsh).unwrap().replace(
            "fn main(){}",
            r#"fn main(){println!("cargo:rustc-link-arg-bin=app=-ObjC");}"#,
        ),
    )
    .unwrap();
    let dir = tmp.path().join("platform/ios/nsh");
    fs::create_dir_all(&dir).unwrap();
    let script = "native ios --protocol 1";
    use sha2::{Digest, Sha256};
    let digest = format!("{:x}", Sha256::digest(script.as_bytes()));
    fs::write(dir.join("build.sh"), script).unwrap();
    fs::write(dir.join("manifest.json"),serde_json::json!({"nativeProtocol":1,"templateVersion":2,"managedFiles":{"nsh/build.sh":digest},"nshVersion":"0.9.0"}).to_string()).unwrap();
    let out = inspect(tmp.path(), "ios --target aarch64-apple-ios");
    let r = report(&out);
    assert!(!out.status.success());
    assert_eq!(r["nativeProtocol"], 1);
    assert!(
        r["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["field"] == "ios.linkerArgs" && e["status"] == "unsupported"),
        "{r}"
    );
}
#[test]
fn inspect_rejects_bad_target_before_build() {
    let tmp = fixture("");
    for args in [
        "ios --managed --target aarch64-linux-android",
        "android --managed --target aarch64-linux-android --mode release",
    ] {
        let out = inspect(tmp.path(), args);
        assert!(!out.status.success());
        assert!(!report(&out)["diagnostics"].as_array().unwrap().is_empty());
        assert!(!tmp.path().join(".nsh").exists());
    }
}

#[test]
fn inspect_conflict_keeps_origin() {
    let tmp = fixture("[package.metadata.nsh.ios]\nlinkerArgs=['']");
    let out = inspect(tmp.path(), "ios --managed --target aarch64-apple-ios-sim");
    assert!(!out.status.success(), "{out:?}");
    let r = report(&out);
    assert!(
        r["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["package"] == "sample"
                && e["sourceRef"].is_string()
                && e["status"] == "conflict"),
        "{r}"
    );
}

#[test]
fn inspect_error_schema() {
    let tmp = fixture("");
    let out = inspect(tmp.path(), "ios --managed --target invalid");
    let r = report(&out);
    assert_eq!(r["identitySource"], "preview");
    for key in ["templateVersion", "nativeProtocol"] {
        assert!(r.get(key).is_some_and(Value::is_null));
    }
}

#[test]
fn android_prepare_and_fingerprint() {
    let tmp = fixture("[package.metadata.nsh.android]\npermissions=['CAMERA']");
    let root = tmp.path().canonicalize().unwrap();
    let path = env::join_paths(
        std::iter::once(root.clone()).chain(env::split_paths(&env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let cli = || {
        let mut c = Command::new(env!("CARGO_BIN_EXE_nsh-build"));
        c.current_dir(&root)
            .env("PATH", &path)
            .env("CARGO_NET_OFFLINE", "true");
        c
    };
    let init = cli().args(["init", "android"]).output().unwrap();
    assert!(init.status.success(), "{init:?}");
    let dest = root.join("platform/android/app/build/generated/nsh/debug");
    let callback = |args: &[&str]| {
        cli()
            .args([
                "native",
                "android",
                "--protocol",
                "2",
                "--mode",
                "debug",
                "--arch",
                "arm64-v8a",
                "--id",
                "org.example.preview.nshdebug",
                "--version-name",
                "1.0.0",
                "--build-number",
                "1",
                "--output-dir",
            ])
            .arg(&dest)
            .arg("--host-root")
            .arg(&root)
            .args(args)
            .output()
            .unwrap()
    };
    let invalid = callback(&[]);
    assert!(!invalid.status.success());
    assert!(!dest.exists(), "{invalid:?}");
    let pre = callback(&["--prepare-only"]);
    assert!(pre.status.success(), "{pre:?}");
    let r = report(&pre);
    assert!(r["manifest"].as_str().unwrap().contains("CAMERA"), "{r}");
    let fingerprint = r["fingerprint"].as_str().unwrap();
    fs::write(
        root.join("Cargo.toml"),
        fs::read_to_string(root.join("Cargo.toml"))
            .unwrap()
            .replace("CAMERA", "INTERNET"),
    )
    .unwrap();
    let build = callback(&["--fingerprint", fingerprint]);
    assert!(!build.status.success());
    assert!(
        String::from_utf8_lossy(&build.stderr).contains("预构建输入已变化"),
        "{build:?}"
    );
    assert!(!dest.join("jniLibs").exists());
}
