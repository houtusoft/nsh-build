use super::{AppleInputs, Entry, Status, conflict};
use anyhow::{Result, ensure};

pub(super) fn collect(entry: &mut Entry, args: &mut Vec<String>) {
    let Some(list) = entry.value.as_array() else {
        conflict(entry, "预期字符串列表");
        return;
    };
    if !list.iter().all(|item| {
        item.as_str()
            .is_some_and(|s| !s.is_empty() && !s.contains(['\0', '\r', '\n']))
    }) {
        conflict(entry, "链接参数必须为非空字符串，不能包含 NUL 或换行");
        return;
    }
    args.extend(list.iter().filter_map(|v| v.as_str().map(str::to_owned)));
    entry.status = Status::Applied;
    entry.reason = "按声明顺序传给 Xcode 最终链接".into();
}

// Clang 的 GNU 风格响应文件，在双引号内同时转义反斜线和双引号。
pub(super) fn response(args: &[String]) -> String {
    let mut contents = String::new();
    for arg in args {
        contents.push('"');
        for c in arg.chars() {
            if matches!(c, '\\' | '"') {
                contents.push('\\');
            }
            contents.push(c);
        }
        contents.push_str("\"\n");
    }
    contents
}

// 仅接受 NSH 0.9 的已知 bin 脚本结构。描述阶段脚本可能完全没有链接输出。
// 模拟器 __entitlements 由 Xcode 的 ProcessProductPackaging 与 Ld 接管。
pub(crate) fn check_runner_script(
    script: &str,
    inputs: &AppleInputs,
    simulator: bool,
) -> Result<()> {
    let body: Vec<_> = script
        .lines()
        .map(str::trim)
        .filter(|line| !line.starts_with("//") && !line.is_empty())
        .collect();
    let mut expected = vec![
        "fn main() {",
        r#"println!("cargo:rerun-if-changed=build.rs");"#,
    ];
    if simulator && body.iter().any(|s| s.contains("simulator.xcent")) {
        expected.extend([
            r#"println!("cargo:rerun-if-changed=simulator.xcent");"#,
            r#"let entitlements = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("simulator.xcent");"#,
            r#"for argument in ["-Xlinker", "-sectcreate", "-Xlinker", "__TEXT", "-Xlinker", "__entitlements", "-Xlinker"] {"#,
            r#"println!("cargo:rustc-link-arg-bins={argument}");"#,
            "}",
            r#"println!("cargo:rustc-link-arg-bins={}", entitlements.display());"#,
        ]);
    }
    let args = format!("let arguments: &[&str] = &{:?};", inputs.args);
    if body.iter().any(|s| s.starts_with("let arguments:")) {
        expected.extend([
            args.as_str(),
            "for argument in arguments {",
            r#"println!("cargo:rustc-link-arg-bins={argument}");"#,
            "}",
        ]);
    }
    expected.push("}");
    ensure!(
        body == expected,
        "无法确认 build.rs 的 bin 链接输出与 ios.linkerArgs 等价，请检查 NSH 版本和目标依赖"
    );
    Ok(())
}
