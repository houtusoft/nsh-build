use crate::Platform;
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(crate) mod android;
pub(crate) mod apple;
mod graph;
#[cfg(test)]
mod tests;
pub(crate) use graph::resolve_graph;

#[derive(Debug, Clone, Copy, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Status {
    Applied,
    Inactive,
    OtherPlatform,
    Unknown,
    Unsupported,
    Conflict,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Entry {
    pub package: String,
    pub version: String,
    pub source_ref: String,
    pub feature: Option<String>,
    pub field: String,
    pub status: Status,
    pub reason: String,
    pub recovered: bool,
    #[serde(skip)]
    pub dir: PathBuf,
    #[serde(skip)]
    pub value: Value,
    #[serde(skip)]
    pub is_app: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct ModulePlan {
    pub target: String,
    pub platform: Platform,
    pub entries: Vec<Entry>,
    pub config: Value,
    pub app_root: PathBuf,
}

pub(crate) fn collect(graph: &graph::ResolvedGraph, platform: Platform) -> Result<ModulePlan> {
    let config: Value = serde_json::from_slice(&fs::read(graph.root.join("nsh.json"))?)?;
    let mut entries = Vec::new();
    let app = graph::Source {
        name: "nsh.json".into(),
        version: config["version"].as_str().unwrap_or_default().into(),
        reference: "app".into(),
        dir: graph.root.clone(),
        features: Vec::new(),
        recovered: false,
        nsh: Value::Null,
    };
    entries.extend(section(&app, platform, &config, None, true, true)?);
    for source in &graph.sources {
        entries.extend(section(source, platform, &source.nsh, None, true, false)?);
        if let Some(features) = source.nsh.get("features") {
            let features = features
                .as_object()
                .with_context(|| format!("{} 的 metadata.nsh.features 必须是表", source.name))?;
            // 与官方保持一致，采用 Cargo node.features 的顺序，最后仅为报告收集未开启的分支。
            for name in &source.features {
                if let Some(data) = features.get(name) {
                    entries.extend(section(source, platform, data, Some(name), true, false)?);
                }
            }
            for (name, data) in features {
                if !source.features.contains(name) {
                    entries.extend(section(source, platform, data, Some(name), false, false)?);
                }
            }
        }
    }
    Ok(ModulePlan {
        target: graph.target.clone(),
        platform,
        entries,
        config,
        app_root: graph.root.clone(),
    })
}

fn section(
    source: &graph::Source,
    platform: Platform,
    data: &Value,
    feature: Option<&str>,
    enabled: bool,
    is_app: bool,
) -> Result<Vec<Entry>> {
    let mut entries = Vec::new();
    let mut push = |os: &str, key: Option<&str>, value: &Value| {
        let field = match key {
            Some(k) => format!("{}.{}", label(os), label(k)),
            None => label(os),
        };
        let (status, reason) = if !enabled {
            (Status::Inactive, "未开启此 feature")
        } else if matches!(os, "ios" | "android" | "macos") && os != platform.name() {
            (Status::OtherPlatform, "仅用于其他平台")
        } else if matches!(os, "ios" | "android") && key.is_none() {
            (Status::Conflict, "平台声明必须是表")
        } else if key.is_none()
            || !matches!(
                field.as_str(),
                "ios.infoPlist"
                    | "ios.infoPlistStrings"
                    | "ios.entitlements"
                    | "ios.linkerArgs"
                    | "android.permissions"
                    | "android.queries"
                    | "android.application"
                    | "android.libraries"
                    | "android.manifestPlaceholders"
            )
        {
            (Status::Unknown, "不识别此字段，已忽略")
        } else if !is_app && field == "android.manifestPlaceholders" {
            (Status::Conflict, "占位符只允许在应用的 nsh.json 中声明")
        } else if is_empty(&field, value) {
            (Status::Inactive, "声明为空")
        } else {
            (
                Status::Unsupported,
                "当前宿主缺少该能力，请按 README.md 迁移说明核对模板和原生协议 2",
            )
        };
        entries.push(Entry {
            package: label(&source.name),
            version: label(&source.version),
            source_ref: source.reference.clone(),
            feature: feature.map(label),
            field,
            status,
            reason: reason.into(),
            recovered: source.recovered,
            dir: source.dir.clone(),
            value: value.clone(),
            is_app,
        });
    };
    let Some(table) = data.as_object() else {
        if !enabled {
            push("features", None, data);
            return Ok(entries);
        }
        bail!("{} 的 metadata.nsh 声明必须是表", source.name);
    };
    for (os, table) in table {
        if matches!(os.as_str(), "ios" | "android" | "macos") {
            if let Some(fields) = table.as_object() {
                for (key, value) in fields {
                    push(os, Some(key), value);
                }
            } else {
                push(os, None, table);
            }
        } else if !is_app && (os != "features" || feature.is_some()) {
            push(os, None, table);
        }
    }
    Ok(entries)
}

fn is_empty(field: &str, value: &Value) -> bool {
    match field {
        "ios.infoPlist"
        | "ios.infoPlistStrings"
        | "ios.entitlements"
        | "android.manifestPlaceholders" => value.as_object().is_some_and(|m| m.is_empty()),
        _ => value.as_array().is_some_and(|a| a.is_empty()),
    }
}

// 未知字段、禁用的 feature 名均可来自任意 TOML 键，不回显路径、URL 或控制字符。
fn label(value: &str) -> String {
    if value
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '+'))
    {
        value.to_owned()
    } else {
        "[已隐藏]".into()
    }
}

impl Entry {
    fn diagnostic(&self) -> String {
        let branch = self
            .feature
            .as_deref()
            .map(|f| format!(" · feature {f}"))
            .unwrap_or_default();
        format!(
            "{} {} ({}){branch} · {} · {}",
            self.package, self.version, self.source_ref, self.field, self.reason
        )
    }

    fn blocking(&self) -> bool {
        matches!(self.status, Status::Unsupported | Status::Conflict)
    }
}

// 仅由宿主工程决定的应用配置。doctor 和实际构建共用字段范围和空值规则。
fn host_setting(field: &str, value: &Value, managed: bool) -> Option<(Status, &'static str)> {
    if !matches!(
        field,
        "ios.launchScreen"
            | "ios.extensions"
            | "ios.privacyManifest"
            | "android.targetSdk"
            | "android.usesCleartextTraffic"
            | "android.allowBackup"
            | "android.launchScreen"
    ) {
        return None;
    }
    Some(
        if value.is_null()
            || value.as_array().is_some_and(Vec::is_empty)
            || value.as_object().is_some_and(|v| v.is_empty())
        {
            (Status::Inactive, "未设置宿主配置")
        } else if managed {
            (
                Status::Unsupported,
                "托管模板尚不支持此配置，请在自有宿主中设置",
            )
        } else {
            (Status::Unknown, "由自有宿主负责，请核对工程配置")
        },
    )
}

// doctor 仅读取当前平台的应用配置，不触发 NSH 描述构建或 Cargo 依赖解析。
pub(crate) fn check_managed_config(root: &Path, platform: Platform) -> Result<()> {
    let config: Value = serde_json::from_slice(&fs::read(root.join("nsh.json"))?)?;
    let os = platform.name();
    let mut errors = Vec::new();
    if let Some(fields) = config[os].as_object() {
        for (key, value) in fields {
            let field = format!("{os}.{key}");
            if let Some((Status::Unsupported, reason)) = host_setting(&field, value, true) {
                errors.push(format!("nsh.json · {field} · {reason}"));
            }
        }
    }
    ensure!(errors.is_empty(), "{}", errors.join("\n"));
    Ok(())
}

impl ModulePlan {
    pub fn check_host(&mut self, managed: bool) {
        for entry in &mut self.entries {
            if entry.is_app
                && entry.status == Status::Unknown
                && let Some((status, reason)) = host_setting(&entry.field, &entry.value, managed)
            {
                entry.status = status;
                entry.reason = reason.into();
            }
        }
    }

    pub fn report(
        &self,
        mode: &str,
        host: &str,
        template_version: u32,
        native_protocol: u32,
    ) -> Value {
        let diagnostics: Vec<_> = self
            .entries
            .iter()
            .filter(|e| e.blocking() || e.status == Status::Unknown)
            .map(Entry::diagnostic)
            .collect();
        json!({
            "schemaVersion":1,"platform":self.platform.name(),"target":self.target,"mode":mode,"host":host,
            "templateVersion":template_version,"nativeProtocol":native_protocol,
            "identitySource":"preview","entries":self.entries,"diagnostics":diagnostics
        })
    }

    pub fn check(&self) -> Result<()> {
        let errors: Vec<_> = self
            .entries
            .iter()
            .filter(|e| e.blocking())
            .map(Entry::diagnostic)
            .collect();
        ensure!(
            errors.is_empty(),
            "{} 原生依赖检查失败\n{}",
            self.target,
            errors.join("\n")
        );
        Ok(())
    }
}

// 同一变体只能消费一套原生输入，不能把各自的链接列表拼起来。
// 库路径以声明目录为基准，同一相对路径在两个包中可能指向不同文件。
pub(crate) fn check_targets(plans: &[ModulePlan]) -> Result<()> {
    let Some(first) = plans.first() else {
        bail!("缺少原生构建目标")
    };
    let active = |entry: &&Entry| {
        matches!(
            entry.status,
            Status::Applied | Status::Unsupported | Status::Conflict
        )
    };
    let inputs: Vec<_> = first.entries.iter().filter(active).collect();
    for plan in &plans[1..] {
        let other: Vec<_> = plan.entries.iter().filter(active).collect();
        for i in 0..inputs.len().max(other.len()) {
            let (a, b) = (inputs.get(i), other.get(i));
            let equivalent = a.zip(b).is_some_and(|(a, b)| {
                a.field == b.field
                    && a.value == b.value
                    && (a.field != "android.libraries" || a.dir == b.dir)
            });
            if !equivalent {
                let describe = |entry: Option<&&Entry>| {
                    entry.map_or_else(|| "无声明".to_owned(), |e| e.diagnostic())
                };
                bail!(
                    "多架构原生输入不一致，{}（{}）与 {}（{}）不能合并",
                    first.target,
                    describe(a),
                    plan.target,
                    describe(b)
                );
            }
        }
    }
    Ok(())
}
