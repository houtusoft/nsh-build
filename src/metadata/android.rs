//! Android 只向同一变体的 Gradle 回调交付内部输入。可公开的报告仅记录字段处理结果。
use super::{Entry, ModulePlan, Status};
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Cursor, Read},
    path::PathBuf,
};
use zip::ZipArchive;

mod dex;
mod manifest;
#[cfg(test)]
mod tests;

#[derive(Debug, Default, PartialEq, Eq, serde::Serialize)]
pub(crate) struct AndroidInputs {
    libraries: Vec<PathBuf>,
    dex: Vec<PathBuf>,
    manifest: String,
    placeholders: BTreeMap<String, String>,
    #[serde(skip)]
    hashes: Vec<[u8; 32]>,
}

impl AndroidInputs {
    pub fn fingerprint(&self, identity: &str) -> Result<String> {
        let bytes = serde_json::to_vec(&(identity, self, &self.hashes))?;
        Ok(format!("{:x}", Sha256::digest(bytes)))
    }

    pub fn gradle(&self, fingerprint: &str) -> Result<String> {
        let mut json = serde_json::to_value(self)?;
        json["fingerprint"] = fingerprint.into();
        Ok(serde_json::to_string(&json)?)
    }
}

fn strings(entry: &Entry) -> Result<Vec<&str>> {
    entry
        .value
        .as_array()
        .and_then(|a| a.iter().map(|s| s.as_str()).collect())
        .context("必须为字符串数组")
}

pub(crate) fn resolve(plan: &mut ModulePlan, application_id: &str) -> Result<AndroidInputs> {
    let mut inputs = AndroidInputs::default();
    let mut index = Libraries::default();
    let abi = match plan.target.as_str() {
        "aarch64-linux-android" => "arm64-v8a",
        "armv7-linux-androideabi" => "armeabi-v7a",
        "x86_64-linux-android" => "x86_64",
        _ => bail!("无法识别 Android 目标"),
    };
    let mut manifest = manifest::Manifest::default();
    let mut placeholders = BTreeMap::new();
    for entry in &mut plan.entries {
        if entry.status != Status::Unsupported || entry.field != "android.manifestPlaceholders" {
            continue;
        }
        let result = (|| {
            ensure!(entry.is_app, "仅应用的 nsh.json 可设置清单占位符");
            let map: BTreeMap<String, String> = serde_json::from_value(entry.value.clone())
                .context("清单占位符必须是字符串映射")?;
            ensure!(
                !map.contains_key("applicationId"),
                "applicationId 由当前变体提供"
            );
            ensure!(
                map.keys()
                    .all(|k| !k.is_empty() && !k.contains(['{', '}', '$'])),
                "无效的清单占位符名称"
            );
            placeholders = map;
            Ok(())
        })();
        report(entry, result);
    }
    let values = manifest::Values {
        id: application_id,
        placeholders: &placeholders,
    };
    for entry in &mut plan.entries {
        if entry.status != Status::Unsupported {
            continue;
        }
        let result = match entry.field.as_str() {
            "android.libraries" => strings(entry).and_then(|list| {
                for name in list {
                    index.add(&mut inputs, entry, name, abi, &values)?;
                }
                Ok(())
            }),
            "android.permissions" | "android.application" | "android.queries" => {
                manifest.add(entry, &values)
            }
            _ => continue,
        };
        report(entry, result);
    }
    inputs.placeholders = placeholders;
    inputs.manifest = manifest.render();
    Ok(inputs)
}

fn report(entry: &mut Entry, result: Result<()>) {
    if let Err(error) = result {
        entry.status = Status::Conflict;
        entry.reason = format!("{error}");
    } else {
        entry.status = Status::Applied;
        entry.reason = "由 Gradle 变体合并".into();
    }
}

#[derive(Default)]
struct Libraries {
    seen: BTreeSet<[u8; 32]>,
    packages: BTreeMap<String, (String, bool)>,
    classes: BTreeMap<String, String>,
    native: BTreeMap<String, String>,
}

impl Libraries {
    fn add(
        &mut self,
        inputs: &mut AndroidInputs,
        entry: &Entry,
        name: &str,
        abi: &str,
        values: &manifest::Values,
    ) -> Result<()> {
        let path = entry.dir.join(name);
        let basename = super::label(path.file_name().and_then(|s| s.to_str()).unwrap_or(""));
        let from = format!(
            "{} {} ({}) {basename}",
            entry.package, entry.version, entry.source_ref
        );
        let bytes = fs::read(&path)
            .map_err(|_| anyhow::anyhow!("无法读取 {basename}，请检查声明相对路径"))?;
        let hash = Sha256::digest(&bytes).into();
        if !self.seen.insert(hash) {
            return Ok(());
        }
        let extension = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        match extension.as_str() {
            "jar" => self.jar(&bytes, &from)?,
            "aar" => {
                if !self.aar(&bytes, &from, entry.is_app, abi, values)? {
                    return Ok(());
                }
            }
            "dex" => {
                for class in
                    dex::classes(&bytes).context("无效的 DEX 文件，请检查格式、校验和及类索引")?
                {
                    self.class(class, &from)?;
                }
            }
            _ => bail!("仅支持本地 JAR、AAR 或 DEX 文件"),
        }
        inputs.hashes.push(hash);
        if extension == "dex" {
            inputs.dex.push(path)
        } else {
            inputs.libraries.push(path)
        }
        Ok(())
    }

    fn jar(&mut self, bytes: &[u8], from: &str) -> Result<()> {
        let archive = ZipArchive::new(Cursor::new(bytes)).context("无效的 JAR 文件")?;
        for i in 0..archive.len() {
            let file = archive.by_index_data(i)?;
            let name = file.name()?;
            ensure!(file.enclosed_name().is_some(), "JAR 文件内有不安全的路径");
            if let Some(class) = name.strip_suffix(".class")
                && class != "module-info"
                && !class.starts_with("META-INF/")
            {
                self.class(class, from)?;
            }
        }
        Ok(())
    }

    fn class(&mut self, name: &str, from: &str) -> Result<()> {
        if let Some(first) = self.classes.insert(name.into(), from.into()) {
            let class = name
                .split('/')
                .map(super::label)
                .collect::<Vec<_>>()
                .join("/");
            bail!("{first} 和 {from} 存在重复类 {class}")
        }
        Ok(())
    }

    // 同一 AndroidManifest.xml package 的 AAR 只选一个版本。应用声明在前。
    fn aar(
        &mut self,
        bytes: &[u8],
        from: &str,
        app: bool,
        abi: &str,
        values: &manifest::Values,
    ) -> Result<bool> {
        let mut archive = ZipArchive::new(Cursor::new(bytes)).context("无效的 AAR 文件")?;
        let mut manifest = String::new();
        archive
            .by_name("AndroidManifest.xml")
            .context("AAR 缺少 AndroidManifest.xml")?
            .read_to_string(&mut manifest)?;
        let doc = roxmltree::Document::parse(&manifest).context("AAR 清单 XML 无效")?;
        let root = doc.root_element();
        let package = root
            .attribute("package")
            .filter(|s| !s.is_empty() && root.has_tag_name("manifest"))
            .context("AAR 清单缺少 package")?;
        if let Some((first, app_selected)) = self.packages.get(package) {
            if *app_selected && !app {
                return Ok(false);
            }
            bail!(
                "{first} 和 {from} 声明了不同版本的 {}，请在 nsh.json 中指定唯一版本",
                super::label(package)
            )
        }
        values.check_aar(root)?;
        self.packages.insert(package.into(), (from.into(), app));
        let mut native = false;
        let mut supported = false;
        for i in 0..archive.len() {
            let mut file = archive.by_index(i)?;
            ensure!(file.enclosed_name().is_some(), "AAR 文件内有不安全的路径");
            if file.is_dir() {
                continue;
            }
            let name = file.name()?.into_owned();
            ensure!(
                !name.starts_with("assets/nsh/"),
                "AAR 覆盖了 NSH 保留资源目录"
            );
            if name == "classes.jar" || name.starts_with("libs/") && name.ends_with(".jar") {
                let mut jar = Vec::new();
                file.read_to_end(&mut jar)?;
                self.jar(&jar, from)?;
            }
            if let Some((arch, library)) = name.strip_prefix("jni/").and_then(|s| s.split_once('/'))
                && library.ends_with(".so")
            {
                native = true;
                if arch == abi {
                    supported = true;
                    ensure!(library != "libnsh.so", "AAR 覆盖了 NSH 的 libnsh.so");
                    if let Some(first) = self.native.insert(library.into(), from.into()) {
                        bail!(
                            "{first} 和 {from} 有重复的 JNI 库 {}",
                            super::label(library)
                        )
                    }
                }
            }
        }
        ensure!(!native || supported, "{from} 缺少 {abi} 的 JNI 库");
        Ok(true)
    }
}
