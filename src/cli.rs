use crate::{
    Platform, desktop, doctor,
    host::{HostKind, HostLayout},
    nsh, project,
};
use anyhow::{Result, ensure};
use clap::{Args, Parser, Subcommand};
use std::{ffi::OsString, path::PathBuf, process::ExitCode};
#[derive(Parser)]
#[command(version, about = "构建和运行 NSH 应用")]
struct Cli {
    #[arg(long)]
    project_root: Option<PathBuf>,
    #[command(subcommand)]
    action: Action,
}
#[derive(Args)]
struct TargetArgs {
    /// ios、android、macos、windows、linux、gpui（仅 dev）。省略时使用当前桌面
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    target_and_options: Vec<OsString>,
}
#[derive(Subcommand)]
enum Action {
    /// 在空目录初始化移动端工程
    Init { platform: Platform },
    /// 升级自有工程的接入脚本、Android 返回配置和 NSH 版本记录，省略平台时检查所有已有工程
    Upgrade {
        platform: Option<Platform>,
        /// 只显示预计变更，不写入文件
        #[arg(long)]
        dry_run: bool,
    },
    /// 运行桌面应用或选择移动设备启动 Debug 并跟随日志。移动端可加 --managed、--verbose、--no-logs
    #[command(alias = "run")]
    Dev(TargetArgs),
    /// 构建 Release 应用。移动端在交互终端选择设备并安装，可加 --no-install、--keep-symbols、--verbose
    Build(TargetArgs),
    /// 导出安装包和调试符号。移动端无需设备，可加 --verbose
    Package(TargetArgs),
    /// 检查指定平台或当前已接入的平台
    Doctor {
        target: Option<String>,
        /// 只读检查 ios 或 android 的托管 Debug 环境
        #[arg(long)]
        managed: bool,
    },
    /// 按目标检查原生依赖，可能运行 Cargo 描述构建，不安装应用
    Inspect(nsh::inspect::Inspect),
    #[command(hide = true)]
    Native(nsh::Native),
}
pub fn run() -> Result<ExitCode> {
    run_inner(false)
}

/// 仅供独立 CLI 入口使用，允许将前台进程交给最终命令。库调用仍返回调用方。
pub fn run_cli() -> Result<ExitCode> {
    run_inner(true)
}

fn run_inner(allow_exec: bool) -> Result<ExitCode> {
    let args = Cli::parse();
    let root = project::resolve_root(&std::env::current_dir()?, args.project_root.as_deref())?;
    match args.action {
        Action::Init { platform } => project::init(&root, platform, &crate::nsh_version()?)?,
        Action::Upgrade { platform, dry_run } => {
            project::upgrade(&root, platform, &crate::nsh_version()?, dry_run)?
        }
        Action::Doctor { target, managed } => {
            doctor::check(&root, target.as_deref(), HostKind::from_managed(managed))?
        }
        Action::Inspect(options) => return options.run(&root),
        Action::Native(options) => nsh::compile(&root, &options)?,
        action => {
            let (verb, params) = match action {
                Action::Dev(p) => ("dev", p),
                Action::Build(p) => ("build", p),
                Action::Package(p) => ("package", p),
                _ => unreachable!(),
            };
            // clap 会吞掉首个位置参数前的 --。保留它对帮助和未知位置参数的转发语义。
            let raw = std::env::args_os().collect::<Vec<_>>();
            let explicit_forward = raw
                .len()
                .checked_sub(params.target_and_options.len() + 1)
                .and_then(|i| raw.get(i))
                .is_some_and(|s| s == "--");
            let mut rest = params.target_and_options.as_slice();
            let target = if !explicit_forward
                && let Some(t) = rest
                    .first()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.starts_with('-'))
            {
                rest = &rest[1..];
                Some(t)
            } else {
                None
            };
            if !explicit_forward && rest.first().is_some_and(|s| s == "--") {
                rest = &rest[1..];
            } else if !explicit_forward
                && (rest.first().is_some_and(|s| s == "--help" || s == "-h")
                    || (mobile(target).is_some()
                        && rest.iter().any(|s| s == "--help" || s == "-h")))
            {
                if let Some(os) = mobile(target) {
                    let (flag, help) = match verb {
                        "dev" => (
                            " [--managed] [--no-logs]",
                            "  --managed  仅在缓存中生成 Debug 宿主，要求目标平台无自有工程\n  --no-logs  启动后退出，不跟随应用日志",
                        ),
                        "build" => (
                            " [--no-install] [--keep-symbols]",
                            "  --no-install  仅构建 Release，不选设备和安装。非交互环境默认启用\n  --keep-symbols  在 Release 应用中保留原生符号，仅供调试",
                        ),
                        _ => ("", "  导出 Release 安装包和调试符号，不选择设备"),
                    };
                    println!(
                        "nsh-build {verb} {} [--verbose]{flag}\n  --verbose  显示完整构建输出\n{help}",
                        os.name()
                    );
                    return Ok(ExitCode::SUCCESS);
                }
                println!("nsh-build {verb} [ios|android|macos|windows|linux|gpui] [-- NSH 参数]");
                return Ok(ExitCode::SUCCESS);
            }
            if let Some(os) = mobile(target) {
                let opts = crate::MobileOptions::try_parse_from(
                    std::iter::once(OsString::from(format!("nsh-build {verb} {}", os.name())))
                        .chain(rest.iter().cloned()),
                )?;
                ensure!(
                    !opts.keep_symbols || verb == "build",
                    "--keep-symbols 仅用于 build"
                );
                ensure!(!opts.no_logs || verb == "dev", "--no-logs 仅用于 dev");
                ensure!(
                    !opts.no_install || verb == "build",
                    "--no-install 仅用于 build"
                );
                ensure!(
                    !opts.managed || verb == "dev",
                    "--managed 仅支持移动端 Debug，请使用 dev 或 run"
                );
                let layout = HostLayout::resolve(&root, os, HostKind::from_managed(opts.managed))?;
                let info = layout.check(&crate::nsh_version()?)?;
                if opts.verbose {
                    println!("{info}");
                }
                if verb == "dev" {
                    crate::dev_with_options(&layout, opts, allow_exec)?;
                } else {
                    crate::build_with_options(&root, os, verb == "package", opts)?;
                }
            } else {
                return desktop::run(&root, verb, target, rest);
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}
pub fn mobile(target: Option<&str>) -> Option<Platform> {
    match target {
        Some("ios") => Some(Platform::Ios),
        Some("android") => Some(Platform::Android),
        _ => None,
    }
}
