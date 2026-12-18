use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Debug)]
pub(crate) struct ResolvedGraph {
    pub(super) target: String,
    pub(super) root: PathBuf,
    pub(super) sources: Vec<Source>,
}

#[derive(Debug)]
pub(super) struct Source {
    pub name: String,
    pub version: String,
    pub reference: String,
    pub dir: PathBuf,
    pub features: Vec<String>,
    pub recovered: bool,
    pub nsh: Value,
}

#[derive(Deserialize)]
struct Package {
    id: String,
    name: String,
    version: String,
    manifest_path: PathBuf,
    metadata: Value,
    #[serde(default)]
    targets: Vec<Target>,
}

#[derive(Deserialize)]
struct Target {
    src_path: PathBuf,
    kind: Vec<String>,
}

impl Package {
    fn library(&self) -> Result<PathBuf> {
        self.targets
            .iter()
            .find(|t| {
                t.kind.iter().any(|k| {
                    matches!(
                        k.as_str(),
                        "lib" | "rlib" | "dylib" | "cdylib" | "staticlib" | "proc-macro"
                    )
                })
            })
            .context("重定向包缺少库入口")?
            .src_path
            .canonicalize()
            .context("无法验证重定向包库入口")
    }
}

#[derive(Deserialize)]
pub(super) struct Metadata {
    packages: Vec<Package>,
    resolve: Option<Resolve>,
}

#[derive(Deserialize)]
struct Resolve {
    nodes: Vec<Node>,
}

#[derive(Deserialize)]
struct Node {
    id: String,
    features: Vec<String>,
}

// runner 从描述工程复制来的锁文件可能需要 Cargo 先裁剪。首次解析后，编译阶段使用 --locked。
fn metadata(dir: &Path, target: Option<&str>) -> Result<Metadata> {
    let mut cargo = Command::new("cargo");
    cargo
        .current_dir(dir)
        .env("RUSTUP_TOOLCHAIN", "nightly")
        .args(["metadata", "--format-version", "1", "--manifest-path"])
        .arg(dir.join("Cargo.toml"));
    if let Some(triple) = target {
        cargo.args(["--filter-platform", triple]);
    } else {
        cargo.arg("--no-deps");
    }
    let output = cargo.output().context("无法运行 cargo metadata")?;
    // Cargo 的 stderr 可能回显私有依赖地址、环境变量与原始清单内容。
    ensure!(
        output.status.success(),
        "cargo metadata 失败（{}），请检查 runner 和依赖配置",
        output.status
    );
    serde_json::from_slice(&output.stdout).context("无法解析 cargo metadata 结果")
}

pub(crate) fn resolve_graph(runner: &Path, triple: &str) -> Result<ResolvedGraph> {
    let runner = runner.canonicalize().context("找不到 Cargo runner")?;
    parse(&runner, triple, metadata(&runner, Some(triple))?)
}

pub(super) fn parse(runner: &Path, triple: &str, data: Metadata) -> Result<ResolvedGraph> {
    // 仅信任当前应用的官方描述目录。不能根据依赖中的同名文件推断来源。
    let mobile = runner
        .ancestors()
        .nth(2)
        .context("找不到移动端 runner 所在目录")?;
    let root = mobile
        .ancestors()
        .nth(2)
        .context("找不到移动端 runner 的应用根")?;
    ensure!(
        mobile == root.join(".nsh/mobile"),
        "runner 必须位于应用的 .nsh/mobile 下"
    );
    let packages = data.packages;
    let count = packages.len();
    let mut packages: BTreeMap<_, _> = packages.into_iter().map(|p| (p.id.clone(), p)).collect();
    ensure!(
        packages.len() == count,
        "Cargo 包 ID 重复，无法确认声明来源"
    );
    let mut nodes = data.resolve.context("Cargo 目标依赖图无效")?.nodes;
    nodes.sort_by(|a, b| a.id.cmp(&b.id));
    let mut sources = Vec::new();
    for node in nodes {
        let mut package = packages
            .remove(&node.id)
            .context("Cargo 目标依赖缺失或重复")?;
        let mut dir = package
            .manifest_path
            .parent()
            .context("Cargo 包目录无效")?
            .to_owned();
        let mut recovered = false;
        if dir.parent() == Some(root.join(".nsh/rust-describe/app-crates").as_path()) {
            let original = original_package(root, &package, &dir)?;
            if package.metadata.get("nsh").is_some() {
                ensure!(
                    package.metadata["nsh"] == original.metadata["nsh"],
                    "重定向包 {} 的 metadata 与原包矛盾",
                    package.name
                );
            } else {
                recovered = true;
            }
            dir = original
                .manifest_path
                .parent()
                .context("原包目录无效")?
                .to_owned();
            package.metadata = original.metadata;
        }
        let Some(nsh) = package.metadata.get_mut("nsh") else {
            continue;
        };
        let hash = format!("{:x}", Sha256::digest(node.id.as_bytes()));
        sources.push(Source {
            name: package.name,
            version: package.version,
            reference: format!("cargo:{}", &hash[..16]),
            dir,
            features: node.features,
            recovered,
            nsh: nsh.take(),
        });
    }
    Ok(ResolvedGraph {
        target: triple.to_owned(),
        root: root.to_owned(),
        sources,
    })
}

// 对照 NSH 0.10 的 write_retargeted，同时验证生成目录、来源注释、标记和实际编译入口。
// 通过 Cargo 读取原清单以支持 workspace 继承，绝不使用它推测已启用的 feature。
fn original_package(root: &Path, package: &Package, dir: &Path) -> Result<Package> {
    let name = &package.name;
    let marker = dir.join("nsh-source-dir");
    ensure!(
        dir.file_name() == Some(name.as_ref())
            && dir.canonicalize()? == dir
            && !package.manifest_path.is_symlink()
            && !marker.is_symlink(),
        "重定向包 {name} 的生成目录或标记无效"
    );
    let original = PathBuf::from(
        fs::read_to_string(marker).with_context(|| format!("重定向包 {name} 缺少来源标记"))?,
    );
    let manifest = original.join("Cargo.toml");
    let expected = format!(
        "# Generated by nsh from {}: do not edit.",
        manifest.display()
    );
    ensure!(
        original.is_absolute()
            && fs::read_to_string(&package.manifest_path)?.lines().next()
                == Some(expected.as_str()),
        "重定向包 {name} 的来源标记与生成清单不一致"
    );
    let manifest = manifest
        .canonicalize()
        .with_context(|| format!("找不到重定向包 {name} 的原清单"))?;
    ensure!(
        !manifest.starts_with(root.join(".nsh/rust-describe")),
        "重定向包 {name} 的来源形成循环"
    );
    let packages = metadata(&original, None)?.packages;
    let source = packages
        .into_iter()
        .find(|p| {
            p.manifest_path
                .canonicalize()
                .is_ok_and(|path| path == manifest)
        })
        .with_context(|| format!("无法确认重定向包 {name} 的原清单"))?;
    ensure!(
        source.name == *name && source.version == package.version,
        "重定向包 {name} 的包名或版本与原包不一致"
    );
    ensure!(
        source.library()? == package.library()?,
        "重定向包 {name} 的库入口与原包不一致"
    );
    Ok(source)
}
