use anyhow::{Context, Result, bail, ensure};
use std::{
    ffi::OsString,
    path::Path,
    process::{Command, ExitCode},
};
pub fn platform(target: &str) -> Result<&'static str> {
    match target {
        "win" | "windows" => Ok("windows"),
        "mac" | "macos" => Ok("macos"),
        "linux" => Ok("linux"),
        _ => bail!("未知平台 {target}"),
    }
}
pub fn run(root: &Path, verb: &str, target: Option<&str>, args: &[OsString]) -> Result<ExitCode> {
    ensure!(
        !args
            .iter()
            .any(|a| a == "--target" || a.to_string_lossy().starts_with("--target=")),
        "请通过位置参数指定目标平台"
    );
    let mut cmd = Command::new("nsh");
    cmd.current_dir(root)
        .arg(if verb == "dev" { "run" } else { "package" });
    if verb != "dev" || target.is_some() {
        cmd.args([
            "--target",
            platform(target.unwrap_or(std::env::consts::OS))?,
        ]);
    }
    let status = cmd
        .args(args)
        .status()
        .context("无法运行 nsh，请检查 PATH")?;
    Ok(ExitCode::from(status.code().unwrap_or(1) as u8))
}
