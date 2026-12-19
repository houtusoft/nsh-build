#![cfg(unix)]
use serde_json::json;
use std::{fs, os::unix::fs::PermissionsExt, process::Command};

#[test]
fn managed_doctor_checks_selected_host_settings_without_building() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    for (name, body) in [
        (
            "nsh",
            r#"[ "$1" = --version ] && echo 'nsh 0.10.1 (b799cb0)'"#,
        ),
        (
            "rustup",
            "printf '%s\\n' aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios aarch64-linux-android armv7-linux-androideabi x86_64-linux-android",
        ),
        ("xcodebuild", r#"[ "$1" = -version ]"#),
        ("java", r#"[ "$1" = -version ]"#),
        ("adb", r#"[ "$1" = version ]"#),
    ] {
        let path = root.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    for (os, ios, android, expected) in [
        (
            "android",
            json!({}),
            json!({"targetSdk":35,"allowBackup":false}),
            vec!["android.targetSdk", "android.allowBackup"],
        ),
        (
            "ios",
            json!({"extensions":["private-value"]}),
            json!({"targetSdk":35}),
            vec!["ios.extensions"],
        ),
        (
            "ios",
            json!({"extensions":[],"privacyManifest":null,"infoPlist":{"Key":"value"}}),
            json!({"targetSdk":35}),
            vec![],
        ),
        (
            "android",
            json!({"extensions":["private-value"]}),
            json!({"permissions":["CAMERA"],"launchScreen":{}}),
            vec![],
        ),
    ] {
        let config = json!({"name":"Demo","id":"org.example.demo","version":"1.0.0","build":1,"ios":ios,"android":android});
        fs::write(root.join("nsh.json"), config.to_string()).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_nsh-build"))
            .current_dir(root)
            .env("PATH", root)
            .env_remove("ANDROID_HOME")
            .env_remove("ANDROID_SDK_ROOT")
            .args(["doctor", os, "--managed"])
            .output()
            .unwrap();
        assert_eq!(out.status.success(), expected.is_empty(), "{out:?}");
        let error = String::from_utf8_lossy(&out.stderr);
        for field in expected {
            assert!(
                error.contains(field) && error.contains("nsh.json"),
                "{out:?}"
            );
        }
        assert!(!error.contains("private-value"));
        if os == "ios" {
            assert!(!error.contains("android.targetSdk"));
        }
        for dir in [".nsh", "platform", "target"] {
            assert!(!root.join(dir).exists());
        }
    }
}
