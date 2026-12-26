mod upgrade;
use crate::Platform;
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, fs, path::Path};
pub(crate) use upgrade::{command as upgrade_command, upgrade};

pub(crate) const TEMPLATE: u32 = 3;
pub(crate) const PROTOCOL: u32 = 2;
const FILES: &[(&str, &[u8])] = include!(concat!(env!("OUT_DIR"), "/templates.rs"));

#[derive(Deserialize, Debug, PartialEq, Eq)]
pub(crate) struct Config {
    pub name: String,
    pub id: String,
    pub version: String,
    pub build: u64,
}

impl Config {
    pub fn debug_id(&self) -> String {
        if self.id.ends_with(".nshdebug") {
            self.id.clone()
        } else {
            format!("{}.nshdebug", self.id)
        }
    }
}

#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Manifest {
    pub nsh_version: String,
    pub template_version: u32,
    pub native_protocol: u32,
    #[serde(default)]
    pub capabilities: Vec<String>,
}

fn capabilities(platform: Platform) -> &'static [&'static str] {
    match platform {
        Platform::Ios => &[
            "ios.linkerArgs",
            "ios.infoPlist",
            "ios.infoPlistStrings",
            "ios.entitlements",
        ],
        Platform::Android => &[
            "android.libraries",
            "android.permissions",
            "android.queries",
            "android.application",
            "android.manifestPlaceholders",
        ],
    }
}

pub(crate) fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(crate) fn read_config(root: &Path, platform: Platform) -> Result<Config> {
    let os = platform.name();
    let config: Config = serde_json::from_slice(&fs::read(root.join("nsh.json"))?)?;
    ensure!(
        !config.name.is_empty()
            && config
                .name
                .chars()
                .all(|c| c.is_alphanumeric() || c == '_' || c == '-'),
        "应用名称只支持文字、数字、下划线和短横线"
    );
    ensure!(
        config.id.contains('.')
            && config
                .id
                .split('.')
                .all(|s| s.starts_with(|c: char| c.is_ascii_alphabetic())
                    && s.bytes().all(|c| c.is_ascii_alphanumeric()
                        || (platform == Platform::Android && c == b'_')
                        || (platform == Platform::Ios && c == b'-'))),
        "无效的 {os} 应用 ID"
    );
    ensure!(
        config.version.split('.').all(|s| s.parse::<u32>().is_ok())
            && (1..=2_100_000_000).contains(&config.build),
        "版本或构建号无效"
    );
    Ok(config)
}

pub(crate) type Files = BTreeMap<String, Vec<u8>>;

pub(crate) fn render(config: &Config, platform: Platform, version: &str) -> Result<Files> {
    let os = platform.name();
    let mut files = Files::new();
    let mut managed = BTreeMap::new();
    let prefix = format!("{os}/");
    for &(file, bytes) in FILES {
        let Some(relative) = file.strip_prefix(&prefix) else {
            continue;
        };
        let rel = relative.replace("NshTemplate", &config.name);

        let data = if rel.ends_with(".jar") || rel.ends_with(".png") {
            bytes.to_vec()
        } else {
            // 用模板中的占位符切分，避免再次替换用户 ID 中恰好相同的前缀。
            std::str::from_utf8(bytes)?
                .replace("__VERSION__", &config.version)
                .replace("__BUILD__", &config.build.to_string())
                .replace("NshTemplate", &config.name)
                .split("org.nsh.template.nshdebug")
                .map(|part| part.replace("org.nsh.template", &config.id))
                .collect::<Vec<_>>()
                .join(&config.debug_id())
                .into_bytes()
        };
        if rel.starts_with("nsh/") {
            managed.insert(rel.clone(), hash(&data));
        }
        files.insert(rel, data);
    }
    ensure!(!managed.is_empty(), "缺少 {os} 模板");

    let manifest = json!({"templateVersion":TEMPLATE,"nativeProtocol":PROTOCOL,"nshVersion":version,"managedFiles":managed,"capabilities":capabilities(platform)});
    files.insert(
        "nsh/manifest.json".into(),
        serde_json::to_vec_pretty(&manifest)?,
    );
    Ok(files)
}

#[cfg(unix)]
pub(crate) fn executable(rel: &str) -> bool {
    rel.ends_with(".sh") || rel == "gradlew"
}

pub(crate) fn write_files(dir: &Path, files: &Files) -> Result<()> {
    fs::create_dir_all(dir)?;
    ensure!(
        fs::read_dir(dir)?.next().is_none(),
        "{} 非空",
        dir.display()
    );
    for (rel, data) in files {
        let path = dir.join(rel);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(&path, data)?;
        #[cfg(unix)]
        if executable(rel) {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755))?;
        }
    }
    Ok(())
}

pub(crate) fn init(root: &Path, platform: Platform, version: &str) -> Result<()> {
    let os = platform.name();
    let parent = root.join("platform");
    let dest = parent.join(os);
    ensure!(!parent.is_symlink(), "platform 不允许为符号链接");
    fs::create_dir_all(&parent)?;
    if dest.symlink_metadata().is_ok() {
        ensure!(
            !dest.is_symlink() && dest.is_dir() && fs::read_dir(&dest)?.next().is_none(),
            "{} 已存在且非空或是符号链接，已保留原工程",
            dest.display()
        );
    }
    let stage = tempfile::Builder::new()
        .prefix(".nsh-init-")
        .tempdir_in(&parent)?;
    let config = read_config(root, platform)?;
    let files = render(&config, platform, version)?;
    write_files(stage.path(), &files)?;
    // remove_dir 只接受空目录，用户在生成期间添加了文件也不会被覆盖。
    if dest.exists() {
        fs::remove_dir(&dest)?;
    }
    fs::rename(stage.path(), &dest)?;
    println!("已初始化 {}", dest.display());
    Ok(())
}

pub(crate) fn manifest(root: &Path, platform: Platform) -> Result<Manifest> {
    let dir = root.join("platform").join(platform.name());
    let data: Value = serde_json::from_slice(
        &fs::read(dir.join("nsh/manifest.json"))
            .with_context(|| format!("{} 缺少初始化记录", dir.display()))?,
    )?;
    validate(&dir, platform, &data, false)
}

fn validate(dir: &Path, platform: Platform, data: &Value, upgrading: bool) -> Result<Manifest> {
    let hook = match platform {
        Platform::Ios => "nsh/build.sh",
        Platform::Android => "nsh/mobile.gradle",
    };
    let mut manifest: Manifest = serde_json::from_value(data.clone())?;
    ensure!(
        matches!(
            (manifest.template_version, manifest.native_protocol),
            (2, 1) | (TEMPLATE, PROTOCOL)
        ) && data["managedFiles"][hook].is_string(),
        "{} 不支持该模板或 native 协议，请核对迁移说明",
        dir.display()
    );
    if upgrading {
        crate::host::no_links(dir, &dir.join(hook))?;
    }
    let source =
        fs::read_to_string(dir.join(hook)).with_context(|| dir.join(hook).display().to_string())?;
    ensure!(
        !source.contains("tools/Cargo.toml") && source.contains("--protocol"),
        "{} 仍使用旧回调",
        dir.display()
    );
    if manifest.native_protocol == 1 {
        manifest.capabilities.clear();
    } else {
        ensure!(
            source.contains("--host-root") && source.contains("--project-root"),
            "{} 未接入协议 2 的宿主参数",
            dir.display()
        );
        manifest
            .capabilities
            .retain(|name| capabilities(platform).contains(&name.as_str()));
    }
    for (rel, sum) in data["managedFiles"]
        .as_object()
        .context("缺少管理文件列表")?
    {
        ensure!(
            rel.starts_with("nsh/")
                && Path::new(rel)
                    .components()
                    .all(|c| matches!(c, std::path::Component::Normal(_))),
            "无效的管理文件路径"
        );
        let path = dir.join(rel);
        if upgrading {
            crate::host::no_links(dir, &path)?;
        }
        if hash(&fs::read(&path).with_context(|| path.display().to_string())?) != *sum {
            ensure!(
                !upgrading,
                "{} 已由用户修改，未升级。请备份改动，恢复原受管脚本后重试。迁移说明见 https://github.com/ploytoy-org/nsh-build/blob/main/docs/mobile-host-migration.md",
                path.display()
            );
            manifest.capabilities.clear();
            eprintln!("{} 已由用户修改，会保留该文件。", dir.join(rel).display());
        }
    }
    Ok(manifest)
}

pub(crate) fn check(root: &Path, platform: Platform, version: &str) -> Result<String> {
    let dir = root.join("platform").join(platform.name());
    let manifest = manifest(root, platform)?;
    let original = &manifest.nsh_version;
    if original != version {
        let command = upgrade::command(&std::env::current_dir()?, root, platform);
        eprintln!(
            "{} 工程记录的 NSH 为 {original}，当前为 {version}。运行以下命令核对接入脚本并同步版本（可追加 --dry-run 预览）\n  {command}",
            platform.name()
        );
    }
    Ok(format!(
        "{} · 协议 {} · 模板 {} · 工程记录 NSH {}",
        dir.display(),
        manifest.native_protocol,
        manifest.template_version,
        original
    ))
}
pub fn resolve_root(cwd: &Path, explicit: Option<&Path>) -> Result<std::path::PathBuf> {
    let dir = if let Some(root) = explicit {
        cwd.join(root)
    } else {
        cwd.ancestors()
            .find(|r| r.join("nsh.json").is_file())
            .context("当前目录及父目录缺少 nsh.json")?
            .to_path_buf()
    };
    ensure!(
        dir.join("nsh.json").is_file(),
        "{} 缺少 nsh.json",
        dir.display()
    );
    Ok(dir.canonicalize()?)
}
