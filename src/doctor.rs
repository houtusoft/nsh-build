use crate::{
    Platform, android, checked, cli, desktop,
    host::{HostKind, HostLayout},
};
use anyhow::{Result, ensure};
use std::{path::Path, process::Command};
pub fn check(root: &Path, target: Option<&str>, kind: HostKind) -> Result<()> {
    let version = crate::nsh_version()?;
    println!(
        "nsh-build {} · {}\nNSH {version} · {}",
        env!("CARGO_PKG_VERSION"),
        std::env::current_exe()?.display(),
        which::which("nsh")?.display()
    );
    let specific = cli::mobile(target);
    ensure!(
        specific.is_some() || kind == HostKind::Owned,
        "doctor --managed 需指定 ios 或 android"
    );
    if let Some(name) = target
        && specific.is_none()
    {
        desktop::platform(name)?;
        return Ok(());
    }
    for os in [Platform::Ios, Platform::Android] {
        if specific.is_some() && specific != Some(os) {
            continue;
        }
        if specific.is_none()
            && (!root.join("platform").join(os.name()).exists()
                || (os == Platform::Ios && !cfg!(target_os = "macos")))
        {
            println!("跳过 {}，当前宿主或工程未接入", os.name());
            continue;
        }
        println!("{}", HostLayout::resolve(root, os, kind)?.check(&version)?);
        if kind == HostKind::Managed {
            crate::metadata::check_managed_config(root, os)?;
        }
        let targets = crate::output(Command::new("rustup").args([
            "target",
            "list",
            "--installed",
            "--toolchain",
            "nightly",
        ]))?;
        let required: &[&str] = match os {
            Platform::Ios => {
                checked(Command::new("xcodebuild").arg("-version"))?;
                &[
                    "aarch64-apple-ios",
                    if cfg!(target_arch = "aarch64") {
                        "aarch64-apple-ios-sim"
                    } else {
                        "x86_64-apple-ios"
                    },
                ]
            }
            Platform::Android => {
                checked(Command::new("java").arg("-version"))?;
                checked(android::adb().arg("version"))?;
                &[
                    "aarch64-linux-android",
                    "armv7-linux-androideabi",
                    "x86_64-linux-android",
                ]
            }
        };
        for triple in required {
            ensure!(
                targets.lines().any(|line| line == *triple),
                "nightly 缺少 {triple}"
            );
            println!("  {triple}");
        }
    }
    Ok(())
}
