//! 同一变体的所有架构必须消费相同原生输入，检查通过后才能启动目标编译。
use super::*;
use crate::{
    metadata::{self, ModulePlan, Status, android, apple},
    project::Manifest,
};

#[derive(PartialEq)]
pub(super) enum Inputs {
    Legacy,
    Apple(apple::AppleInputs),
    Android(android::AndroidInputs),
}

pub(super) fn resolve_inputs(
    layout: &HostLayout,
    manifest: &Manifest,
    runner: &Path,
    triple: &str,
    id: &str,
) -> Result<(ModulePlan, Inputs)> {
    let graph = metadata::resolve_graph(runner, triple)?;
    let mut plan = metadata::collect(&graph, layout.platform)?;
    let inputs = if manifest.native_protocol == 1 {
        Inputs::Legacy
    } else {
        match layout.platform {
            Platform::Ios => Inputs::Apple(apple::resolve(&mut plan, &layout.project_dir())?),
            Platform::Android => Inputs::Android(android::resolve(&mut plan, id)?),
        }
    };
    plan.check_host(layout.kind == HostKind::Managed);
    for entry in &mut plan.entries {
        if entry.status == Status::Applied && !manifest.capabilities.contains(&entry.field) {
            entry.status = Status::Unsupported;
            entry.reason = "当前工程缺少所需模板能力，请检查受管脚本并按迁移说明升级".into();
        }
    }
    if layout.platform == Platform::Ios {
        let script =
            fs::read_to_string(layout.app_root.join(".nsh/rust-describe/rust-ios/build.rs"))?;
        if bin_args(&script) && plan.check().is_ok() {
            let Inputs::Apple(ios) = &inputs else {
                bail!("iOS 最终链接需要升级到协议 2")
            };
            apple::check_runner_script(&script, ios, triple != "aarch64-apple-ios")?;
        }
    }
    Ok((plan, inputs))
}

pub(super) fn bin_args(script: &str) -> bool {
    script
        .lines()
        .any(|line| !line.trim_start().starts_with("//") && line.contains("rustc-link-arg-bin"))
}

impl Native {
    pub(super) fn inputs(&self, layout: &HostLayout, runner: &Path) -> Result<Inputs> {
        let manifest = layout.manifest()?;
        let mut previous = None;
        let mut plans = Vec::new();
        for arch in &self.arch {
            let triple = match self.platform {
                Platform::Ios => ios_target(self.sdk.as_deref().context("缺少 Xcode SDK")?, arch)?,
                Platform::Android => abi(arch)?.0,
            };
            let (plan, inputs) = resolve_inputs(layout, &manifest, runner, triple, &self.id)?;
            plan.check()?;
            for e in plan.entries.iter().filter(|e| e.status == Status::Unknown) {
                eprintln!(
                    "警告：{} {} · {} · {}",
                    e.package, e.version, e.field, e.reason
                );
            }
            plans.push(plan);
            if previous.as_ref().is_some_and(|p| p != &inputs) {
                metadata::check_targets(&plans)?;
                bail!("{} 和 {triple} 所需原生输入不同，不能合并", plans[0].target);
            }
            previous = Some(inputs);
        }
        previous.context("缺少目标架构")
    }
}

impl Inputs {
    pub(super) fn stage(&self, options: &Native, stage: &Path) -> Result<()> {
        match self {
            Self::Legacy => ensure!(
                !options.prepare_only && options.fingerprint.is_none(),
                "协议 1 不支持预构建参数"
            ),
            Self::Apple(input) => {
                ensure!(options.fingerprint.is_none(), "iOS 不接受 Gradle 指纹");
                if options.prepare_only {
                    apple::prepare(input, &options.output_dir)?;
                } else {
                    apple::write_inputs(input, &options.output_dir, stage)?;
                }
            }
            Self::Android(input) => {
                let identity = serde_json::to_string(&(
                    &options.id,
                    &options.version_name,
                    options.build_number,
                    options.mode.profile(),
                    &options.arch,
                    options.min_sdk,
                ))?;
                let fingerprint = input.fingerprint(&identity)?;
                if options.prepare_only {
                    println!("{}", input.gradle(&fingerprint)?);
                } else {
                    ensure!(
                        options.fingerprint.as_deref() == Some(fingerprint.as_str()),
                        "Gradle 预构建输入已变化，请重新同步并构建"
                    );
                }
            }
        }
        Ok(())
    }
}
