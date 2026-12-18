//! 根据 NSH 0.10 的合并规则生成 Xcode 输入，不改动 App 下的源文件。
use super::{Entry, ModulePlan, Status, label};
use anyhow::{Context, Result, ensure};
use plist::{Dictionary, Value as Property};
use serde_json::Value;
use std::{collections::BTreeMap, fs, path::Path};

mod link;
pub(crate) use link::check_runner_script;
#[cfg(test)]
mod tests;

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct AppleInputs {
    args: Vec<String>,
    info: Dictionary,
    entitlements: Dictionary,
    strings: BTreeMap<String, Dictionary>,
}

fn reserved_info(key: &str) -> bool {
    matches!(
        key,
        "CFBundleIdentifier"
            | "CFBundleName"
            | "CFBundleDisplayName"
            | "CFBundleShortVersionString"
            | "CFBundleVersion"
            | "CFBundleURLTypes"
            | "CFBundleDocumentTypes"
            | "CFBundleExecutable"
            | "CFBundlePackageType"
            | "CFBundleIcons"
            | "CFBundleIcons~ipad"
            | "CFBundleIconName"
            | "UIUserInterfaceStyle"
            | "UIStatusBarStyle"
            | "UIStatusBarHidden"
            | "CFBundleSupportedPlatforms"
            | "LSRequiresIPhoneOS"
            | "UIApplicationSceneManifest"
            | "UIApplicationSupportsMultipleScenes"
    )
}

fn language(code: &str) -> bool {
    let mut parts = code.split('-');
    let lang = parts.next().unwrap_or_default();
    let mut script = false;
    let mut region = false;
    for part in parts {
        let bytes = part.as_bytes();
        if !script
            && !region
            && bytes.len() == 4
            && bytes[0].is_ascii_uppercase()
            && bytes[1..].iter().all(u8::is_ascii_lowercase)
        {
            script = true;
        } else if !region
            && ((bytes.len() == 2 && bytes.iter().all(u8::is_ascii_uppercase))
                || (bytes.len() == 3 && bytes.iter().all(u8::is_ascii_digit)))
        {
            region = true;
        } else {
            return false;
        }
    }
    (2..=3).contains(&lang.len()) && lang.bytes().all(|c| c.is_ascii_lowercase())
}

fn locales(plan: &ModulePlan) -> Result<Vec<String>> {
    if let Some(explicit) = plan.config["locales"].as_array() {
        return Ok(explicit
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect());
    }
    // 在 prepare.lock 内只读取本次入口确实引用的文件，避免复用上次残留的翻译。
    let dir = plan.app_root.join(".nsh/rust-describe");
    let main = dir.join("rust-ios/main.rs");
    if !main.is_file() || !fs::read_to_string(main)?.contains(".translations_json(include_str!(") {
        return Ok(vec![]);
    }
    let translations: serde_json::Map<String, Value> =
        serde_json::from_slice(&fs::read(dir.join("translations.json"))?)?;
    Ok(translations.keys().cloned().collect())
}

fn conflict(entry: &mut Entry, why: impl Into<String>) {
    entry.status = Status::Conflict;
    entry.reason = why.into();
}

// 声明按应用、包、已开启 feature 的顺序输入。记录首个所有者，不能按包名判等。
#[derive(Default)]
struct Owners(BTreeMap<String, usize>);

impl Owners {
    fn merge(
        &mut self,
        entries: &mut [Entry],
        idx: usize,
        dict: &mut Dictionary,
        key: &str,
        value: Property,
    ) {
        let Some(old) = dict.get_mut(key) else {
            dict.insert(key.into(), value);
            self.0.insert(key.to_owned(), idx);
            return;
        };
        if let (Property::Array(existing), Property::Array(more)) = (&mut *old, &value) {
            for item in more {
                if !existing.contains(item) {
                    existing.push(item.clone());
                }
            }
        } else if *old == value && entries[idx].is_app {
            // 与宿主一致的显式应用声明仍然可以覆盖后续依赖。
            self.0.insert(key.to_owned(), idx);
        } else if *old != value {
            let key_label = label(key);
            if let Some(&first) = self.0.get(key) {
                if !entries[first].is_app {
                    let reason = format!(
                        "{} 与 {} 对 {key_label} 的声明冲突，请在 nsh.json 显式指定",
                        entries[first].package, entries[idx].package
                    );
                    conflict(&mut entries[first], reason.clone());
                    conflict(&mut entries[idx], reason);
                }
            } else {
                conflict(
                    &mut entries[idx],
                    format!("{key_label} 与宿主 App/Info.plist 冲突"),
                );
            }
        }
    }
}

fn version(text: &str) -> Option<[u32; 3]> {
    let mut numbers = [0; 3];
    for (i, part) in text.split('.').enumerate() {
        if !part.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        *numbers.get_mut(i)? = part.parse().ok()?;
    }
    Some(numbers)
}

fn valid_text(text: &str) -> bool {
    // 输出格式固定为 XML plist，键名和字符串都必须能被 XML 1.0 表示。
    text.chars()
        .all(|c| matches!(c, '\t' | '\n' | '\r' | ' '..='\u{fffd}' | '\u{10000}'..))
}

fn valid_value(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Array(values) => values.iter().all(valid_value),
        Value::Object(map) => map.iter().all(|(k, v)| valid_text(k) && valid_value(v)),
        Value::String(text) => valid_text(text),
        _ => true,
    }
}

pub(crate) fn resolve(plan: &mut ModulePlan, project: &Path) -> Result<AppleInputs> {
    let info = if project.exists() {
        plist::from_file(project.join("App/Info.plist")).context("无法读取宿主 App/Info.plist")?
    } else {
        plist::from_bytes(include_bytes!("../../templates/ios/App/Info.plist"))?
    };
    let mut result = AppleInputs {
        info,
        ..Default::default()
    };
    let mut info_owners = Owners::default();
    let mut ent_owners = Owners::default();
    let mut locales = locales(plan)?;
    let entries = &mut plan.entries;
    for i in 0..entries.len() {
        let entry = &mut entries[i];
        if entry.status != Status::Unsupported {
            continue;
        }
        let entitlements = match entry.field.as_str() {
            "ios.linkerArgs" => {
                link::collect(entry, &mut result.args);
                continue;
            }
            "ios.infoPlist" => false,
            "ios.entitlements" => true,
            _ => continue,
        };
        let Some(props) = entry.value.as_object().cloned() else {
            conflict(entry, "预期键值表");
            continue;
        };
        entry.status = Status::Applied;
        entry.reason = if entitlements {
            "由 Xcode 签名，需匹配开发者能力和描述文件"
        } else {
            "合并到宿主 Info.plist"
        }
        .into();
        for (key, value) in props {
            let reserved = if entitlements {
                matches!(
                    key.as_str(),
                    "application-identifier"
                        | "com.apple.application-identifier"
                        | "com.apple.developer.team-identifier"
                )
            } else {
                reserved_info(&key)
            };
            if reserved {
                conflict(&mut entries[i], format!("{key} 是 NSH 或签名系统的保留键"));
                continue;
            }
            if !valid_text(&key)
                || !valid_value(&value)
                || (matches!(
                    (entitlements, key.as_str()),
                    (true, "keychain-access-groups") | (false, "CFBundleLocalizations")
                ) && !value
                    .as_array()
                    .is_some_and(|v| v.iter().all(Value::is_string)))
            {
                conflict(
                    &mut entries[i],
                    format!("{} 不是有效的属性列表值", label(&key)),
                );
                continue;
            }
            if !entitlements && key == "MinimumOSVersion" {
                let deployment =
                    std::env::var("IPHONEOS_DEPLOYMENT_TARGET").unwrap_or_else(|_| "15.0".into());
                if !value
                    .as_str()
                    .and_then(version)
                    .is_some_and(|v| v >= [15, 0, 0] && Some(v) == version(&deployment))
                {
                    conflict(
                        &mut entries[i],
                        "MinimumOSVersion 与宿主 IPHONEOS_DEPLOYMENT_TARGET 不一致",
                    );
                }
                continue;
            }
            let (owners, target) = if entitlements {
                (&mut ent_owners, &mut result.entitlements)
            } else {
                (&mut info_owners, &mut result.info)
            };
            owners.merge(entries, i, target, &key, plist::to_value(&value)?);
        }
    }
    let mut strings_owners = BTreeMap::<String, Owners>::new();
    for i in 0..entries.len() {
        let entry = &mut entries[i];
        if entry.status != Status::Unsupported || entry.field != "ios.infoPlistStrings" {
            continue;
        }
        let Some(languages) = entry.value.as_object().cloned() else {
            conflict(entry, "预期语言键值表");
            continue;
        };
        let app = entry.is_app;
        entry.status = Status::Applied;
        entry.reason = "只打包应用声明语言的有效翻译".into();
        for (lang, texts) in languages {
            let Some(texts) = texts.as_object().filter(|_| language(&lang)) else {
                conflict(&mut entries[i], "需要有效的语言代码和翻译表，如 zh-Hans");
                continue;
            };
            if app {
                result.strings.entry(lang.clone()).or_default();
            }
            for (key, text) in texts {
                let name = matches!(key.as_str(), "CFBundleName" | "CFBundleDisplayName");
                if !valid_text(key)
                    || !text.is_string()
                    || !valid_value(text)
                    || (!name && reserved_info(key))
                {
                    conflict(
                        &mut entries[i],
                        format!("{lang}.{} 为保留键或译文非字符串", label(key)),
                    );
                    continue;
                }
                if !app
                    && ((!locales.contains(&lang) && !result.strings.contains_key(&lang))
                        || !info_owners
                            .0
                            .get(key)
                            .is_some_and(|&id| !entries[id].is_app))
                {
                    continue;
                }
                if !name
                    && !result
                        .info
                        .get(key)
                        .is_some_and(|p| p.as_string().is_some())
                {
                    conflict(
                        &mut entries[i],
                        format!("{lang}.{} 缺少有效的原文", label(key)),
                    );
                    continue;
                }
                let relative = format!("{lang}.lproj/InfoPlist.strings");
                let app = project.join("App");
                if [app.as_path(), project].iter().any(|base| {
                    let file = base.join(&relative);
                    file.is_symlink() || file.exists()
                }) {
                    conflict(
                        &mut entries[i],
                        format!("宿主已提供 {relative}，请合并 ios.infoPlistStrings"),
                    );
                    continue;
                }
                let dict = result.strings.entry(lang.clone()).or_default();
                strings_owners.entry(lang.clone()).or_default().merge(
                    entries,
                    i,
                    dict,
                    key,
                    plist::to_value(text)?,
                );
            }
        }
    }
    result.strings.retain(|_, v| !v.is_empty());
    locales.extend(result.strings.keys().cloned());
    if !locales.is_empty() {
        let mut names = vec![Property::String("en".into())];
        for name in locales {
            let name = Property::String(name);
            if !names.contains(&name) {
                names.push(name);
            }
        }
        if let Some(value) = result.info.get_mut("CFBundleLocalizations") {
            let list = value
                .as_array_mut()
                .context("宿主 App/Info.plist 的 CFBundleLocalizations 必须为语言数组")?;
            ensure!(
                list.iter().all(|v| v.as_string().is_some()),
                "宿主 App/Info.plist 的 CFBundleLocalizations 必须为语言数组"
            );
            for name in names {
                if !list.contains(&name) {
                    list.push(name);
                }
            }
        } else {
            result
                .info
                .insert("CFBundleLocalizations".into(), Property::Array(names));
        }
    }
    Ok(result)
}

// Xcode 在目标脚本之前读取签名输入。Scheme 预处理与编译回调分别计算并比对，
// 避免在构建进行中改动了权限或误用上次构建的签名输入。
pub(crate) fn prepare(ios: &AppleInputs, output: &Path) -> Result<()> {
    fs::create_dir_all(output)?;
    let file = output.join("App.entitlements");
    ensure!(!file.is_symlink(), "拒绝替换符号链接 App.entitlements");
    let tmp = tempfile::NamedTempFile::new_in(output)?;
    plist::to_writer_xml(tmp.as_file(), &ios.entitlements)?;
    tmp.persist(file)?;
    Ok(())
}

pub(crate) fn write_inputs(ios: &AppleInputs, output: &Path, stage: &Path) -> Result<()> {
    let file = output.join("App.entitlements");
    let mut xml = Vec::new();
    plist::to_writer_xml(&mut xml, &ios.entitlements)?;
    ensure!(
        !file.is_symlink() && fs::read(file).is_ok_and(|f| f == xml),
        "iOS 签名输入缺失或已变更，请通过带有 --prepare-only 预处理的共享 Scheme 重新构建"
    );
    fs::write(stage.join("App.entitlements"), xml)?;
    fs::write(stage.join("link.rsp"), link::response(&ios.args))?;
    plist::to_file_xml(stage.join("Info.plist"), &ios.info)?;
    let localized = stage.join("localized");
    fs::create_dir_all(&localized)?;
    for (lang, texts) in &ios.strings {
        let path = localized.join(format!("{lang}.lproj"));
        fs::create_dir_all(&path)?;
        plist::to_file_xml(path.join("InfoPlist.strings"), texts)?;
    }
    Ok(())
}
