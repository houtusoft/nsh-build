# 移动端构建后续需求

2026-12-17 · 基线为模板 2、协议 1。当前实现使用模板 3、协议 2。参见[使用说明](../README.md)、[预检与字段](native-inputs.md)和[验收记录](mobile-acceptance.md)。以下保留原始设计与验收目标。

## 目标与优先级

希望应用引入符合官方约定的 Rust 库后，既能通过官方 NSH 打包，也能使用自己的 Xcode 或 Gradle 工程。应用开发者无需为每个库查找链接参数、手工复制 Android 库或编辑生成的 runner。工具不能依赖具体组件名、示例路径或业务仓库。

| 优先级 | 交付项 | 验收依据 |
| --- | --- | --- |
| P0-H | 显式托管宿主，先覆盖 iOS 和 Android Debug | 无 platform 的应用可选设备，原生工程只生成到缓存，自有工程继续可用 |
| P0-M | 发现并报告官方 metadata，识别当前工具会漏掉的要求 | 精确到包、版本、目标、feature 和字段的结果 |
| P1 | iOS 最终链接，Android JAR 和 AAR | 真正的应用目标能使用依赖中的符号、类和资源 |
| P2 | 应用配置合并、国际化、权限和独立 DEX | 检查归档、最终应用和系统合并产物 |

先交付 P0-H 的宿主选择、路径与回调，再将 P0-M 的诊断接入两种模式。P1、P2 的各平台适配按字段分别验收。优先覆盖组件库的两套示例，再推进业务应用迁移。

## 参考应用与验收边界

| 输入 | 当前可用基准 | 目标 |
| --- | --- | --- |
| nsh-components/examples/owned | 自有 Xcode、Gradle 工程，模板 2、协议 1 | 保持原命令、IDE、Debug 身份、Release 导出和用户改动 |
| nsh-components/examples/standalone | 只包含 Cargo.toml、nsh.json 和 Rust 入口，用官方 CLI 编译 | 不运行 init 就能用 nsh_build 选 iPhone、模拟器或 Android，验证同一 Gallery |
| 独立测试工程 | 工具仓库内按需生成的最小 Rust 依赖和宿主 | 证明声明解析和最终链接、类加载及资源合并真实生效 |

两套示例均使用 gallery 和 full，应用 ID 有意不同。验收比较页面行为、注册调用和各自正确的身份，不能要求产物逐字相同。两套示例当前都没有声明额外的原生打包字段，构建成功不能替代专用测试包。nsh_build 不引入对组件库的编译或测试硬依赖。

## 当前路径与缺口

1. [工程初始化](../src/project.rs) 读取 nsh.json 并生成 platform/ios 或 platform/android。此后原生工程拥有应用 ID、签名、版本等配置。IDE 与命令行通过相同的 native 回调编译。
2. [移动端入口转换](../src/nsh.rs) 运行 nsh build，读取 .nsh/rust-describe 的 runner，iOS 改为 staticlib，Android 改为 cdylib。官方 CLI 发现 Cargo 生态中的模块并生成注册调用。发现模块成功只能证明它进入了生成入口。
3. 官方 CLI 在目标构建阶段把 ios.linkerArgs 写到可执行文件的 build.rs。描述阶段该脚本可能为空，当前转换遇到实际 rustc-link-arg-bins 输出会报错。不能从脚本文本是否为空推断库没有链接要求。iOS 最终二进制由 Xcode 链接。
4. Android 当前按 Cargo 解析结果收集 NSH 后端 Java，再交给 Gradle。其他库的 JAR、AAR、DEX、清单和资源各有独立的处理要求。
5. 官方 ModuleMeta 为 CLI 内部实现。优先复用未来稳定的导出接口，目前以[官方字段说明](https://github.com/longbridge/nsh/blob/24aaed6/website/zh-CN/docs/nshm.md#L700)和[参考合并实现](https://github.com/longbridge/nsh/blob/24aaed6/crates/nsh-cli/src/module_meta.rs)编写兼容性测试，避免依赖私有 Rust 类型。

## P0-M　发现、合并和诊断

- 以实际构建 runner 为准，按目标 triple、ABI 和构建选项读取 cargo metadata 的 resolve.nodes、包 ID 和生效 feature。处理本地路径、Git、registry 及传递依赖。先读 `[package.metadata.nsh]`，再读 `[package.metadata.nsh.features.<feature>]` 中已开启的部分。多 ABI 分别核对，发现应用级冲突时不得只取第一份。
- 按官方顺序处理包，记录声明字段、来源、平台、功能、支持状态和合并结果。库文件相对声明包的 Cargo.toml 解析。检查 [write_retargeted](https://github.com/longbridge/nsh/blob/24aaed6/crates/nsh-cli/src/rust_app.rs#L3312) 重写清单后丢失 metadata 的情况。必要时用 nsh-source-dir 定位并核对原包身份，保留 runner 实际启用的 feature。不能确定来源则给出诊断，不猜测调用目录。
- 提供可重复查看的诊断报告，区分已处理、无关平台、未开启、未知和暂不支持。官方忽略的未知字段警告，已知且影响当前产物的未支持项明确报错并给出处理建议。避免输出签名材料、私有 URL 凭据、完整环境和占位符实际值。
- 无相关声明的应用保持现有行为。输入变动、切换 feature、删除依赖或切换 ABI 后重算，隔离并发构建。优先生成中间输入，不回写原生工程源码和官方生成物。

## P1　最终链接与库打包

### iOS

- 将 `ios.linkerArgs` 传给最终 Xcode 应用链接步骤。保留每个参数的边界、原始次序和重复项，特别是多组 -force_load 与对应归档、路径空格和 -ObjC。不能按空格重切或转成 shell 指令。
- 评估由前置步骤生成链接响应文件，在应用目标中声明输入和构建顺序，覆盖首次构建、增量、IDE Run 和 Archive。不要把只针对 Cargo 可执行文件的参数直接用于 staticlib。
- 单独核对 build.rs 的 rustc-link-lib、framework 和搜索路径能否到达最终链接，定义缺失时的诊断和补充方式。验证静态库对象在 Release 裁剪下仍可调用。Swift 运行时、嵌入动态库与任意 Swift 工程构建不由 linkerArgs 自动解决。

### Android

- 解析 `android.libraries` 的本地 JAR、AAR。Gradle 解析依赖和合并资源前就要知道完整输入。仅在 preBuild 执行后复制文件可能太晚。确保 Android Studio 首次同步、CLI 和增量构建结果一致。
- 检查类、资源、AAR 自带清单和 JNI 库，处理路径空格、重复版本、同名资源和重复类。遵循官方应用指定版本优先、应用资源优先及稳定的库顺序，无法等价处理时报出来源。不要承诺自动编译任意 Kotlin 项目。
- 独立 DEX 另做打包与加载测试。支持前给出明确错误，不能按 JAR 处理。

## P2　应用声明与签名边界

| 字段 | 要求 |
| --- | --- |
| `ios.infoPlist` | 校验保留键、数组和冲突，检查构建后的 Info.plist |
| `ios.infoPlistStrings` | 仅引入应用支持的语言和生效键，应用覆盖文案时排除失效翻译 |
| `ios.entitlements` | 生成签名输入，验证签名后权限，缺少开发者账户能力时明确提示 |
| `android.permissions` | 支持官方短名和完整权限名，去重并验证最终清单 |
| `android.queries`、`android.application` | 按官方白名单解析完整 XML 元素，验证属性、命名空间、占位符和合并结果 |
| `android.manifestPlaceholders` | 仅应用可设置，拒绝来自库的声明。applicationId 以当前构建变体为准 |

遵循官方的应用覆盖、普通数组去重合并和冲突规则。两个库声明不同标量时由应用显式决定，否则指出双方来源。原生宿主拥有的 ID、版本、签名及部署配置继续由宿主管理。若 nsh.json、库要求与原生工程存在无法自动消解的矛盾，报告具体位置，禁止静默覆盖。桌面平台继续交给官方 CLI。

## P0-H　无需维护原生工程的开发模式

现有工具的移动端命令需要 platform 下的自有工程。NSH 0.9.0 的官方 iOS 运行命令只支持模拟器。目标是允许无自有工程应用直接选择 iPhone，复用现有 Debug 编译、安装和日志能力。

- **H1　显式选择**。拟新增 `dev ios --managed`、`dev android --managed` 和对应的 doctor。run 别名、--project-root、--no-logs、--verbose 保持一致。现有移动端命令默认走自有工程。已存在目标工程、残缺目录或符号链接时拒绝托管。桌面转发不变。
- **H2　不污染源码**。仅在应用可再生缓存中渲染宿主。移除缓存后能重新生成。真实应用根负责 Rust、资源和配置，缓存宿主负责 IDE 工程和平台输出。覆盖含空格、中文、嵌套 workspace、相对路径、不同 ABI 和并发。
- **H3　运行与取消**。复用原有选择器。取消、输入结束或无设备均不得安装。iOS 保留模拟器和真机、Android 保留在线已授权设备及 ABI 选择。签名失败不得换包名、降级成模拟器或安装历史产物。保留 .nshdebug 和日志行为。
- **H4　诊断与迁移**。doctor 显示当前模式、模板、协议、必要工具和缺口，不写宿主。init 继续为真实应用创建自有工程。明确区分缓存重建和用户工程升级，保留模板 2 回归样例。
- **H5　首版边界**。托管只支持移动端 Debug 和诊断。暂不承诺托管 Release、归档导出、持久化 IDE 修改或复杂原生扩展。自有工程保留其现有行为。详细规则见[设计](mobile-design.md)。

## 回归验收

1. 建立最小依赖样例，覆盖无声明、直接与间接依赖、同名不同版本、开关 feature、平台限制、版本重定向、重复库、冲突和应用覆盖。与同版本官方 NSH 的预期产物交叉核对，记录有意差异。
2. iOS 验证模拟器和真机架构、Debug 与 Release、最终符号和运行时调用。签名设备和归档另查嵌入资源、有效 plist 及 entitlements。Android 验证单 ABI Debug、多 ABI Release、APK 与 AAB 内类、资源、清单和符号。
3. 对比 CLI、Xcode 和 Android Studio，覆盖新工程、旧模板、修改过的脚本和并发构建。需要新协议时明确迁移步骤，保留用户工程。未升级且无相关需求的模板继续可用。
4. 托管模式单独验收无 platform 的首次启动、重复构建、清缓存、切换设备、取消、签名错误和转入自有工程。每轮都检查源码目录无额外生成工程。
