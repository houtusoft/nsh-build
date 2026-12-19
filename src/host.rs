//! 宿主路径由真实应用根和模式确定，不能从回调传入的路径推断写入权限。
use crate::{Platform, project};
use anyhow::{Context, Result, ensure};
use serde_json::json;
use std::collections::BTreeMap;
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HostKind {
    Owned,
    Managed,
}

impl HostKind {
    pub fn from_managed(managed: bool) -> Self {
        if managed { Self::Managed } else { Self::Owned }
    }
}

#[derive(Debug)]
pub(crate) struct HostLayout {
    pub app_root: PathBuf,
    pub host_root: PathBuf,
    pub platform: Platform,
    pub kind: HostKind,
    managed: Option<Managed>,
}

fn exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

#[derive(Debug)]
struct Managed {
    config: project::Config,
    files: project::Files,
    owner: Vec<u8>,
}

// 从已规范化的根逐级检查。不存在的末级目录允许由本次构建创建。
pub(crate) fn no_links(root: &Path, path: &Path) -> Result<()> {
    let mut current = root.to_path_buf();
    for component in path.strip_prefix(root)?.components() {
        ensure!(
            matches!(component, std::path::Component::Normal(_)),
            "无效路径 {}",
            path.display()
        );
        current.push(component);
        if !exists(&current)? {
            break;
        }
        ensure!(!current.is_symlink(), "拒绝符号链接 {}", current.display());
    }
    Ok(())
}

fn check_conflict(root: &Path, platform: Platform) -> Result<()> {
    let parent = root.join("platform");
    let path = parent.join(platform.name());
    ensure!(
        !exists(&parent)? || (!parent.is_symlink() && parent.is_dir()),
        "托管模式与异常的 {} 冲突",
        parent.display()
    );
    ensure!(
        !exists(&path)?,
        "托管模式与 {} 冲突，请保留原工程并省略 --managed",
        path.display()
    );
    Ok(())
}

impl HostLayout {
    pub fn resolve(app_root: &Path, platform: Platform, kind: HostKind) -> Result<Self> {
        let version = if kind == HostKind::Managed {
            crate::nsh_build_id()?
        } else {
            String::new()
        };
        Self::resolve_with_version(app_root, platform, kind, &version)
    }

    pub fn resolve_with_version(
        app_root: &Path,
        platform: Platform,
        kind: HostKind,
        version: &str,
    ) -> Result<Self> {
        let app_root = app_root.canonicalize()?;
        let mut layout = Self {
            host_root: app_root.clone(),
            app_root,
            platform,
            kind,
            managed: None,
        };
        if kind == HostKind::Managed {
            let root = &layout.app_root;
            let os = platform.name();
            check_conflict(root, platform)?;
            let config = project::read_config(root, platform)?;
            let version_name = version
                .split_whitespace()
                .nth(1)
                .context("无法识别 NSH 版本")?;
            let files = project::render(&config, platform, version_name)?;
            let hashes = files
                .iter()
                .map(|(k, v)| (k, project::hash(v)))
                .collect::<BTreeMap<_, _>>();
            let input = json!({"schema":1,"kind":"managed","platform":os,"root":project::hash(root.as_os_str().as_encoded_bytes()),
            "nsh":project::hash(version.as_bytes()),"tool":env!("CARGO_PKG_VERSION"),"templateVersion":project::TEMPLATE,"nativeProtocol":project::PROTOCOL,"files":hashes});
            let key = project::hash(&serde_json::to_vec(&input)?);
            let owner = serde_json::to_vec_pretty(&json!({"key":key,"input":input}))?;
            layout.host_root = root.join(".nsh/mobile/hosts").join(os).join(key);
            no_links(root, &layout.host_root)?;
            no_links(root, &root.join(".nsh/mobile").join(os).join("cli.lock"))?;
            no_links(root, &root.join("target"))?;
            layout.managed = Some(Managed {
                config,
                files,
                owner,
            });
        }
        Ok(layout)
    }

    fn validate_at(&self, root: &Path, managed: &Managed) -> Result<()> {
        let dir = root.join("platform").join(self.platform.name());
        let marker = root.join("owner.json");
        no_links(&self.app_root, &marker)?;
        ensure!(
            fs::read(&marker)? == managed.owner,
            "{} 与本次输入不符",
            marker.display()
        );
        for (rel, data) in &managed.files {
            let path = dir.join(rel);
            no_links(&self.app_root, &path)?;
            ensure!(
                fs::read(&path).with_context(|| path.display().to_string())? == *data,
                "缓存文件已更改 {}",
                path.display()
            );
            #[cfg(unix)]
            if project::executable(rel) {
                use std::os::unix::fs::PermissionsExt;
                ensure!(
                    path.metadata()?.permissions().mode() & 0o111 != 0,
                    "缺少执行权限 {}",
                    path.display()
                );
            }
        }
        Ok(())
    }

    pub fn validate(&self) -> Result<()> {
        if let Some(managed) = &self.managed {
            check_conflict(&self.app_root, self.platform)?;
            ensure!(
                project::read_config(&self.app_root, self.platform)? == managed.config,
                "应用配置已更改，请重新执行"
            );
            let outputs = match self.platform {
                Platform::Ios => self.derived_data(),
                Platform::Android => self.android_outputs(),
            };
            no_links(&self.app_root, &outputs)?;
            self.validate_at(&self.host_root, managed)
                .with_context(|| {
                    format!(
                        "无法验证托管缓存 {}，请核对并移走该目录后重试",
                        self.host_root.display()
                    )
                })?;
        }
        Ok(())
    }

    // 调用者持 cli.lock。阶段目录与最终目录同卷，发布前先核对每份模板文件。
    pub fn materialize(&self) -> Result<()> {
        let Some(managed) = &self.managed else {
            return Ok(());
        };
        check_conflict(&self.app_root, self.platform)?;
        no_links(&self.app_root, &self.host_root)?;
        if !exists(&self.host_root)? {
            let parent = self.host_root.parent().unwrap();
            fs::create_dir_all(parent)?;
            let stage = tempfile::Builder::new()
                .prefix(".nsh-host-")
                .tempdir_in(parent)?;
            project::write_files(
                &stage.path().join("platform").join(self.platform.name()),
                &managed.files,
            )?;
            fs::write(stage.path().join("owner.json"), &managed.owner)?;
            self.validate_at(stage.path(), managed)?;
            ensure!(
                !exists(&self.host_root)?,
                "缓存目录已出现，拒绝覆盖 {}",
                self.host_root.display()
            );
            fs::rename(stage.path(), &self.host_root)?;
        }
        self.validate()
    }
    pub fn manifest(&self) -> Result<project::Manifest> {
        if let Some(managed) = &self.managed {
            Ok(serde_json::from_slice(&managed.files["nsh/manifest.json"])?)
        } else {
            Ok(project::manifest(&self.app_root, self.platform)?.0)
        }
    }

    pub fn config(&self) -> Option<&project::Config> {
        self.managed.as_ref().map(|m| &m.config)
    }

    pub fn derived_data(&self) -> PathBuf {
        if self.kind == HostKind::Managed {
            self.app_root
                .join("target/mobile/managed/ios")
                .join(self.host_root.file_name().unwrap())
        } else {
            self.app_root.join("target/mobile/ios")
        }
    }

    pub fn android_outputs(&self) -> PathBuf {
        self.project_dir().join("app/build/outputs")
    }

    pub fn verify_identity(
        &self,
        id: &str,
        version: &str,
        build: &str,
        assets: &serde_json::Value,
    ) -> Result<()> {
        self.validate()?;
        if let Some(config) = self.config() {
            ensure!(
                id == config.debug_id() && assets["id"] == id,
                "安装包或资源身份与当前托管配置不一致"
            );
            ensure!(
                version == config.version && build == config.build.to_string(),
                "安装包身份与当前托管配置不一致，期望版本 {} ({})，实际版本 {version} ({build})",
                config.version,
                config.build
            );
            let runner = self
                .app_root
                .join(".nsh/mobile")
                .join(self.platform.name())
                .join("debug/identity.json");
            no_links(&self.app_root, &runner)?;
            let identity: serde_json::Value = serde_json::from_slice(&fs::read(runner)?)?;
            ensure!(
                identity["id"] == id
                    && identity["name"] == config.name
                    && identity["version"] == config.version
                    && identity["build"] == config.build
                    && identity["development"] == true,
                "安装包与 Rust 入口身份不一致"
            );
        }
        Ok(())
    }

    pub fn project_dir(&self) -> PathBuf {
        self.host_root.join("platform").join(self.platform.name())
    }

    pub fn check(&self, version: &str) -> Result<String> {
        match self.kind {
            HostKind::Owned => {
                let os = self.platform.name();
                ensure!(
                    exists(&self.project_dir())?,
                    "缺少 {}，请执行 nsh-build init {os} 或使用 nsh-build dev {os} --managed",
                    self.project_dir().display()
                );
                Ok(format!(
                    "自有 · {}",
                    project::check(&self.app_root, self.platform, version)?
                ))
            }
            HostKind::Managed => {
                if exists(&self.host_root)? {
                    self.validate()?
                }
                Ok(format!(
                    "托管 Debug · {} · 协议 {} · 模板 {}",
                    self.host_root.display(),
                    project::PROTOCOL,
                    project::TEMPLATE
                ))
            }
        }
    }
}
