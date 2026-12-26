#![cfg(unix)]
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
    process::{Command, Output},
};

fn run(root: &Path, args: &[&str], success: bool) -> Output {
    let out = Command::new(env!("CARGO_BIN_EXE_nsh-build"))
        .current_dir(root)
        .env("PATH", root)
        .env_remove("ANDROID_HOME")
        .env_remove("ANDROID_SDK_ROOT")
        .args(["--project-root", "examples/gallery"])
        .args(args)
        .output()
        .unwrap();
    assert_eq!(out.status.success(), success, "{args:?}: {out:?}");
    out
}

fn setup(platforms: &[&str]) -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let app = root.join("examples/gallery");
    fs::create_dir_all(&app).unwrap();
    fs::write(
        app.join("nsh.json"),
        r#"{"name":"Example","id":"org.demo.test","version":"1.0.0","build":1}"#,
    )
    .unwrap();
    for (name, body) in [
        ("nsh", "echo nsh 0.10.1"),
        (
            "rustup",
            "echo 'aarch64-linux-android
armv7-linux-androideabi
x86_64-linux-android'",
        ),
        ("java", "exit 0"),
        ("adb", "exit 0"),
    ] {
        let path = root.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    for os in platforms {
        run(root, &["init", os], true);
    }
    fs::write(root.join("nsh"), "#!/bin/sh\necho nsh 0.11.0\n").unwrap();
    temp
}

#[test]
fn preview_single_platform_and_repeat() {
    let temp = setup(&["ios", "android"]);
    let root = temp.path();
    let app = root.join("examples/gallery");
    let ios = app.join("platform/ios/nsh/manifest.json");
    let android = app.join("platform/android/nsh/manifest.json");
    let custom = app.join("platform/android/app/build.gradle.kts");
    fs::write(&custom, "用户配置").unwrap();
    let before = fs::read(&android).unwrap();
    let previous = fs::read(&ios).unwrap();
    let doctor = run(root, &["doctor", "android"], true);
    assert!(
        String::from_utf8_lossy(&doctor.stderr)
            .contains("nsh-build --project-root examples/gallery upgrade android")
    );
    let preview = run(root, &["upgrade", "--dry-run"], true);
    assert!(String::from_utf8_lossy(&preview.stdout).contains("仅同步 NSH 版本"));
    assert!(!app.join(".nsh").exists());
    assert_eq!(fs::read(&android).unwrap(), before);
    run(root, &["upgrade", "android"], true);
    assert_eq!(fs::read(&ios).unwrap(), previous);
    assert_eq!(
        fs::read_to_string(&android).unwrap(),
        String::from_utf8(before)
            .unwrap()
            .replace("0.10.1", "0.11.0")
    );
    assert!(
        !String::from_utf8_lossy(&run(root, &["doctor", "android"], true).stderr)
            .contains("upgrade")
    );
    run(root, &["upgrade"], true);
    assert_eq!(
        fs::read_to_string(&ios).unwrap(),
        String::from_utf8(previous)
            .unwrap()
            .replace("0.10.1", "0.11.0")
    );
    let repeat = run(root, &["upgrade"], true);
    assert_eq!(
        String::from_utf8_lossy(&repeat.stdout)
            .matches("无需更新")
            .count(),
        2
    );
    assert_eq!(fs::read_to_string(custom).unwrap(), "用户配置");
}

#[test]
fn conflict_or_unsafe_path_prevents_all_writes() {
    let temp = setup(&["ios", "android"]);
    let root = temp.path();
    let dir = root.join("examples/gallery/platform");
    let ios = dir.join("ios/nsh/manifest.json");
    let android = dir.join("android/nsh/manifest.json");
    let script = dir.join("android/nsh/mobile.gradle");
    let before = fs::read(&ios).unwrap();
    let original = fs::read(&android).unwrap();
    let bytes = fs::read(&script).unwrap();
    let edited = [bytes.as_slice(), b"\n// custom"].concat();
    fs::write(&script, &edited).unwrap();
    let result = run(root, &["upgrade"], false);
    assert!(String::from_utf8_lossy(&result.stderr).contains("mobile.gradle"));
    assert_eq!(fs::read(&script).unwrap(), edited);
    assert_eq!(fs::read(&android).unwrap(), original);
    assert_eq!(fs::read(&ios).unwrap(), before);
    fs::write(&script, &bytes).unwrap();
    let mut data: Value = serde_json::from_slice(&original).unwrap();
    data["managedFiles"]["nsh/../outside"] = "bad".into();
    fs::write(&android, data.to_string()).unwrap();
    run(root, &["upgrade"], false);
    fs::write(&android, &original).unwrap();
    let external = root.join("other");
    fs::rename(&script, &external).unwrap();
    symlink(&external, &script).unwrap();
    run(root, &["upgrade"], false);
    assert_eq!(fs::read(ios).unwrap(), before);
    assert_eq!(fs::read(external).unwrap(), bytes);
}

#[test]
fn updates_unmodified_old_script_and_keeps_permissions_and_extra_fields() {
    let temp = setup(&["ios"]);
    let root = temp.path();
    let dir = root.join("examples/gallery/platform/ios/nsh");
    let script = dir.join("build.sh");
    let index = dir.join("manifest.json");
    let current = fs::read(&script).unwrap();
    let old = [current.as_slice(), b"\n# old"].concat();
    fs::write(&script, &old).unwrap();
    let mut data: Value = serde_json::from_slice(&fs::read(&index).unwrap()).unwrap();
    data["managedFiles"]["nsh/build.sh"] = format!("{:x}", Sha256::digest(&old)).into();
    data["other"] = true.into();
    fs::write(&index, data.to_string()).unwrap();
    run(root, &["upgrade"], true);
    assert_eq!(fs::read(&script).unwrap(), current);
    assert_ne!(script.metadata().unwrap().permissions().mode() & 0o111, 0);
    let next: Value = serde_json::from_slice(&fs::read(index).unwrap()).unwrap();
    assert_eq!(next["other"], true);
    assert_eq!(
        next["managedFiles"]["nsh/build.sh"],
        format!("{:x}", Sha256::digest(current))
    );
    assert!(!root.join("examples/gallery/platform/android").exists());
}

#[test]
fn doctor_hint_runs_from_both_repository_and_app_directory() {
    let temp = setup(&["android"]);
    let root = temp.path();
    let app = root.join("demo's project");
    fs::rename(root.join("examples/gallery"), &app).unwrap();
    symlink(env!("CARGO_BIN_EXE_nsh-build"), root.join("nsh-build")).unwrap();
    for cwd in [app.as_path(), root] {
        let mut doctor = Command::new(env!("CARGO_BIN_EXE_nsh-build"));
        doctor
            .current_dir(cwd)
            .env("PATH", root)
            .env_remove("ANDROID_HOME")
            .env_remove("ANDROID_SDK_ROOT");
        if cwd != app {
            doctor.arg("--project-root").arg(&app);
        }
        let out = doctor.args(["doctor", "android"]).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        let err = String::from_utf8(out.stderr).unwrap();
        let hint = err
            .lines()
            .map(str::trim)
            .find(|line| line.starts_with("nsh-build "))
            .unwrap();
        let result = Command::new("/bin/sh")
            .current_dir(cwd)
            .env("PATH", root)
            .arg("-c")
            .arg(format!("{hint} --dry-run"))
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        assert!(String::from_utf8_lossy(&result.stdout).contains("0.10.1 → 0.11.0"));
    }
}

#[test]
fn android_back_migrates_without_version_change_and_preserves_custom_xml() {
    let temp = setup(&["android"]);
    let root = temp.path();
    let dir = root.join("examples/gallery/platform/android");
    let path = dir.join("app/src/main/AndroidManifest.xml");
    let index = dir.join("nsh/manifest.json");
    let field = r#"android:enableOnBackInvokedCallback="true""#;
    let original = fs::read_to_string(&path).unwrap();
    assert!(original.contains(field));
    run(root, &["upgrade", "android"], true);
    let record = fs::read(&index).unwrap();
    let custom = original
        .replace(&format!(" {field}"), "")
        .replace(
            "@android:style/Theme.Material.Light.NoActionBar",
            "@style/NshLaunch",
        )
        .replace(
            "<application ",
            "<other:application xmlns:other='urn:test'/>\n    <!-- <application android:enableOnBackInvokedCallback='false'> -->\n    <application ",
        )
        .replace("android:", "a:")
        .replace("xmlns:android=", "xmlns:a=")
        .replace('\n', "\r\n");
    fs::write(&path, &custom).unwrap();
    let preview = run(root, &["upgrade", "android", "--dry-run"], true);
    assert!(String::from_utf8_lossy(&preview.stdout).contains("enableOnBackInvokedCallback"));
    assert_eq!(fs::read_to_string(&path).unwrap(), custom);
    let result = run(root, &["upgrade"], true);
    assert!(String::from_utf8_lossy(&result.stdout).contains("已更新 1 个文件"));
    let expected = custom.replace(
        "<application a:label",
        r#"<application a:enableOnBackInvokedCallback="true" a:label"#,
    );
    assert_eq!(fs::read_to_string(&path).unwrap(), expected);
    assert_eq!(fs::read(&index).unwrap(), record);
    let repeat = run(root, &["upgrade"], true);
    assert!(String::from_utf8_lossy(&repeat.stdout).contains("无需更新"));
    assert_eq!(fs::read_to_string(&path).unwrap(), expected);
}

#[test]
fn android_back_respects_explicit_choices_and_custom_hosts() {
    let temp = setup(&["android"]);
    let root = temp.path();
    let path = root.join("examples/gallery/platform/android/app/src/main/AndroidManifest.xml");
    let xml = fs::read_to_string(&path).unwrap();
    let field = r#"android:enableOnBackInvokedCallback="true""#;
    for custom in [
        xml.replace(field, "android:enableOnBackInvokedCallback='false'"),
        xml.replace(
            field,
            r#"android:enableOnBackInvokedCallback="${predictiveBack}""#,
        ),
        xml.replace(field, "")
            .replace("com.longbridge.nsh.AppActivity", ".MyActivity"),
    ] {
        fs::write(&path, &custom).unwrap();
        run(root, &["upgrade"], true);
        assert_eq!(fs::read_to_string(&path).unwrap(), custom);
    }
}

#[test]
fn invalid_android_manifest_blocks_upgrade_before_any_write() {
    let temp = setup(&["ios", "android"]);
    let root = temp.path();
    let dir = root.join("examples/gallery/platform");
    let ios = dir.join("ios/nsh/manifest.json");
    let before = fs::read(&ios).unwrap();
    let path = dir.join("android/app/src/main/AndroidManifest.xml");
    fs::write(&path, "<manifest>").unwrap();
    let result = run(root, &["upgrade"], false);
    assert!(String::from_utf8_lossy(&result.stderr).contains("AndroidManifest.xml"));
    assert_eq!(fs::read(&ios).unwrap(), before);
    let outside = root.join("other.xml");
    fs::rename(&path, &outside).unwrap();
    symlink(&outside, &path).unwrap();
    let result = run(root, &["upgrade"], false);
    assert!(String::from_utf8_lossy(&result.stderr).contains("符号链接"));
    assert_eq!(fs::read(ios).unwrap(), before);
}
