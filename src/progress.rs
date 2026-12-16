//! 移动端开发过程的阶段提示、终端动画和实时构建输出。
use anyhow::{Context, Result, ensure};
use console::{Term, style, truncate_str};
use std::{
    io::{self, BufRead, BufReader, IsTerminal, Write},
    process::Command,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

pub(crate) fn interactive() -> bool {
    io::stdout().is_terminal() && std::env::var_os("TERM").is_none_or(|t| t != "dumb")
}

// Cargo 运行在 Gradle 管道或 Xcode 的临时文件后面，只有外层能判断终端能力。
pub(crate) fn cargo_color() -> &'static str {
    match std::env::var("CARGO_TERM_COLOR").as_deref() {
        Ok("always") => "always",
        Ok("never") => "never",
        _ if interactive()
            && console::colors_enabled()
            && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty()) =>
        {
            "always"
        }
        _ => "never",
    }
}

pub(crate) fn phase<T>(name: &str, work: impl FnOnce() -> Result<T>) -> Result<T> {
    let start = Instant::now();
    let result = if interactive() {
        thread::scope(|scope| {
            let (stop, recv) = mpsc::channel::<()>();
            scope.spawn(move || {
                let term = Term::stdout();
                for tick in 0.. {
                    let time = start.elapsed().as_secs();
                    let dots = [".", "..", "..."][tick % 3];
                    let msg = format!("› {name}{dots:<3}   {time}s");
                    let width = usize::from(term.size().1).saturating_sub(1).max(2);
                    let mut out = io::stdout().lock();
                    let _ = write!(
                        out,
                        "\r\x1b[2K{}",
                        style(truncate_str(&msg, width, "…")).cyan()
                    );
                    let _ = out.flush();
                    drop(out);
                    if recv.recv_timeout(Duration::from_millis(300))
                        != Err(mpsc::RecvTimeoutError::Timeout)
                    {
                        break;
                    }
                }
            });
            let result = work();
            drop(stop);
            result
        })
    } else {
        println!("› {name}…");
        work()
    };
    let clear = if interactive() { "\r\x1b[2K" } else { "" };
    let mark = if result.is_ok() {
        style("✓").green()
    } else {
        style("✗").red()
    };
    println!(
        "{clear}{mark} {name}  {:.1}s",
        start.elapsed().as_secs_f32()
    );
    result.with_context(|| name.to_owned())
}

// 合并子进程的标准输出和错误流，保持诊断顺序。只折叠构建系统已知的冗余信息。
pub(crate) fn stream(name: &str, mut cmd: Command, verbose: bool) -> Result<()> {
    phase(name, move || {
        let (reader, writer) = io::pipe()?;
        let mut child = cmd
            .stdout(writer.try_clone()?)
            .stderr(writer)
            .spawn()
            .with_context(|| format!("无法启动 {}", cmd.get_program().to_string_lossy()))?;
        drop(cmd);
        let mut reader = BufReader::new(reader);
        let mut buf = Vec::new();
        let mut entitlements = false;
        let mut profile = false;
        let result = (|| -> io::Result<()> {
            loop {
                buf.clear();
                if reader.read_until(b'\n', &mut buf)? == 0 {
                    break;
                }
                if !verbose {
                    let text = String::from_utf8_lossy(&buf);
                    // Xcode 将描述文件的 UUID 单独缩进到下一行。
                    let after_profile = profile;
                    profile = text.starts_with("    Provisioning Profile:");
                    if after_profile && text.trim().starts_with('(') && text.trim().ends_with(')') {
                        continue;
                    }
                    if text.trim() == "Entitlements:" {
                        entitlements = true;
                        continue;
                    }
                    if entitlements {
                        if text.trim() == "}" {
                            entitlements = false;
                            continue;
                        }
                        if text.trim() == "{" || text.trim_start().starts_with('"') {
                            continue;
                        }
                        if !text.trim().is_empty() {
                            entitlements = false;
                        }
                    }
                }
                line(&buf, verbose)?;
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = child.kill();
        }
        let status = child.wait()?;
        result?;
        ensure!(status.success(), "{name}执行失败 ({status})");
        Ok(())
    })
}

// 保留原始诊断和未知行。仅精简 Xcode 的固定任务名及 Gradle 的未执行任务。
fn compact(line: &str) -> Option<&str> {
    if line.contains("error:")
        || line.contains("warning:")
        || line.contains("failed")
        || line.contains("Error:")
    {
        return Some(line);
    }
    let task = line.split_whitespace().next()?;
    if line.starts_with("> Task ")
        && [" UP-TO-DATE", " NO-SOURCE", " SKIPPED", " FROM-CACHE"]
            .iter()
            .any(|s| line.ends_with(s))
    {
        return None;
    }
    if line.starts_with("✓ built the Rust app ") {
        return Some("✓ NSH 资源已生成");
    }
    // 只对匹配用的文本去色，保留原始 Cargo 状态和诊断的 ANSI 样式。
    if task == "Compiling"
        || (line.contains("Compiling")
            && console::strip_ansi_codes(line).split_whitespace().next() == Some("Compiling"))
    {
        return Some(line.split(" (/").next().unwrap_or(line));
    }
    if line.starts_with('/') && line.contains("/target/mobile/ios/Build/") && !line.contains(": ") {
        return None;
    }
    if [
        "    export ",
        "    cd ",
        "    /Applications/",
        "    /bin/",
        "    /usr/",
        "    builtin-",
        "    write-file ",
        "    NSH_BUILD_BIN = ",
        "    ONLY_ACTIVE_ARCH = ",
        "    DEVELOPMENT_TEAM = ",
        "note: Emplaced ",
        "note: Run script build phase ",
        "Command line invocation:",
        "Build settings from command line:",
        "Build description ",
        "note: Target dependency graph",
        "note: Building targets",
        "    Target '",
        "    Signing Identity:",
        "    Provisioning Profile:",
        "/* com.apple.actool.compilation-results",
        "Exported ",
        "Consider enabling configuration cache",
        "Device already booted",
        "Monitoring boot status for ",
    ]
    .iter()
    .any(|s| line.starts_with(s))
    {
        return None;
    }
    if line.contains("appintentsmetadataprocessor[")
        || line.contains("appintentsnltrainingprocessor[")
        || line.contains("IDEDistributionLogging _createLoggingBundleAtPath")
    {
        return None;
    }
    match task {
        "CreateBuildDescription" => Some("› Xcode · 准备构建"),
        "CompileAssetCatalogVariant" => Some("› Xcode · 编译资源目录"),
        "SwiftDriver" => Some("› Xcode · 编译 Swift"),
        "Ld" => Some("› Xcode · 链接应用"),
        "GenerateDSYMFile" => Some("› Xcode · 生成 dSYM"),
        "CodeSign" => Some("› Xcode · 签名"),
        "Validate" => Some("› Xcode · 验证应用"),
        "PhaseScriptExecution" if line.contains("NSH") => Some("› Xcode · 执行 NSH 构建脚本"),
        "ComputePackagePrebuildTargetDependencyGraph"
        | "CreateBuildRequest"
        | "SendProjectDescription"
        | "CreateBuildOperation"
        | "ComputeTargetDependencyGraph"
        | "GatherProvisioningInputs"
        | "CreateBuildDirectory"
        | "ClangStatCache"
        | "WriteAuxiliaryFile"
        | "SymLink"
        | "MkDir"
        | "ProcessProductPackaging"
        | "ProcessProductPackagingDER"
        | "GenerateAssetSymbols"
        | "SwiftGeneratePch"
        | "SwiftDriverJobDiscovery"
        | "SwiftMergeGeneratedHeaders"
        | "Copy"
        | "LinkAssetCatalog"
        | "ProcessInfoPlistFile"
        | "CopySwiftLibs"
        | "ExtractAppIntentsMetadata"
        | "AppIntentsSSUTraining"
        | "Strip"
        | "SetOwnerAndGroup"
        | "SetMode"
        | "RegisterExecutionPolicyException"
        | "Touch"
        | "PruneExplicitPrecompiledModules"
        | "ExecuteExternalTool" => None,
        _ if line.starts_with("SwiftDriver")
            || line.starts_with("SwiftCompile normal ")
            || line == "Prepare packages" =>
        {
            None
        }
        _ => Some(line),
    }
}

pub(crate) fn line(buf: &[u8], verbose: bool) -> io::Result<()> {
    let text = String::from_utf8_lossy(buf);
    let mut line = text.trim_end();
    if !verbose {
        let Some(short) = compact(line) else {
            return Ok(());
        };
        line = short;
    }
    let clear = if interactive() { "\r\x1b[2K" } else { "" };
    writeln!(io::stdout().lock(), "{clear}{line}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_keeps_cargo_colors_and_diagnostics() {
        let status = "\x1b[1m\x1b[92m   Compiling\x1b[0m app v1.0.0";
        assert_eq!(compact(&format!("{status} (/path/to/app)")), Some(status));
        let error = "\x1b[1m\x1b[91merror[E0308]\x1b[0m: mismatched types (/path/to/app)";
        assert_eq!(compact(error), Some(error));
    }
}
