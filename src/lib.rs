//! 原生工程调用同一个 Rust 构建入口，避免命令行和 IDE 产生两套产物。
mod android;
mod artifacts;
mod devices;
mod host;
mod ios;
mod metadata;
mod nsh;
mod progress;
mod project;
#[cfg(test)]
mod tests;

use anyhow::{Context, Result, ensure};
use clap::ValueEnum;
use std::{
    fs,
    io::IsTerminal,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub enum Platform {
    Ios,
    Android,
}

impl Platform {
    fn name(self) -> &'static str {
        match self {
            Self::Ios => "ios",
            Self::Android => "android",
        }
    }
}

mod cli;
mod desktop;
mod doctor;
pub use cli::{run, run_cli};

fn nsh_build_id() -> Result<String> {
    output(Command::new("nsh").arg("--version"))
}

fn nsh_version() -> Result<String> {
    let line = nsh_build_id()?;
    Ok(line
        .split_whitespace()
        .nth(1)
        .context("无法识别 NSH 版本")?
        .to_owned())
}

// 同一平台的两个 CLI 不应同时更新原生构建目录或替换同一组导出文件。
// IDE 回调使用独立的编译锁，不能重复获取这里的锁。
fn platform_lock(root: &Path, platform: Platform) -> Result<fs::File> {
    let dir = root.join(".nsh/mobile").join(platform.name());
    let path = dir.join("cli.lock");
    host::no_links(root, &path)?;
    fs::create_dir_all(&dir)?;
    let file = fs::File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&path)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => {
            progress::phase("等待同平台的其他构建结束", || {
                file.lock()?;
                Ok(file)
            })
        }
        Err(err) => Err(err.into()),
    }
}

#[derive(Default, clap::Parser, Clone, Copy)]
struct MobileOptions {
    #[arg(long)]
    managed: bool,
    #[arg(long)]
    verbose: bool,
    #[arg(long)]
    no_logs: bool,
    #[arg(long)]
    no_install: bool,
    #[arg(long)]
    keep_symbols: bool,
}

pub fn dev(root: &Path, platform: Platform) -> Result<()> {
    dev_with_options(
        &host::HostLayout::resolve(root, platform, host::HostKind::Owned)?,
        MobileOptions::default(),
        false,
    )
}

fn dev_with_options(
    layout: &host::HostLayout,
    options: MobileOptions,
    allow_exec: bool,
) -> Result<()> {
    let root = &layout.app_root;
    let platform = layout.platform;
    let device = pick(platform)?;
    let lock = platform_lock(root, platform)?;
    layout.materialize()?;
    match platform {
        Platform::Ios => ios::dev(layout, &device, options, lock, allow_exec),
        Platform::Android => android::dev(layout, &device, options, lock),
    }
}

fn pick(platform: Platform) -> Result<devices::Device> {
    let list = match platform {
        Platform::Ios => progress::phase("查找 iOS 设备和模拟器", ios::list)?,
        Platform::Android => progress::phase("查找 Android 设备", android::list)?,
    };
    let selected = devices::select(&list)?;
    println!("{} {}", console::style("✓").green(), selected.label);
    Ok(selected.clone())
}

pub fn build(root: &Path, platform: Platform, package: bool) -> Result<()> {
    build_with_options(
        root,
        platform,
        package,
        MobileOptions {
            no_install: true,
            ..Default::default()
        },
    )
}

fn build_with_options(
    root: &Path,
    platform: Platform,
    package: bool,
    options: MobileOptions,
) -> Result<()> {
    let device = if !package
        && !options.no_install
        && std::io::stdin().is_terminal()
        && std::io::stdout().is_terminal()
    {
        println!("Release · 选定后将安装到此设备，可能更新同包名应用。仅编译请用 --no-install。");
        Some(pick(platform)?)
    } else {
        None
    };
    let _lock = platform_lock(root, platform)?;
    match platform {
        Platform::Ios => ios::release(root, package, device.as_ref(), options),
        Platform::Android => android::release(root, package, device.as_ref(), options),
    }
}

fn checked(cmd: &mut Command) -> Result<()> {
    let tool = cmd.get_program().to_string_lossy().into_owned();
    let status = cmd.status().with_context(|| format!("无法运行 {tool}"))?;
    ensure!(status.success(), "{tool} 执行失败 ({status})");
    Ok(())
}

fn output(cmd: &mut Command) -> Result<String> {
    let tool = cmd.get_program().to_string_lossy().into_owned();
    let out = cmd.output().with_context(|| format!("无法运行 {tool}"))?;
    ensure!(
        out.status.success(),
        "{tool} 执行失败 ({})\n{}{}",
        out.status,
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

fn write_changed(path: &Path, data: impl AsRef<[u8]>) -> Result<()> {
    if fs::read(path).ok().as_deref() != Some(data.as_ref()) {
        fs::create_dir_all(path.parent().context("缺少父目录")?)?;
        fs::write(path, data)?;
    }
    Ok(())
}

fn copy_dir(src: &Path, dst: &Path) -> Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let dest = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &dest)?;
        } else if entry.file_type()?.is_file() {
            fs::copy(entry.path(), dest)?;
        }
    }
    Ok(())
}

// 只切换本轮生成的条目。构建或校验失败时不触碰上一套可用的安装包和符号。
fn publish(stage: &Path, dest: &Path) -> Result<()> {
    let backup = tempfile::Builder::new()
        .prefix(".nsh-previous-")
        .tempdir_in(dest)?;
    let mut moved = Vec::new();
    let result = (|| -> Result<()> {
        for entry in fs::read_dir(stage)? {
            let entry = entry?;
            let target = dest.join(entry.file_name());
            let old = backup.path().join(entry.file_name());
            ensure!(
                !target.is_symlink(),
                "拒绝替换符号链接 {}",
                target.display()
            );
            if target.try_exists()? {
                fs::rename(&target, &old)?;
            }
            moved.push((entry.path(), target.clone(), old));
            fs::rename(entry.path(), target)?;
        }
        Ok(())
    })();
    if let Err(error) = result {
        let previous = backup.keep();
        for (src, target, old) in moved.into_iter().rev() {
            if target.try_exists()? {
                fs::rename(&target, src)?;
            }
            if old.try_exists()? {
                fs::rename(old, target)
                    .with_context(|| format!("原产物保留在 {}", previous.display()))?;
            }
        }
        fs::remove_dir(previous)?;
        return Err(error);
    }
    Ok(())
}

fn one_file(dir: &Path, extension: &str) -> Result<PathBuf> {
    let files = fs::read_dir(dir)
        .with_context(|| format!("无法读取 {}", dir.display()))?
        .map(|f| f.map(|e| e.path()))
        .collect::<std::io::Result<Vec<_>>>()?;
    let mut matching = files
        .into_iter()
        .filter(|f| f.extension().is_some_and(|v| v == extension));
    let file = matching
        .next()
        .with_context(|| format!("{} 中缺少 .{extension} 产物", dir.display()))?;
    ensure!(
        matching.next().is_none(),
        "{} 中存在多个 .{extension}，无法确定产物",
        dir.display()
    );
    Ok(file)
}
