use super::*;
use serde_json::{Value, json};
use std::{
    fs,
    io::{Cursor, Write},
    path::Path,
};

fn entry(dir: &Path, owner: &str, field: &str, value: Value) -> Entry {
    Entry {
        package: owner.into(),
        version: "1.0.0".into(),
        source_ref: "path".into(),
        feature: None,
        field: format!("android.{field}"),
        status: Status::Unsupported,
        reason: String::new(),
        recovered: false,
        dir: dir.into(),
        value,
        is_app: owner == "app",
    }
}

fn plan(entries: Vec<Entry>) -> ModulePlan {
    ModulePlan {
        entries,
        app_root: PathBuf::new(),
        config: Value::Null,
        platform: crate::Platform::Android,
        target: "aarch64-linux-android".into(),
    }
}

fn archive(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in files {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn aar(jar: &[u8]) -> Vec<u8> {
    archive(&[
        (
            "AndroidManifest.xml",
            br#"<manifest package="org.test.aar"/>"#,
        ),
        ("classes.jar", jar),
        ("jni/arm64-v8a/libprobe.so", b"probe"),
    ])
}

#[test]
fn android_library_app_version_and_content_dedup() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let jar = archive(&[("sample/Api.class", b"A")]);
    fs::write(dir.join("依赖 库.jar"), &jar).unwrap();
    fs::write(dir.join("same.jar"), &jar).unwrap();
    fs::write(dir.join("old.aar"), aar(&jar)).unwrap();
    fs::write(
        dir.join("app.aar"),
        aar(&archive(&[("sample/B.class", b"B")])),
    )
    .unwrap();
    let mut input = plan(vec![
        entry(dir, "app", "libraries", json!(["app.aar", "依赖 库.jar"])),
        entry(
            dir,
            "dep",
            "libraries",
            json!(["old.aar", "same.jar", "依赖 库.jar"]),
        ),
    ]);
    let result = resolve(&mut input, "app.test").unwrap();
    let hash = result.fingerprint("debug").unwrap();
    let saved: Value = serde_json::from_str(&result.gradle(&hash).unwrap()).unwrap();
    assert_eq!(
        saved["libraries"],
        json!([dir.join("app.aar"), dir.join("依赖 库.jar")])
    );
    assert_eq!(saved["fingerprint"], hash);
    assert!(input.entries.iter().all(|e| e.status == Status::Applied));
    assert_ne!(hash, result.fingerprint("release").unwrap());
    fs::write(
        dir.join("app.aar"),
        aar(&archive(&[("sample/B.class", b"C")])),
    )
    .unwrap();
    let mut updated = plan(vec![entry(
        dir,
        "app",
        "libraries",
        json!(["app.aar", "依赖 库.jar"]),
    )]);
    assert_ne!(
        hash,
        resolve(&mut updated, "app.test")
            .unwrap()
            .fingerprint("debug")
            .unwrap()
    );
}

#[test]
fn android_library_missing_conflicts_and_jni_abi() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let a = archive(&[("sample/Api.class", b"A")]);
    let b = archive(&[("sample/Api.class", b"B")]);
    fs::write(dir.join("a.aar"), aar(&a)).unwrap();
    fs::write(dir.join("b.aar"), aar(&b)).unwrap();
    fs::write(dir.join("b.jar"), b).unwrap();
    for (second, expected) in [
        ("missing.jar", "missing.jar"),
        ("b.aar", "org.test.aar"),
        ("b.jar", "sample/Api"),
    ] {
        let mut input = plan(vec![
            entry(dir, "first", "libraries", json!(["a.aar"])),
            entry(dir, "second", "libraries", json!([second])),
        ]);
        let problem = format!("{:#}", rejected(&mut input));
        assert!(
            problem.contains(expected) && problem.contains("second"),
            "{problem}"
        );
        if second != "missing.jar" {
            assert!(problem.contains("first"), "{problem}");
        }
        assert_eq!(input.entries[1].status, Status::Conflict);
    }
    let mut input = plan(vec![entry(dir, "first", "libraries", json!(["a.aar"]))]);
    input.target = "x86_64-linux-android".into();
    let problem = format!("{:#}", rejected(&mut input));
    assert!(
        problem.contains("x86_64") && problem.contains("first"),
        "{problem}"
    );
}

#[test]
fn android_config_merge_permissions_and_variant() {
    let make = |owner, field, value| entry(Path::new("."), owner, field, value);
    let mut input = plan(vec![
        make("app", "permissions", json!(["CAMERA", "example.TEST"])),
        make(
            "app",
            "manifestPlaceholders",
            json!({"PROBE":"private-value"}),
        ),
        make(
            "dependency",
            "permissions",
            json!(["android.permission.CAMERA"]),
        ),
        make(
            "dependency",
            "application",
            json!([
                r#"<provider android:name="probe.P" android:authorities="${applicationId}.probe" android:exported="false"><meta-data android:name="demo" android:value="${PROBE}"/></provider>"#
            ]),
        ),
        make(
            "other",
            "application",
            json!([
                r#"<provider android:name="probe.P" android:exported="false"><meta-data android:name="demo2" android:value="&amp;"/></provider>"#
            ]),
        ),
        make(
            "other",
            "queries",
            json!([r#"<intent><action android:name="test.QUERY"/></intent>"#]),
        ),
    ]);
    let out = resolve(&mut input, "app.test.nshdebug").unwrap();
    let doc = roxmltree::Document::parse(&out.manifest).unwrap();
    let count = |tag: &str| {
        doc.descendants()
            .filter(|node| node.has_tag_name(tag))
            .count()
    };
    assert_eq!(count("uses-permission"), 2);
    assert!(
        out.manifest.contains("android.permission.CAMERA") && out.manifest.contains("example.TEST")
    );
    assert_eq!(count("provider"), 1);
    assert_eq!(count("meta-data"), 2);
    assert_eq!(count("action"), 1);
    assert!(out.manifest.contains("app.test.nshdebug.probe"));
    assert_eq!(out.placeholders["PROBE"], "private-value");
    assert!(
        !input
            .report("debug", "managed", 3, 2)
            .to_string()
            .contains("private-value")
    );
}

#[test]
fn android_config_reject_bad_values_and_reserved_names() {
    for (owner, field, value) in [
        ("dep", "permissions", json!(["android..CAMERA"])),
        (
            "dep",
            "manifestPlaceholders",
            json!({"KEY":"private-value"}),
        ),
        (
            "app",
            "manifestPlaceholders",
            json!({"applicationId":"private-value"}),
        ),
        (
            "app",
            "application",
            json!(["<activity android:name='com.longbridge.nsh.AppActivity'/>"]),
        ),
        (
            "dep",
            "application",
            json!(["<provider android:name='p.P' android:authorities='${applicationId}.files'/>"]),
        ),
        (
            "dep",
            "application",
            json!(["<service android:name='p.S'><application/></service>"]),
        ),
        (
            "app",
            "queries",
            json!(["<package android:name='test.app'/><intent/>"]),
        ),
        ("dep", "queries", json!(["<intent><activity/></intent>"])),
        (
            "dep",
            "queries",
            json!(["<package xmlns:x='https://example.org' x:name='value'/>"]),
        ),
        (
            "dep",
            "application",
            json!(["<provider android:name='p.P' android:authorities='${UNKNOWN}'/>"]),
        ),
        (
            "dep",
            "application",
            json!(["<meta-data android:name='d' android:value='${missing'/>"]),
        ),
        (
            "app",
            "application",
            json!(["<meta-data android:name='d' android:value='private-value'>text</meta-data>"]),
        ),
    ] {
        let mut input = plan(vec![entry(Path::new("."), owner, field, value)]);
        let problem = rejected(&mut input).to_string();
        assert!(
            problem.contains(field) && !problem.contains("private-value"),
            "{problem}"
        );
        assert_eq!(input.entries[0].status, Status::Conflict);
    }
}

#[test]
fn android_config_conflict_names_both_without_values() {
    let mut input = plan(
        ["first", "second"]
            .into_iter()
            .map(|name| {
                entry(
                    Path::new("."),
                    name,
                    "application",
                    json!([format!(
                        "<meta-data android:name='demo' android:value='private-{name}'/>"
                    )]),
                )
            })
            .collect(),
    );
    let message = rejected(&mut input).to_string();
    assert!(
        message.contains("first") && message.contains("second") && !message.contains("private-"),
        "{message}"
    );
}

// 使用 tests/fixtures/android/Indep.java 经 d8 --min-api 26 编译的样本，普通测试无需 SDK。
fn dex() -> Vec<u8> {
    let hex = include_str!("../../../tests/fixtures/android/independent.hex").trim();
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

#[test]
fn android_dex_separate_inputs_and_duplicate_class() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::write(dir.join("a.dex"), dex()).unwrap();
    fs::write(dir.join("b.jar"), archive(&[("probe/Indep.class", b"dup")])).unwrap();
    let mut input = plan(vec![entry(dir, "first", "libraries", json!(["a.dex"]))]);
    let mut duplicate = input.clone();
    let out = resolve(&mut input, "app.test").unwrap();
    assert!(out.libraries.is_empty());
    assert_eq!(out.dex, vec![dir.join("a.dex")]);
    duplicate
        .entries
        .push(entry(dir, "second", "libraries", json!(["b.jar"])));
    let err = rejected(&mut duplicate).to_string();
    assert!(
        err.contains("first") && err.contains("second") && err.contains("probe/Indep"),
        "{err}"
    );
}

#[test]
fn android_dex_reject_corrupt_or_truncated() {
    let temp = tempfile::tempdir().unwrap();
    let mut corrupt = dex();
    corrupt[235] ^= 1;
    for bytes in [b"dex\n035\0".to_vec(), corrupt, vec![0; 112]] {
        fs::write(temp.path().join("bad.dex"), bytes).unwrap();
        let mut input = plan(vec![entry(
            temp.path(),
            "first",
            "libraries",
            json!(["bad.dex"]),
        )]);
        let err = rejected(&mut input).to_string();
        assert!(err.contains("无效") && err.contains("DEX"), "{err}");
    }
}

fn rejected(input: &mut ModulePlan) -> anyhow::Error {
    resolve(input, "app.test").unwrap();
    input.check().unwrap_err()
}

#[test]
fn android_config_collect_all_conflicts() {
    let mut input = plan(vec![
        entry(Path::new("."), "one", "libraries", json!(["missing.jar"])),
        entry(Path::new("."), "two", "permissions", json!(["??"])),
    ]);
    let problem = rejected(&mut input).to_string();
    assert!(
        problem.contains("one") && problem.contains("two"),
        "{problem}"
    );
}

#[test]
fn android_config_placeholders_cannot_claim_host_provider() {
    let temp = tempfile::tempdir().unwrap();
    for aar in [false, true] {
        let fragment = r#"<provider android:name="probe.Probe" android:authorities="${applicationId}.${HOST}"/>"#;
        let claim = if aar {
            let manifest = format!(
                r#"<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="p.aar"><application>{fragment}</application></manifest>"#
            );
            fs::write(
                temp.path().join("test.aar"),
                archive(&[("AndroidManifest.xml", manifest.as_bytes())]),
            )
            .unwrap();
            entry(temp.path(), "dep", "libraries", json!(["test.aar"]))
        } else {
            entry(temp.path(), "dep", "application", json!([fragment]))
        };
        let mut input = plan(vec![
            entry(
                temp.path(),
                "app",
                "manifestPlaceholders",
                json!({"HOST":"files"}),
            ),
            claim,
        ]);
        let problem = rejected(&mut input).to_string();
        assert!(
            problem.contains("NSH") && !problem.contains("files"),
            "{problem}"
        );
    }
}
