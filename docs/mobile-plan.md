# nsh_build 双宿主与原生依赖实现计划

2026-12-17 · 基线为模板 2、协议 1。当前实现使用模板 3、协议 2。参见[使用说明](../README.md)、[预检与字段](native-inputs.md)和[验收记录](mobile-acceptance.md)。勾选表示对应实现及主要回归已交付，未覆盖的环境和验证项以验收记录为准。

**目标**　让无 platform 的 Rust 应用也能选择 iPhone 和 Android 调试，保留自有工程，逐步支持官方原生依赖声明。

**架构**　先分离应用根和宿主根，用同一套渲染与运行逻辑交付托管 Debug。再从真实目标 runner 得到声明和构建输入，分别交给 Xcode 和 Gradle。跨阶段共用测试工程和旧协议回归。

**技术栈**　Rust nightly、clap、serde、toml、tempfile、NSH 0.9.0、Xcode、JDK 17、AGP 8.12.0、SDK 36、NDK 27.0.12077973。

## 交接与全局约束

首轮建议只派发任务 1–3。验收双宿主后再派发任务 4–5。任务 6、7 依赖任务 5，任务 8、9 分别依赖对应平台的 P1。任务 10 汇总。若由同一 agent 连续实施，仍应逐项验收。共享模板、协议和入口文件由同一执行者协调，避免并行覆盖。

> 可直接交给首轮子 agent 的任务
>
> 在 nsh_build 当前工作区按 docs/mobile-plan.md 任务 1–3 实现 P0-H。先读需求和设计，保留用户改动。用真实应用根定位 nsh.json、生成入口和 Cargo 输出，使用显式 --managed 切换缓存宿主。验证旧版模板、无 platform 的两端 Debug、取消选择和失败路径。只修改 nsh_build。兄弟仓库的两套示例仅作为可选验收输入，不能改动其源码或运行 init。报告实际命令、结果、兼容性和未验证项。默认只读 Git，不提交、切换分支或推送。未经用户明确要求不向其设备安装应用，不发布或更改签名。

- 基线 18fea10。检查项目指引和工作区现状。运行 `cargo +nightly test --locked`，基线为 17 个单元测试、15 个路由测试。新增用例每轮先确认失败原因，实施后重跑，再执行全量检查。
- 实测使用本次编译的二进制。先执行 `cargo +nightly build --locked`，从仓库根设置 `BUILD="$PWD/target/debug/nsh_build"`。IDE 验收显式指定 NSH_BUILD_BIN。不要误用已安装的旧版本。
- 不修改官方 .nsh/rust-describe 或用户自有工程来规避失败。测试通过临时目录和伪命令记录调用，不读私人签名文件。签名、真实安装与商店导出分开记录。
- 每项交付附改动文件、失败与通过的测试、产物检查、跳过原因及下游接口。切换任务前同步帮助和文档，避免把尚未完成的部分列为可用。

## 审查重点

1. 已存在的目标平台目录即使为空或损坏也不得被托管模式覆盖，见任务 1、2。
2. 宿主路径与应用根含中文、空格或符号链接时，不得改写其他工程和非生成目录，见任务 2、3。
3. 复用缓存时切 ABI、切 feature、迁移目录或关掉依赖不能残留旧产物，见任务 2、4、7。
4. 模板 2 回调、IDE 冷启动与 CLI 的结果应一致。不能把新模板要求强加给无新声明的存量应用，见任务 3、5、10。
5. 诊断或签名失败时不能安装旧包，JSON 和普通日志不能含私有配置，见任务 3、5、8、9。

## 文件分工

- [src/cli.rs](../src/cli.rs)、[src/lib.rs](../src/lib.rs)、[src/doctor.rs](../src/doctor.rs) 负责命令分派、锁、设备和诊断。新建 `src/host.rs` 放模式、路径与缓存规则。
- [src/project.rs](../src/project.rs)、[build.rs](../build.rs)、[templates](../templates) 负责配置校验、模板渲染、协议与能力检查。只在新增内嵌文件需要时改 build.rs。
- [src/nsh.rs](../src/nsh.rs) 负责官方入口转换、目标编译和安全输出。新增 `src/metadata/mod.rs`、`apple.rs`、`android.rs` 分别负责解析、平台合并与构建输入。
- [src/ios.rs](../src/ios.rs)、[src/android.rs](../src/android.rs) 消费实际宿主路径，保持安装、日志和归档行为。[src/tests.rs](../src/tests.rs) 和 [tests/routing.rs](../tests/routing.rs) 提供已有回归，新增场景可拆至 `tests/managed.rs`、`tests/metadata.rs` 和 `tests/fixtures/`。

## 第一批 · 托管 Debug

### 任务 1　显式路由和只读检查

- [x] 在 tests/routing.rs 增加 managed_route_matrix，表驱动覆盖 dev/run、doctor、--project-root、--help、--no-logs、--verbose、错误的 build/package 参数以及桌面 -- 透传。增加 managed_conflict_preserves_source，覆盖现有、空、损坏、断链目录与另一平台已接入。先运行 `cargo +nightly test --test routing managed_`。
- [x] 在 cli、lib、doctor 和 host 定义 `HostKind::{Owned, Managed}` 与 `HostLayout::resolve(app_root: &Path, platform: Platform, kind: HostKind) -> Result<HostLayout>`。只读解析，不在此处选择设备或生成缓存。原有公开 dev/build 函数保持默认行为。
- [x] 重跑新用例和整个 routing。确认 doctor 不生成 platform、.nsh 或 target，缺少工程提示两种路线，取消不触发原生命令。记录帮助输出。

### 任务 2　渲染与缓存隔离

- [x] 在 src/tests.rs 编写 managed_render_roundtrip、managed_corrupt_marker、managed_parallel_creation。使用临时 workspace 和相同 ID 的两个应用，验证多次生成、模板摘要变化、配置变化、移动目录、未知文件和伪造标记。运行 `cargo +nightly test --lib managed_` 确认缺口。
- [x] 提取 project 的 Config 校验和空目录渲染。实现 `HostLayout::materialize(&self) -> Result<()>`，在平台锁内调用。按设计第 2 节处理真实根、缓存键、临时发布、旧键和受管文件摘要。自有 init 继续拒绝覆盖。
- [x] 重跑 managed_ 和 `cargo +nightly test --lib init_`。比较两次有效缓存命中时模板内容和修改时间，检查异常中断后旧文件、Gradle Wrapper 和执行位。

### 任务 3　新协议与双端 Debug

- [x] 修改模板前保留最小模板 2 回调测试夹具。编写 managed_callbacks_use_app_root、managed_output_stays_in_host、managed_cancel_and_build_failure。伪 Xcode/Gradle 记录工作目录与参数，伪设备记录安装。旧回调、未知协议、跨应用路径、错误产物及签名失败分别断言。先运行 `cargo +nightly test managed_`。
- [x] 按设计第 3 节接入模板 3 和协议 2。改 templates/ios/nsh/build.sh、templates/android/nsh/mobile.gradle、project、nsh、ios、android。显式传 app_root 和 host_root，检查协议、身份和输出归属。设备选定后才生成缓存。保留旧工程的 --protocol 1。
- [x] 运行完整测试和下方双宿主验收。无签名模拟器、Android 单 ABI 至少各生成一份真实 Debug 产物，验证 Xcode 和 Gradle 回调。真实 iPhone 只检查选择与取消，除非另获安装授权。记录两端产物路径和无 platform 断言。新增模板迁移说明。

## 第二批 · 依赖解析与诊断

### 任务 4　目标图和声明来源

- [x] 在 metadata 模块增加 graph_ 测试。构造不同版本同名包、间接依赖、关闭的 feature、条件依赖、仅单 ABI 生效、重定向丢失声明和原身份不匹配。对照官方 module_meta.rs 顺序断言。先跑 `cargo +nightly test graph_`。
- [x] 定义 `resolve_graph(runner: &Path, triple: &str) -> Result<ResolvedGraph>` 和 `collect(graph: &ResolvedGraph, platform: Platform) -> Result<ModulePlan>`。使用实际 runner 及有效 feature。隔离 NSH 0.9.0 的来源恢复，保留路径上下文和冲突来源。
- [x] 重跑 graph_ 和真实最小 Cargo workspace 测试，比较不同 triple、feature 开关、含空格路径和冷缓存首次解析。多目标应用级差异必须诊断。

### 任务 5　inspect 与旧协议兼容

- [x] 在 tests/metadata.rs 增加 inspect_json、inspect_unknown_field、inspect_old_template、inspect_no_secret。断言 stdout 可解析、失败退出码、字段来源、已禁用分支、其他平台和日志脱敏。先跑 `cargo +nightly test --test metadata inspect_`。
- [x] 在 cli、nsh、project 串起设计第 4 节的 inspect 及实际构建预检。`--target` 必填且与平台匹配，`--mode` 默认为 debug。托管仅允许 debug。将 inspect 的配置预览与真实变体身份分开。旧协议无新增需求继续工作，有需求但缺能力时在安装前失败。
- [x] 重跑 inspect_ 及完整回归。比较 CLI、IDE 回调和两个示例的报告，检查设备命令调用次数为零。写入报告版本、字段状态表与不兼容迁移示例。

## 第三批 · 最终链接与平台声明

### 任务 6　iOS 链接参数

- [x] 新建含可调用符号的本地静态库测试包，验证两组 -force_load、-ObjC、带空格路径、重复项、空字符串与换行。先跑 `cargo +nightly test ios_link_`，再观察缺少链接输入的冷构建失败。
- [x] 在 metadata/apple、nsh、iOS 模板和脚本实现有序参数输出和最终链接消费。按设计第 5 节保留自有设置、声明文件依赖并为无参数清空旧值。新增能力标识和迁移步骤。
- [x] 重跑 ios_link_，核查 Xcode 最终链接命令、符号和运行时调用。覆盖模拟器、iphoneos、Debug、Release、IDE 冷构建及移除依赖，未实际验证项单列。

### 任务 7　Android JAR 和 AAR

- [x] 最小测试包包含 JAR 类、AAR 类与资源、清单和 JNI 输入。测试相同路径去重、应用指定版本、缺文件、重复类、未支持的独立 DEX。先跑 `cargo +nightly test android_library_`。
- [x] 在 metadata/android、nsh、Gradle 脚本和 app/build.gradle.kts 实现按 variant 的准备回调和依赖输入，触发时点早于依赖解析。禁止把完整编译放入 IDE 同步或依赖解析。输入变化时停止并重新准备。
- [x] 重跑 android_library_，检查 APK、AAB 的类、资源和 ABI。验证 Android Studio 首次同步、CLI 断网增量、移除库、切换 feature 和 Release 多 ABI。

### 任务 8　iOS 应用声明

- [x] 编写 ios_config_ 测试，覆盖保留键、数组合并、应用覆盖、翻译过滤、标量冲突、缺失签名能力和旧工程。先跑 `cargo +nightly test ios_config_`。
- [x] 在 metadata/apple、ios 和模板实现配置合并、翻译资源及签名输入。先用冷构建证明输入时序，无法保证的字段继续明确报告 unsupported。
- [x] 重跑 ios_config_，用 plutil 检查最终 Info.plist 和语言资源。有可用授权的签名环境时核对有效 entitlements，未签名产物不能作为签名验证结果。

### 任务 9　Android 应用声明与独立 DEX

- [x] 编写 android_config_ 和 android_dex_ 测试，覆盖权限短名、XML 标签及嵌套限制、错误占位符、应用 ID 后缀、重复类和无效 DEX。先分别运行对应测试过滤器。
- [x] 在 metadata/android 和 Gradle 模板接入清单与占位符，再单独实现 DEX 输入和类加载验证。无法证明支持时维持字段级报错并登记未完成项。
- [x] 核查合并清单及 APK/AAB 实物，保留 launcher、NSH provider 和用户声明。对照官方同版本结果，运行示例加载测试类。

### 任务 10　回归与交付

- [x] 跑完整检查，按下面的矩阵核查两种宿主和官方 CLI。保留旧模板和当前模板测试夹具，核查升级前后用户工程源码不变。
- [x] 更新 README、需求状态和迁移手册。交接时逐字段说明已支持平台、工具版本、最终证据、限制和剩余事项。只完成第一批时不要宣称已兼容全部官方声明。

## 双宿主验收命令

以下拟议命令在实现后从 nsh_build 根目录运行。示例仓库为可选集成输入，自动化测试需要自建临时夹具。选择器检查用 q 取消，不能把取消等同于构建通过。

```sh
cargo +nightly fmt --all --check
cargo +nightly test --locked
cargo +nightly clippy --locked --all-targets -- -D warnings
cargo +nightly build --locked
BUILD="$PWD/target/debug/nsh_build"
OWNED="$PWD/../nsh-components/examples/owned"
APP="$PWD/../nsh-components/examples/standalone"
"$BUILD" --project-root "$OWNED" doctor
"$BUILD" --project-root "$APP" doctor ios --managed
"$BUILD" --project-root "$APP" doctor android --managed
# 需至少有一台可选模拟器或真机。取消应以非零码退出，其他失败不能算通过。
if output=$(printf 'q\n' | "$BUILD" --project-root "$APP" dev ios --managed 2>&1); then
    echo "预期取消，命令却成功退出" >&2
    exit 1
fi
printf '%s\n' "$output" | grep -F '已取消，未安装应用' || exit 1
test ! -e "$APP/platform" && test ! -L "$APP/platform" || exit 1
(cd "$APP" && nsh build)
```

- 平台集成测试通过同一内部 HostLayout 和编译函数生成无安装的 Debug 构建。iOS 使用 generic/platform=iOS Simulator 及 CODE_SIGNING_ALLOWED=NO，Android 使用 :app:assembleDebug 和 -Pnsh.devAbi=arm64-v8a。两端回调都指定本次 BUILD。分别检查应用标识、注册函数、资源和库，复查 APP 下没有 platform。真实设备选择、安装与界面运行单独验收。
- 第二批后增加 `"$BUILD" --project-root "$APP" inspect ios --managed --target aarch64-apple-ios-sim --json` 以及 Android 对应命令。输出不依赖相邻仓库名字。第三批再与官方 `nsh package --target ios-simulator`、`nsh package --target android --abi arm64-v8a` 的测试包产物交叉核对。
- 无 SDK 的环境跑协议、路径、假设备和依赖图测试并明确标注缺失平台。任何失败先保留最小复现，不能用切换宿主或移除原生字段绕过。
