//! 仅生成附加清单。由 AGP 将其与主清单、用户变体和 AAR 合并。
use super::{Entry, strings};
use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeMap;

const ANDROID: &str = "http://schemas.android.com/apk/res/android";

#[derive(Default)]
pub(super) struct Manifest {
    permissions: Vec<String>,
    queries: Vec<Element>,
    application: Vec<Element>,
}

struct Element {
    tag: String,
    attributes: BTreeMap<String, String>,
    children: Vec<Element>,
    source: String,
}

pub(super) struct Values<'a> {
    pub id: &'a str,
    pub placeholders: &'a BTreeMap<String, String>,
}

impl Values<'_> {
    fn attribute(&self, name: &str, mut text: &str) -> Result<String> {
        let mut out = String::new();
        let mut resolved = String::new();
        while let Some((prefix, rest)) = text.split_once("${") {
            let (key, suffix) = rest.split_once('}').context("清单占位符未闭合")?;
            ensure!(!key.is_empty(), "清单占位符不能为空");
            out.push_str(prefix);
            resolved.push_str(prefix);
            if key == "applicationId" {
                out.push_str(self.id);
                resolved.push_str(self.id);
            } else {
                let value = self
                    .placeholders
                    .get(key)
                    .context("请在 nsh.json 的 android.manifestPlaceholders 设置缺少的占位符")?;
                resolved.push_str(value);
                // 保留占位符，AGP 对附加清单和 AAR 采用同一份值。
                out.push_str(&format!("${{{key}}}"));
            }
            text = suffix;
        }
        out.push_str(text);
        resolved.push_str(text);
        if name == "name" {
            ensure!(
                !resolved.starts_with("com.longbridge.nsh."),
                "不能覆盖 NSH 保留名称"
            )
        }
        if name == "authorities" {
            let reserved = format!("{}.files", self.id);
            ensure!(
                !resolved.split(';').any(|s| s.trim() == reserved),
                "不能覆盖 NSH 文件提供者"
            )
        }
        Ok(out)
    }

    pub fn check_aar(&self, root: roxmltree::Node<'_, '_>) -> Result<()> {
        for node in root.descendants().filter(|n| n.is_element()) {
            for attr in node.attributes() {
                self.attribute(attr.name(), attr.value())?;
            }
        }
        Ok(())
    }
}

impl Manifest {
    pub fn add(&mut self, entry: &Entry, values: &Values) -> Result<()> {
        for value in strings(entry)? {
            if entry.field == "android.permissions" {
                let name = permission(value)?;
                if !self.permissions.contains(&name) {
                    self.permissions.push(name)
                }
                continue;
            }
            let (parent, list) = if entry.field == "android.queries" {
                ("queries", &mut self.queries)
            } else {
                ("application", &mut self.application)
            };
            let xml = format!(r#"<root xmlns:android="{ANDROID}">{value}</root>"#);
            let doc = roxmltree::Document::parse(&xml)
                .context("清单 XML 格式错误，请检查标签、属性和命名空间")?;
            let mut children = elements(doc.root_element())?;
            ensure!(children.len() == 1, "每项必须为一个完整的清单元素");
            let source = format!("{} {} ({})", entry.package, entry.version, entry.source_ref);
            let element = Element::parse(children.remove(0), parent, values, &source)?;
            merge(list, element)?;
        }
        Ok(())
    }

    pub fn render(self) -> String {
        let mut xml = format!(r#"<manifest xmlns:android="{ANDROID}">"#);
        for permission in self.permissions {
            xml.push_str(&format!(
                r#"<uses-permission android:name="{permission}"/>"#
            ));
        }
        for (tag, children) in [("queries", self.queries), ("application", self.application)] {
            if children.is_empty() {
                continue;
            }
            xml.push_str(&format!("<{tag}>"));
            for child in children {
                child.write(&mut xml)
            }
            xml.push_str(&format!("</{tag}>"));
        }
        xml.push_str("</manifest>");
        xml
    }
}

fn permission(value: &str) -> Result<String> {
    ensure!(
        value.split('.').all(|part| {
            let mut chars = part.chars();
            chars
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        }),
        "Android 权限名无效"
    );
    Ok(if value.contains('.') {
        value.to_owned()
    } else {
        format!("android.permission.{value}")
    })
}

fn elements<'a, 'b>(node: roxmltree::Node<'a, 'b>) -> Result<Vec<roxmltree::Node<'a, 'b>>> {
    let mut children = Vec::new();
    for child in node.children() {
        if child.is_element() {
            children.push(child)
        } else {
            ensure!(
                child.is_comment()
                    || child.is_text() && child.text().unwrap_or_default().trim().is_empty(),
                "清单元素不能包含文本或处理指令"
            )
        }
    }
    Ok(children)
}

impl Element {
    fn parse(
        node: roxmltree::Node<'_, '_>,
        parent: &str,
        values: &Values,
        source: &str,
    ) -> Result<Self> {
        let tag = node.tag_name().name();
        let allowed = match parent {
            "queries" => matches!(tag, "intent" | "package" | "provider"),
            "application" => matches!(
                tag,
                "service" | "receiver" | "provider" | "activity" | "meta-data"
            ),
            "intent" | "intent-filter" => matches!(tag, "action" | "category" | "data"),
            "provider" => matches!(
                tag,
                "grant-uri-permission"
                    | "path-permission"
                    | "meta-data"
                    | "intent-filter"
                    | "property"
            ),
            "activity" | "service" | "receiver" => {
                matches!(tag, "intent-filter" | "meta-data" | "property")
                    || (parent == "activity" && tag == "layout")
            }
            _ => false,
        };
        ensure!(
            allowed && node.tag_name().namespace().is_none(),
            "清单元素标签或嵌套不符合 Android 约定"
        );
        let mut attributes = BTreeMap::new();
        for attr in node.attributes() {
            ensure!(
                attr.namespace() == Some(ANDROID),
                "清单属性必须使用 Android 命名空间"
            );
            let name = attr.name();
            let value = values.attribute(name, attr.value())?;
            attributes.insert(name.to_owned(), value);
        }
        if parent == "queries" && tag == "provider" {
            ensure!(
                attributes.contains_key("authorities") && !node.children().any(|n| n.is_element()),
                "查询 provider 需要 authorities 且不能有子节点"
            );
        } else if matches!(
            tag,
            "provider"
                | "activity"
                | "service"
                | "receiver"
                | "meta-data"
                | "action"
                | "category"
                | "package"
                | "property"
        ) {
            ensure!(
                attributes.get("name").is_some_and(|v| !v.trim().is_empty()),
                "清单元素缺少 android:name"
            );
        }
        let mut children = Vec::new();
        for child in elements(node)? {
            merge(&mut children, Self::parse(child, tag, values, source)?)?;
        }
        Ok(Self {
            tag: tag.to_owned(),
            attributes,
            children,
            source: source.to_owned(),
        })
    }

    fn key(&self) -> Option<&String> {
        self.attributes
            .get("name")
            .or_else(|| self.attributes.get("authorities"))
    }

    fn same(&self, other: &Self) -> bool {
        self.tag == other.tag
            && self.attributes == other.attributes
            && self.children.len() == other.children.len()
            && self
                .children
                .iter()
                .zip(&other.children)
                .all(|(a, b)| a.same(b))
    }

    fn write(&self, xml: &mut String) {
        xml.push_str(&format!("<{}", self.tag));
        for (name, value) in &self.attributes {
            let escaped = value
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('"', "&quot;")
                .replace('>', "&gt;");
            xml.push_str(&format!(r#" android:{name}="{escaped}""#));
        }
        if self.children.is_empty() {
            xml.push_str("/>");
            return;
        }
        xml.push('>');
        for child in &self.children {
            child.write(xml)
        }
        xml.push_str(&format!("</{}>", self.tag));
    }
}

fn merge(list: &mut Vec<Element>, new: Element) -> Result<()> {
    let Some(old) = list.iter_mut().find(|old| {
        old.tag == new.tag
            && if new.key().is_some() {
                old.key() == new.key()
            } else {
                old.same(&new)
            }
    }) else {
        list.push(new);
        return Ok(());
    };
    for (name, value) in new.attributes {
        if let Some(previous) = old.attributes.get(&name)
            && previous != &value
        {
            bail!(
                "{} 和 {} 的 {} 属性 android:{} 冲突",
                old.source,
                new.source,
                new.tag,
                super::super::label(&name)
            )
        }
        old.attributes.insert(name, value);
    }
    for child in new.children {
        merge(&mut old.children, child)?
    }
    Ok(())
}
