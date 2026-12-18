use super::*;
use crate::{Platform, metadata::Entry};
use serde_json::{Value, json};
use std::fs;

fn entry(package: &str, field: &str, value: Value) -> Entry {
    Entry {
        package: package.into(),
        version: "1.0".into(),
        feature: None,
        source_ref: format!("cargo-{package}"),
        field: format!("ios.{field}"),
        status: Status::Unsupported,
        reason: String::new(),
        recovered: false,
        dir: Default::default(),
        value,
        is_app: package == "app",
    }
}

fn plan(entries: Vec<Entry>) -> ModulePlan {
    ModulePlan {
        entries,
        target: "aarch64-apple-ios-sim".into(),
        platform: Platform::Ios,
        config: json!({"locales":["zh-Hans","ja"]}),
        app_root: Default::default(),
    }
}

fn generate(entries: Vec<Entry>) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    let mut plan = plan(entries);
    let inputs = resolve(&mut plan, &root.path().join("absent")).unwrap();
    assert!(
        plan.entries.iter().all(|e| e.status == Status::Applied),
        "{:?}",
        plan.entries
    );
    let output = root.path().join("out");
    prepare(&inputs, &output).unwrap();
    write_inputs(&inputs, &output, root.path()).unwrap();
    root
}

fn read(root: &tempfile::TempDir, path: &str) -> Value {
    plist::from_file(root.path().join(path)).unwrap()
}

#[test]
fn ios_link_preserves_argument_boundaries_and_repetitions() {
    let out = generate(vec![
        entry(
            "one",
            "linkerArgs",
            json!(["-ObjC", "-force_load", "abc 1.a"]),
        ),
        entry(
            "two",
            "linkerArgs",
            json!(["-force_load", "a\\\"b 2.a", "-ObjC"]),
        ),
    ]);
    assert_eq!(
        fs::read_to_string(out.path().join("link.rsp")).unwrap(),
        r#""-ObjC"
"-force_load"
"abc 1.a"
"-force_load"
"a\\\"b 2.a"
"-ObjC"
"#
    );
    let empty = generate(vec![]);
    assert_eq!(fs::read(empty.path().join("link.rsp")).unwrap(), b"");
}

#[test]
fn ios_link_invalid_rejected_without_values() {
    for value in [
        json!([""]),
        json!(["bad\rarg"]),
        json!(["bad\narg"]),
        json!(["bad\0arg"]),
        json!([99]),
        json!("bad"),
    ] {
        let mut plan = plan(vec![entry("one", "linkerArgs", value)]);
        resolve(&mut plan, Path::new("absent")).unwrap();
        assert_eq!(plan.entries[0].status, Status::Conflict);
        assert!(!plan.entries[0].reason.contains("bad"));
    }
}

#[test]
fn ios_config_app_wins_and_filters_translation() {
    let out = generate(vec![
        entry(
            "app",
            "infoPlist",
            json!({"NSCameraUsageDescription":"own","List":[3,1]}),
        ),
        entry(
            "app",
            "infoPlistStrings",
            json!({"zh-Hans":{"CFBundleName":"应用"},"de":{}}),
        ),
        entry(
            "one",
            "infoPlist",
            json!({"NSCameraUsageDescription":"one","List":[1,2],"Copyright":"hello"}),
        ),
        entry(
            "two",
            "infoPlist",
            json!({"NSCameraUsageDescription":"two","List":[2,4]}),
        ),
        entry(
            "one",
            "infoPlistStrings",
            json!({"zh-Hans":{"NSCameraUsageDescription":"旧值","Copyright":"你好","Removed":"失效"},"de":{"Copyright":"Hallo"},"fr":{"Copyright":"Salut"}}),
        ),
    ]);
    let info = read(&out, "Info.plist");
    assert_eq!(info["NSCameraUsageDescription"], "own");
    assert_eq!(info["List"], json!([3, 1, 2, 4]));
    assert_eq!(
        info["CFBundleLocalizations"],
        json!(["en", "zh-Hans", "ja", "de"])
    );
    assert_eq!(info["CFBundleDisplayName"], "$(PRODUCT_NAME)");
    assert_eq!(
        read(&out, "localized/zh-Hans.lproj/InfoPlist.strings"),
        json!({"CFBundleName":"应用","Copyright":"你好"})
    );
    assert_eq!(
        read(&out, "localized/de.lproj/InfoPlist.strings"),
        json!({"Copyright":"Hallo"})
    );
    assert!(!out.path().join("localized/fr.lproj").exists());
}

#[test]
fn ios_config_rejects_reserved_and_invalid_entries() {
    for (field, v) in [
        (
            "entitlements",
            json!({"com.apple.developer.team-identifier":"secret"}),
        ),
        ("entitlements", json!({"keychain-access-groups":[true]})),
        ("infoPlist", json!({"UIApplicationSceneManifest":{}})),
        ("infoPlist", json!({"CFBundleIdentifier":"secret"})),
        ("infoPlist", json!({"Null":null})),
        ("infoPlist", json!({"CFBundleLocalizations":"secret"})),
        ("infoPlist", json!({"CFBundleLocalizations":[true]})),
        ("infoPlist", json!({"String":"secret\u{1}"})),
        ("infoPlist", json!({"Object":{"bad\0key":true}})),
        ("infoPlist", json!({"bad\0key":"secret"})),
        (
            "infoPlistStrings",
            json!({"zh_TW":{"CFBundleName":"invalid"}}),
        ),
        (
            "infoPlistStrings",
            json!({"zh-Hans":{"CFBundleIdentifier":"secret"}}),
        ),
        ("infoPlistStrings", json!({"zh-Hans":{"Unknown":"secret"}})),
    ] {
        let mut plan = plan(vec![entry("app", field, v)]);
        resolve(&mut plan, Path::new("absent")).unwrap();
        assert_eq!(plan.entries[0].status, Status::Conflict);
        assert!(!plan.entries[0].reason.contains("secret"));
    }
}

#[test]
fn ios_config_clash_identifies_both_crates_without_values() {
    let mut plan = plan(vec![
        entry("one", "entitlements", json!({"aps-environment":"SECRET_A"})),
        entry("two", "entitlements", json!({"aps-environment":"SECRET_B"})),
    ]);
    resolve(&mut plan, Path::new("absent")).unwrap();
    for e in plan.entries {
        assert_eq!(e.status, Status::Conflict);
        assert!(
            e.reason.contains("one")
                && e.reason.contains("two")
                && e.reason.contains("aps-environment")
        );
        assert!(!e.reason.contains("SECRET"));
    }
}

#[test]
fn ios_config_preserves_explicit_host_and_rejects_mismatch() {
    let host = tempfile::tempdir().unwrap();
    fs::create_dir(host.path().join("App")).unwrap();
    let path = host.path().join("App/Info.plist");
    plist::to_file_xml(&path, &json!({"NSCameraUsageDescription":"host"})).unwrap();
    let mut plan = plan(vec![entry(
        "lib",
        "infoPlist",
        json!({"NSCameraUsageDescription":"lib"}),
    )]);
    resolve(&mut plan, host.path()).unwrap();
    assert_eq!(plan.entries[0].status, Status::Conflict);
    assert!(plan.entries[0].reason.contains("App/Info.plist"));
    assert_eq!(
        read(&host, "App/Info.plist")["NSCameraUsageDescription"],
        "host"
    );
}

#[test]
fn ios_config_entitlements_need_fresh_scheme_preparation() {
    let root = tempfile::tempdir().unwrap();
    let out = root.path().join("out");
    let mut first = plan(vec![
        entry(
            "app",
            "entitlements",
            json!({"keychain-access-groups":["a"]}),
        ),
        entry(
            "lib",
            "entitlements",
            json!({"keychain-access-groups":["b","a"]}),
        ),
    ]);
    let inputs = resolve(&mut first, &root.path().join("absent")).unwrap();
    assert!(write_inputs(&inputs, &out, root.path()).is_err());
    prepare(&inputs, &out).unwrap();
    write_inputs(&inputs, &out, root.path()).unwrap();
    assert_eq!(
        read(&root, "App.entitlements")["keychain-access-groups"],
        json!(["a", "b"])
    );
    let disabled = resolve(&mut plan(vec![]), &root.path().join("absent")).unwrap();
    assert!(write_inputs(&disabled, &out, root.path()).is_err());
    prepare(&disabled, &out).unwrap();
    assert_eq!(read(&root, "out/App.entitlements"), json!({}));
}

#[test]
fn ios_link_accepts_only_equivalent_bin_directives() {
    let input = resolve(
        &mut plan(vec![entry("lib", "linkerArgs", json!(["-ObjC"]))]),
        Path::new("absent"),
    )
    .unwrap();
    let known = r#"//! 模拟 NSH 0.10 的注释 cargo:rustc-link-arg-bins
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let arguments: &[&str] = &["-ObjC"];
    for argument in arguments {
        println!("cargo:rustc-link-arg-bins={argument}");
    }
}
"#;
    check_runner_script(known, &input).unwrap();
    assert!(check_runner_script(&known.replace("-ObjC", "-force_load"), &input).is_err());
    assert!(
        check_runner_script(
            &known.replace("fn main() {", "fn main() { extra();"),
            &input,
        )
        .is_err()
    );
    let empty = r#"//! cargo:rustc-link-arg-bins
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
}
"#;
    check_runner_script(empty, &input).unwrap();
}

// 官方 CLI 打包过模拟器后，nsh build 可以保留这一段 bin 专用参数。
const SIMULATOR_SCRIPT: &str = r#"fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=simulator.xcent");
    let entitlements = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("simulator.xcent");
    for argument in ["-Xlinker", "-sectcreate", "-Xlinker", "__TEXT", "-Xlinker", "__entitlements", "-Xlinker"] {
        println!("cargo:rustc-link-arg-bins={argument}");
    }
    println!("cargo:rustc-link-arg-bins={}", entitlements.display());
}
"#;

#[test]
fn ios_link_device_accepts_cached_simulator_script_without_linker_args() {
    let inputs = AppleInputs::default();
    check_runner_script(SIMULATOR_SCRIPT, &inputs).unwrap();
    assert_eq!(link::response(&inputs.args), "");
}

#[test]
fn ios_link_device_checks_linker_args_after_cached_simulator_section() {
    let cached = SIMULATOR_SCRIPT.strip_suffix("}\n").unwrap().to_owned()
        + r#"    let arguments: &[&str] = &["-ObjC"];
    for argument in arguments {
        println!("cargo:rustc-link-arg-bins={argument}");
    }
}
"#;
    let mut device = plan(vec![entry("lib", "linkerArgs", json!(["-ObjC"]))]);
    device.target = "aarch64-apple-ios".into();
    let inputs = resolve(&mut device, Path::new("absent")).unwrap();
    check_runner_script(&cached, &inputs).unwrap();
    assert_eq!(link::response(&inputs.args), "\"-ObjC\"\n");
    for changed in [
        cached.replace("__entitlements", "__other"),
        cached.replace("-ObjC", "-force_load"),
    ] {
        assert!(check_runner_script(&changed, &inputs).is_err());
    }
}

#[test]
fn ios_config_infers_locales_only_from_active_runner() {
    let root = tempfile::tempdir().unwrap();
    let generated = root.path().join(".nsh/rust-describe");
    fs::create_dir_all(generated.join("rust-ios")).unwrap();
    fs::write(generated.join("translations.json"), r#"{"it":{}}"#).unwrap();
    for (main, should_exist) in [
        (
            ".translations_json(include_str!(\"translations.json\"))",
            true,
        ),
        ("", false),
    ] {
        fs::write(generated.join("rust-ios/main.rs"), main).unwrap();
        let mut plan = plan(vec![
            entry("dep", "infoPlist", json!({"Foo":"hello"})),
            entry("dep", "infoPlistStrings", json!({"it":{"Foo":"ciao"}})),
        ]);
        plan.config = json!({});
        plan.app_root = root.path().to_owned();
        let inputs = resolve(&mut plan, &root.path().join("absent")).unwrap();
        let out = root.path().join("out");
        prepare(&inputs, &out).unwrap();
        let stage = tempfile::tempdir().unwrap();
        write_inputs(&inputs, &out, stage.path()).unwrap();
        assert_eq!(
            stage
                .path()
                .join("localized/it.lproj/InfoPlist.strings")
                .exists(),
            should_exist
        );
    }
}

#[test]
fn ios_config_rejects_host_translation_collision_before_copy() {
    let host = tempfile::tempdir().unwrap();
    let lang = host.path().join("App/zh-Hans.lproj");
    fs::create_dir_all(&lang).unwrap();
    plist::to_file_xml(host.path().join("App/Info.plist"), &json!({})).unwrap();
    let existing = lang.join("InfoPlist.strings");
    fs::write(&existing, "host-owned").unwrap();
    let mut plan = plan(vec![entry(
        "app",
        "infoPlistStrings",
        json!({"zh-Hans":{"CFBundleName":"新名称"}}),
    )]);
    resolve(&mut plan, host.path()).unwrap();
    assert_eq!(plan.entries[0].status, Status::Conflict);
    assert!(
        plan.entries[0]
            .reason
            .contains("zh-Hans.lproj/InfoPlist.strings")
    );
    assert_eq!(fs::read_to_string(existing).unwrap(), "host-owned");
}

#[test]
fn ios_config_minimum_compares_numeric_versions() {
    assert_eq!(version("15.0.0"), version("15.0"));
    assert_eq!(version("15"), Some([15, 0, 0]));
    assert!(version("15.10") > version("15.9"));
    for bad in ["", "+15", "15.", "15.0.0.0", "15.beta", "4294967296"] {
        assert_eq!(version(bad), None);
    }
    let mut inputs = plan(vec![entry(
        "app",
        "infoPlist",
        json!({"MinimumOSVersion":"14.0"}),
    )]);
    resolve(&mut inputs, Path::new("absent")).unwrap();
    assert_eq!(inputs.entries[0].status, Status::Conflict);
}

#[test]
fn ios_config_equal_app_and_host_override_dependency() {
    let host = tempfile::tempdir().unwrap();
    fs::create_dir(host.path().join("App")).unwrap();
    let info = json!({"NSCameraUsageDescription":"host"});
    plist::to_file_xml(host.path().join("App/Info.plist"), &info).unwrap();
    let mut plan = plan(vec![
        entry("app", "infoPlist", info),
        entry(
            "lib",
            "infoPlist",
            json!({"NSCameraUsageDescription":"lib"}),
        ),
    ]);
    let merged = resolve(&mut plan, host.path()).unwrap();
    assert_eq!(
        merged.info["NSCameraUsageDescription"].as_string(),
        Some("host")
    );
    assert_eq!(plan.entries[1].status, Status::Applied);
}
