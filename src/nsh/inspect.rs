//! 诊断复用实际 runner 和平台解析器，不启动设备或写入宿主。
use super::*;
use crate::{
    host::{HostKind, HostLayout},
    project,
};
use std::process::ExitCode;

#[derive(Args)]
pub(crate) struct Inspect {
    platform: Platform,
    /// Rust 目标，例如 aarch64-apple-ios-sim 或 aarch64-linux-android
    #[arg(long)]
    target: String,
    #[arg(long, default_value = "debug")]
    mode: Mode,
    /// 预览内嵌的 Debug 模板，不生成宿主
    #[arg(long)]
    managed: bool,
    /// 仅将版本化的诊断报告写入 stdout
    #[arg(long)]
    json: bool,
}

impl Inspect {
    fn host(&self) -> &'static str {
        if self.managed { "managed" } else { "owned" }
    }

    fn preview(&self, root: &Path) -> Result<(Value, bool)> {
        let os = self.platform;
        let valid = match os {
            Platform::Android => ["arm64-v8a", "armeabi-v7a", "x86_64"]
                .iter()
                .any(|arch| abi(arch).is_ok_and(|a| a.0 == self.target)),
            Platform::Ios => [
                ("iphoneos", "arm64"),
                ("iphonesimulator", "arm64"),
                ("iphonesimulator", "x86_64"),
            ]
            .iter()
            .any(|(sdk, arch)| ios_target(sdk, arch).is_ok_and(|t| t == self.target)),
        };
        ensure!(valid, "--target 与所选移动平台不匹配或暂不支持");
        ensure!(
            !self.managed || self.mode == Mode::Debug,
            "--managed 仅支持 Debug"
        );
        let layout = HostLayout::resolve(root, os, HostKind::from_managed(self.managed))?;
        layout.check(&crate::nsh_version()?)?;
        let manifest = layout.manifest()?;
        let config = project::read_config(root, os)?;
        let profile = self.mode.profile();
        let runner = root.join(".nsh/mobile").join(os.name()).join(profile);
        check_runner(root, &runner)?;
        fs::create_dir_all(&runner)?;
        let _lock = exclusive(&runner.join("compile.lock"))?;
        let scratch = tempfile::Builder::new()
            .prefix(".inspect-")
            .tempdir_in(&runner)?;
        let id = if self.mode == Mode::Debug {
            config.debug_id()
        } else {
            config.id
        };
        let identity = Identity {
            id,
            name: config.name,
            version: config.version,
            build: config.build,
            development: self.mode == Mode::Debug,
        };
        let _prepare = exclusive(&root.join(".nsh/mobile/prepare.lock"))?;
        prepare(
            root,
            os,
            self.mode,
            &identity,
            &runner,
            &scratch.path().join("assets/nsh"),
        )?;
        let (plan, _inputs) =
            resolve_inputs(&layout, &manifest, &runner, &self.target, &identity.id)?;
        let report = plan.report(
            profile,
            self.host(),
            manifest.template_version,
            manifest.native_protocol,
        );
        Ok((report, plan.check().is_ok()))
    }

    pub(crate) fn run(&self, root: &Path) -> Result<ExitCode> {
        let (report, ok) = match self.preview(root) {
            Ok(result) => result,
            Err(e) if self.json => {
                // 路径、配置值和外部命令错误仅在终端给出上下文。
                eprintln!("预检失败：{e}");
                (
                    json!({"schemaVersion":1,"platform":self.platform.name(),"target":self.target,"mode":self.mode.profile(),"host":self.host(),"identitySource":"preview","templateVersion":null,"nativeProtocol":null,"entries":[],"diagnostics":["无法生成依赖报告，请检查平台、宿主与描述构建"]}),
                    false,
                )
            }
            Err(e) => return Err(e),
        };
        if self.json {
            println!("{report}");
        } else {
            println!(
                "{} · {} · {} · {} · 应用配置预览，未读取 IDE 最终设置",
                self.platform.name(),
                self.target,
                self.mode.profile(),
                self.host()
            );
            if let Some(entries) = report["entries"].as_array() {
                if entries.is_empty() {
                    println!("没有额外的原生依赖声明");
                }
                for e in entries {
                    let get = |k: &str| e[k].as_str().unwrap_or("-");
                    println!(
                        "{} {} · {} · feature {} · {} · {} · {}",
                        get("package"),
                        get("version"),
                        get("sourceRef"),
                        get("feature"),
                        get("field"),
                        get("status"),
                        get("reason")
                    );
                }
            }
        }
        Ok(if ok {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        })
    }
}
