use anyhow::{Result, bail, ensure};
use serde_json::Value;
use std::io::{BufRead, Write};

#[derive(Clone)]
pub(crate) struct Device {
    pub id: String,
    pub label: String,
    pub simulator: bool,
    pub booted: bool,
}

pub(crate) fn choose<'a>(
    list: &'a [Device],
    input: &mut impl BufRead,
    out: &mut impl Write,
) -> Result<&'a Device> {
    ensure!(
        !list.is_empty(),
        "没有可用设备，请连接并授权真机或启动模拟器"
    );
    // 排序时已经把未启动的模拟器放在末尾。没有在线设备时直接展示全部。
    let mut visible = visible_count(list);
    let mut displayed = 0;
    loop {
        for (i, device) in list.iter().enumerate().take(visible).skip(displayed) {
            writeln!(out, "{:>2}. {}", i + 1, device.label)?;
        }
        displayed = visible;
        write!(out, "请选择设备 [1-{visible}")?;
        if visible < list.len() {
            write!(out, "，a 展开其余 {} 台模拟器", list.len() - visible)?;
        }
        write!(out, "，q 取消] ▶ ")?;
        out.flush()?;
        let mut line = String::new();
        if input.read_line(&mut line)? == 0 || line.trim().eq_ignore_ascii_case("q") {
            bail!("已取消，未安装应用");
        }
        if line.trim().eq_ignore_ascii_case("a") && visible < list.len() {
            visible = list.len();
            continue;
        }
        if let Ok(index) = line.trim().parse::<usize>()
            && (1..=visible).contains(&index)
        {
            return Ok(&list[index - 1]);
        }
        writeln!(out, "编号无效，请重新选择。")?;
    }
}

pub(crate) fn android(adb: &str) -> Vec<Device> {
    let mut devices = Vec::new();
    for line in adb.lines() {
        let mut fields = line.split_whitespace();
        let (Some(serial), Some("device")) = (fields.next(), fields.next()) else {
            continue;
        };
        let model = fields
            .find_map(|s| s.strip_prefix("model:"))
            .unwrap_or("Android")
            .replace('_', " ");
        let simulator = serial.starts_with("emulator-");
        let kind = if simulator { "模拟器" } else { "真机" };
        devices.push(Device {
            id: serial.to_owned(),
            label: format!("{model} · {kind} · {serial}"),
            simulator,
            booted: true,
        });
    }
    devices.sort_by_key(|d| d.simulator);
    devices
}

pub(crate) fn ios(phones: &str, simulators: &str) -> Result<Vec<Device>> {
    let mut devices = Vec::new();
    for item in serde_json::from_str::<Vec<Value>>(phones)? {
        if item["platform"] != "com.apple.platform.iphoneos"
            || item["available"] != true
            || item["simulator"] != false
            || item["ignored"] == true
        {
            continue;
        }
        let (Some(id), Some(name)) = (item["identifier"].as_str(), item["name"].as_str()) else {
            continue;
        };
        let name = name.replace(char::is_control, " ");
        let version = item["operatingSystemVersion"]
            .as_str()
            .unwrap_or_default()
            .split_whitespace()
            .next()
            .unwrap_or_default();
        let suffix = id.get(id.len().saturating_sub(6)..).unwrap_or(id);
        devices.push(Device {
            id: id.into(),
            label: format!("{name} · 真机 · iOS {version} · {suffix}"),
            simulator: false,
            booted: true,
        });
    }
    let json: Value = serde_json::from_str(simulators)?;
    if let Some(groups) = json["devices"].as_object() {
        for (runtime, entries) in groups {
            let Some(version) = runtime.strip_prefix("com.apple.CoreSimulator.SimRuntime.iOS-")
            else {
                continue;
            };
            let version = version.replace('-', ".");
            for sim in entries.as_array().into_iter().flatten() {
                if sim["isAvailable"] != true {
                    continue;
                }
                let (Some(id), Some(name)) = (sim["udid"].as_str(), sim["name"].as_str()) else {
                    continue;
                };
                let name = name.replace(char::is_control, " ");
                let booted = sim["state"] == "Booted";
                let state = if booted { " · 已启动" } else { "" };
                devices.push(Device {
                    id: id.into(),
                    label: format!(
                        "{name} · 模拟器 · iOS {version}{state} · {}",
                        id.get(..8).unwrap_or(id)
                    ),
                    simulator: true,
                    booted,
                });
            }
        }
    }
    devices.sort_by_key(|d| (d.simulator, !d.booted));
    Ok(devices)
}

// 设备列表可通过管道输入编号。只有交互终端使用按键和原地刷新。
pub(crate) fn select(list: &[Device]) -> Result<&Device> {
    use console::{Key, Term, style, truncate_str};
    use std::io::IsTerminal;
    let term = Term::buffered_stdout();
    if !std::io::stdin().is_terminal() || !crate::progress::interactive() || term.size().0 < 6 {
        return choose(
            list,
            &mut std::io::stdin().lock(),
            &mut std::io::stdout().lock(),
        );
    }
    ensure!(
        !list.is_empty(),
        "没有可用设备，请连接并授权真机或启动模拟器"
    );
    let initial = visible_count(list);
    let mut visible = initial;
    let mut cursor = 0usize;
    loop {
        let (rows, cols) = term.size();
        let width = usize::from(cols).saturating_sub(1).max(2);
        let limit = usize::from(rows).saturating_sub(4).clamp(1, 10);
        let count = visible + usize::from(initial < list.len());
        let start = (cursor.saturating_sub(limit / 2)).min(count.saturating_sub(limit));
        let end = (start + limit).min(count);
        let title = format!("?  选择设备    {} / {}", cursor + 1, count);
        term.write_line(&style(truncate_str(&title, width, "…")).bold().to_string())?;
        for i in start..end {
            let label = if i == visible {
                if visible == initial {
                    format!("展开其余 {} 台模拟器", list.len() - initial)
                } else {
                    "收起未启动的模拟器".into()
                }
            } else {
                list[i].label.clone()
            };
            let row = format!("  {} {label}", if i == cursor { "❯" } else { " " });
            let row = truncate_str(&row, width, "…");
            if i == cursor {
                term.write_line(&style(row).cyan().bold().to_string())?;
            } else {
                term.write_line(&row)?;
            }
        }
        let more = if initial < list.len() {
            "   a 展开/收起"
        } else {
            ""
        };
        let help = format!("  ↑↓ 移动   Enter 确认{more}   Esc 或 q 取消");
        term.write_line(&style(truncate_str(&help, width, "…")).dim().to_string())?;
        term.flush()?;
        let key = term.read_key_raw();
        term.clear_last_lines(end - start + 2)?;
        term.flush()?;
        match key? {
            Key::ArrowUp | Key::Char('k') => cursor = (cursor + count - 1) % count,
            Key::ArrowDown | Key::Char('j') => cursor = (cursor + 1) % count,
            Key::Home => cursor = 0,
            Key::End => cursor = count - 1,
            Key::PageUp => cursor = cursor.saturating_sub(limit),
            Key::PageDown => cursor = (cursor + limit).min(count - 1),
            Key::Enter if cursor < visible => return Ok(&list[cursor]),
            Key::Enter | Key::Char('a' | 'A') if initial < list.len() => {
                visible = if visible == initial {
                    list.len()
                } else {
                    initial
                };
                cursor = cursor.min(visible);
            }
            Key::Escape | Key::CtrlC | Key::Char('q' | 'Q' | '\x04') => bail!("已取消，未安装应用"),
            _ => {}
        }
    }
}

fn visible_count(list: &[Device]) -> usize {
    let active = list.iter().take_while(|d| d.booted).count();
    if active == 0 { list.len() } else { active }
}
