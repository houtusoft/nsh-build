//! 更新接入脚本、版本记录及 Android 返回配置。跨协议迁移还需要核对 IDE 工程。
use super::{TEMPLATE, hash, read_config, render, validate};
use crate::{Platform, host::no_links, platform_lock};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

pub(crate) fn command(cwd: &Path, root: &Path, platform: Platform) -> String {
    let relative = root.strip_prefix(cwd).unwrap_or(root);
    let os = platform.name();
    if relative.as_os_str().is_empty() {
        return format!("nsh-build upgrade {os}");
    }
    let path = relative.to_string_lossy();
    let prefix = if path.starts_with('-') { "./" } else { "" };
    let arg = if path
        .chars()
        .all(|c| c.is_alphanumeric() || "/._-".contains(c))
    {
        path.into_owned()
    } else {
        // Unix shell 与 PowerShell 的单引号转义方式不同。
        let quote = if cfg!(windows) { "''" } else { "'\\''" };
        format!("'{}'", path.replace('\'', quote))
    };
    format!("nsh-build --project-root {prefix}{arg} upgrade {os}")
}

struct Change {
    path: PathBuf,
    before: Vec<u8>,
    after: Vec<u8>,
}

impl Change {
    fn replace(&self, root: &Path, rollback: bool) -> Result<()> {
        let (expected, next) = if rollback {
            (&self.after, &self.before)
        } else {
            (&self.before, &self.after)
        };
        no_links(root, &self.path)?;
        let mut file = tempfile::NamedTempFile::new_in(self.path.parent().unwrap())?;
        file.write_all(next)?;
        file.as_file()
            .set_permissions(self.path.metadata()?.permissions())?;
        ensure!(
            fs::read(&self.path)? == *expected,
            "{} 在升级期间发生变化，已保留",
            self.path.display()
        );
        file.persist(&self.path)?;
        Ok(())
    }
}

// 源清单由用户维护。只在 NSH 标准宿主中补缺省值，按 XML 节点位置插入，保留其余字节。
fn plan_android_back(root: &Path, dir: &Path, changes: &mut Vec<Change>) -> Result<()> {
    const ANDROID: &str = "http://schemas.android.com/apk/res/android";
    const BACK: &str = "enableOnBackInvokedCallback";
    let path = dir.join("app/src/main/AndroidManifest.xml");
    no_links(root, &path)?;
    if !path.try_exists()? {
        println!("android · 未找到 {}，跳过返回配置", path.display());
        return Ok(());
    }
    let before = fs::read_to_string(&path).with_context(|| path.display().to_string())?;
    let xml = roxmltree::Document::parse(&before)
        .with_context(|| format!("无法解析 {}", path.display()))?;
    let Some(app) = xml
        .root_element()
        .children()
        .find(|n| n.has_tag_name("application") && n.tag_name().namespace().is_none())
    else {
        println!("android · 清单缺少 application，跳过返回配置");
        return Ok(());
    };
    if app.has_attribute((ANDROID, BACK)) {
        return Ok(());
    }
    let standard_host = app.children().any(|node| {
        node.has_tag_name("activity")
            && node.tag_name().namespace().is_none()
            && node.attribute((ANDROID, "name")) == Some("com.longbridge.nsh.AppActivity")
    });
    let Some(prefix) = app.lookup_prefix(ANDROID).filter(|_| standard_host) else {
        println!("android · 自定义宿主或命名空间，请手动核对 android:{BACK}");
        return Ok(());
    };
    let offset = app.range().start + "<application".len();
    let mut after = before.clone();
    after.insert_str(offset, &format!(r#" {prefix}:{BACK}="true""#));
    println!("android · AndroidManifest.xml 补充 {prefix}:{BACK}=\"true\"");
    changes.push(Change {
        path,
        before: before.into_bytes(),
        after: after.into_bytes(),
    });
    Ok(())
}

fn plan(root: &Path, platform: Platform, version: &str, changes: &mut Vec<Change>) -> Result<()> {
    let os = platform.name();
    let dir = root.join("platform").join(os);
    let path = dir.join("nsh/manifest.json");
    no_links(root, &path)?;
    let before = fs::read(&path).with_context(|| format!("{} 缺少初始化记录", dir.display()))?;
    let mut data: Value = serde_json::from_slice(&before)?;
    let manifest = validate(&dir, platform, &data, true)?;
    let old = manifest.nsh_version;
    let start = changes.len();
    if manifest.template_version == TEMPLATE {
        let files = render(&read_config(root, platform)?, platform, version)?;
        for (rel, sum) in data["managedFiles"]
            .as_object_mut()
            .context("缺少管理文件列表")?
        {
            let after = files
                .get(rel)
                .filter(|_| rel != "nsh/manifest.json")
                .with_context(|| format!("模板未管理 {rel}，请手动核对工程"))?;
            let path = dir.join(rel);
            let before = fs::read(&path)?;
            ensure!(
                hash(&before) == *sum,
                "{} 已变化，请重新检查",
                path.display()
            );
            if before != *after {
                println!("{os} · 更新接入脚本 {rel}");
                *sum = Value::String(hash(after));
                changes.push(Change {
                    path,
                    before,
                    after: after.clone(),
                });
            }
        }
    } else {
        println!("{os} · 保留模板 2 和协议 1，迁移步骤见 docs/mobile-host-migration.md");
    }
    let scripts_changed = changes.len() != start;
    if platform == Platform::Android {
        plan_android_back(root, &dir, changes)?;
    }
    if !scripts_changed && old == version {
        if changes.len() == start {
            println!("{os} · NSH {version}，无需更新");
        }
        return Ok(());
    }
    if changes.len() == start {
        println!("{os} · 接入脚本不变，仅同步 NSH 版本 {old} → {version}");
    } else if old != version {
        println!("{os} · 同步 NSH 版本 {old} → {version}");
    }
    data["nshVersion"] = Value::String(version.into());
    changes.push(Change {
        path,
        before,
        after: serde_json::to_vec_pretty(&data)?,
    });
    Ok(())
}

pub(crate) fn upgrade(
    root: &Path,
    selected: Option<Platform>,
    version: &str,
    dry_run: bool,
) -> Result<()> {
    let mut locks = Vec::new();
    let mut changes = Vec::new();
    let mut found = false;
    if dry_run {
        println!("预览升级，不写入文件");
    }
    for platform in [Platform::Ios, Platform::Android] {
        if selected.is_some() && selected != Some(platform) {
            continue;
        }
        let dir = root.join("platform").join(platform.name());
        no_links(root, &dir)?;
        if selected.is_none() && !dir.try_exists()? {
            continue;
        }
        found = true;
        if !dry_run {
            locks.push(platform_lock(root, platform)?);
        }
        plan(root, platform, version, &mut changes)?;
    }
    ensure!(found, "没有可升级的自有工程，托管工程无需升级");
    if dry_run || changes.is_empty() {
        return Ok(());
    }
    // 全部平台预检通过后再写入，后续文件失败时恢复本次已替换的文件。
    for (index, change) in changes.iter().enumerate() {
        if let Err(err) = change.replace(root, false) {
            for previous in changes[..index].iter().rev() {
                if let Err(rollback) = previous.replace(root, true) {
                    eprintln!(
                        "无法恢复 {}，请手动检查：{rollback}",
                        previous.path.display()
                    );
                }
            }
            return Err(err).with_context(|| format!("无法更新 {}", change.path.display()));
        }
    }
    println!("已更新 {} 个文件", changes.len());
    Ok(())
}
