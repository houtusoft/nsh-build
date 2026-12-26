use anyhow::{Context, Result, bail, ensure};
use std::{
    ffi::OsString,
    path::Path,
    process::{Command, ExitCode, ExitStatus},
};
pub fn platform(target: &str) -> Result<&'static str> {
    match target {
        "win" | "windows" => Ok("windows"),
        "mac" | "macos" => Ok("macos"),
        "linux" => Ok("linux"),
        _ => bail!("未知平台 {target}"),
    }
}
fn run_target(verb: &str, target: &str) -> Result<&'static str> {
    if target == "gpui" {
        ensure!(
            verb == "dev",
            "gpui 仅支持开发运行（dev / run），不支持打包"
        );
        return Ok("gpui");
    }
    platform(target)
}
pub fn run(root: &Path, verb: &str, target: Option<&str>, args: &[OsString]) -> Result<ExitCode> {
    ensure!(
        !args
            .iter()
            .any(|a| a == "--target" || a.to_string_lossy().starts_with("--target=")),
        "请通过位置参数指定目标平台"
    );
    let action = if verb == "dev" { "run" } else { "package" };
    let platform = match target {
        None if verb == "dev" => std::env::consts::OS,
        _ => run_target(verb, target.unwrap_or(std::env::consts::OS))?,
    };
    let mut cmd = Command::new("nsh");
    cmd.current_dir(root).arg(action);
    if verb != "dev" || target.is_some() {
        cmd.args(["--target", platform]);
    }
    cmd.args(args);
    let help = args
        .iter()
        .take_while(|a| *a != "--")
        .any(|a| a == "--help" || a == "-h");
    let status = if help {
        cmd.status()
    } else {
        // 只显示命令和平台，避免把签名参数等用户输入写进日志。
        eprintln!("› nsh {action} · {platform}");
        launch(cmd)
    }
    .context("无法运行 nsh，请检查 PATH")?;
    Ok(ExitCode::from(status.code().unwrap_or(1) as u8))
}

fn launch(mut cmd: Command) -> std::io::Result<ExitStatus> {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use std::io::IsTerminal;
        if std::io::stderr().is_terminal()
            && std::env::var_os("TERM").is_none_or(|t| t != "dumb")
            && let Ok(tty) = terminal::open()
        {
            return terminal::run(cmd, tty);
        }
    }
    cmd.status()
}

// NSH 按 stderr 是否为终端选择进度动画。仅为这个流创建伪终端，保留 stdin 和 stdout。
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod terminal {
    use super::*;
    use nix::{
        errno::Errno,
        fcntl::{FcntlArg, FdFlag, fcntl},
        poll::{PollFd, PollFlags, poll},
        pty::{OpenptyResult, Winsize, openpty},
        sys::termios::{OutputFlags, tcgetattr},
        unistd::read,
    };
    use std::{
        io::{self, Write},
        os::fd::AsFd,
        time::Instant,
    };

    pub(super) fn open() -> io::Result<OpenptyResult> {
        let (rows, cols) = console::Term::stderr().size();
        let size = Winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let mut attrs = tcgetattr(io::stderr())?;
        // 换行转换由外层终端处理一次即可。
        attrs.output_flags.remove(OutputFlags::OPOST);
        let tty = openpty(Some(&size), Some(&attrs))?;
        for fd in [&tty.master, &tty.slave] {
            fcntl(fd, FcntlArg::F_SETFD(FdFlag::FD_CLOEXEC))?;
        }
        Ok(tty)
    }

    pub(super) fn run(mut cmd: Command, tty: OpenptyResult) -> io::Result<ExitStatus> {
        // cmd 持有写端直到排空数据，避免 macOS 在子进程退出时丢掉最后一段输出。
        let mut child = cmd.stderr(tty.slave).spawn()?;
        if let Err(err) = forward(&tty.master, &mut child) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(err);
        }
        child.wait()
    }

    fn forward(master: &std::os::fd::OwnedFd, child: &mut std::process::Child) -> io::Result<()> {
        let start = Instant::now();
        let mut pending = true;
        let mut shown = 0;
        let mut buf = [0; 8192];
        let mut fds = [PollFd::new(master.as_fd(), PollFlags::POLLIN)];
        let mut out = io::stderr();
        loop {
            // 退出后只读剩余数据，避免后代进程持有写端导致一直等不到 EOF。
            let exited = child.try_wait()?.is_some();
            let ready = match poll(&mut fds, if exited { 0u16 } else { 100 }) {
                Err(Errno::EINTR) => continue,
                other => other?,
            };
            if ready == 0 && !exited {
                let secs = start.elapsed().as_secs();
                if pending && secs >= 3 && secs != shown {
                    let msg = format!("等待 NSH CLI 输出… {secs}s");
                    let width = usize::from(console::Term::stderr().size().1).saturating_sub(1);
                    write!(out, "\r\x1b[2K{}", console::truncate_str(&msg, width, "…"))?;
                    shown = secs;
                }
                continue;
            }
            if shown != 0 {
                out.write_all(b"\r\x1b[2K")?;
                shown = 0;
            }
            if ready == 0 {
                return Ok(());
            }
            match read(master, &mut buf) {
                Err(Errno::EINTR) => continue,
                Ok(0) => return Ok(()),
                n => out.write_all(&buf[..n?])?,
            }
            pending = false;
        }
    }
}
