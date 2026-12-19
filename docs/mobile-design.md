# 移动端宿主与原生依赖设计

2026-12-17 · 基线为模板 2、协议 1。当前实现使用模板 3、协议 2。参见[使用说明](../README.md)、[预检与字段](native-inputs.md)和[验收记录](mobile-acceptance.md)。以下保留原始设计与验收目标。

## 1. 应用与宿主

应用根是含 nsh.json 的真实目录。宿主是 Xcode 或 Gradle 工程。现有代码用同一个 root 代表这两个位置，[Xcode 脚本](../templates/ios/nsh/build.sh) 与 [Gradle 插件脚本](../templates/android/nsh/mobile.gradle) 从工程向上两级找应用。[Android 输出校验](../src/nsh.rs) 还要求这个祖先就是应用根。只把模板生成到缓存会让编译和产物查找指向错误的位置。

采用两种显式模式，继续复用一套模板和安装流程。无自有工程的应用也可直接使用官方 CLI，这是独立的回归基准。

| 提议命令，均从应用根执行 | 选择规则与效果 |
| --- | --- |
| `nsh-build dev ios`、`run android` | 保留原有自有工程模式。缺少工程时提示 init 或 --managed，损坏时报告原错误 |
| `nsh-build dev ios --managed`、`dev android --managed` | 检查应用配置，选择设备后才生成缓存宿主。Debug 编译、安装、启动和日志沿用现有行为。支持 --no-logs 和 --verbose |
| `nsh-build doctor ios --managed`、`doctor android --managed` | 只检查环境、模板与应用配置，显示预计宿主位置、可用性和冲突。无需先生成缓存 |
| `nsh-build inspect ios --target aarch64-apple-ios-sim --mode debug` | 按指定目标生成依赖报告，无需设备。Android 接受 Rust triple，如 aarch64-linux-android。可加 --managed 或 --json |
| `build`、`package` 加 --managed | 首批明确拒绝，保留已有 Release、签名与分发逻辑。后续视需求扩展 |

`--project-root DIR` 仍置于子命令前。移动端参数沿用当前 TargetArgs 解析，doctor 单独解析平台与开关。doctor --managed 必须指定移动平台。init 不接受该开关。桌面继续原样转交官方 CLI，保留 `--` 后的参数语义，不新增会截获桌面参数的全局开关。

对请求平台检查 `platform/<os>`，存在任何目录、文件、断链或损坏的工程时，显式 --managed 报冲突并保留原件。另一平台有工程不影响当前平台。异常或符号链接父目录也应报告。默认行为不会在校验失败后猜测或自动切换。托管用户要转为自有工程，直接在真实应用根运行现有 init 创建目标平台，之后省略 --managed。无需移动缓存或改动源码。

## 2. 目录、身份和生命周期

```text
app_root/
  nsh.json                          应用入口及配置
  platform/<os>/                    仅自有模式
  .nsh/mobile/<os>/cli.lock         两模式共用的 CLI 互斥锁
  .nsh/mobile/prepare.lock          保护官方 rust-describe
  .nsh/mobile/hosts/<os>/<key>/
    owner.json                      完整性、模式与缓存版本
    platform/<os>/                  可重建的托管工程
  .nsh/mobile/<os>/<mode>/          现有 runner 及 compile.lock
  target/mobile/ios/                自有 Xcode DerivedData
  target/mobile/managed/ios/<key>/  托管 Xcode DerivedData
```

- 引入 `HostLayout { app_root, host_root, platform, kind }`，自有时两根相同。`project_dir()`、`derived_data()`、`android_outputs()` 统一派生。Rust 入口、Cargo 目标、nsh.json、锁和配置查找固定用 app_root。Gradle Wrapper、工作目录、output-metadata.json 和 Xcode Scheme 取自实际宿主。读取产物和安装必须使用同一 layout，不扫描其他缓存键。
- 将 [project::init](../src/project.rs) 分成读取并校验配置、渲染到空目录、发布三步。自有 init 保持原参数及不覆盖语义。托管复用渲染，应用名称、ID、版本和构建号来自 nsh.json，保留模板图标默认值，未支持的自定义宿主配置应诊断。Debug 只附加一次 `.nshdebug`。实际 Xcode Build Settings 或 Gradle variant 提供最终身份，检查 Info.plist 或 APK、assets/nsh/app.json 与 runner 一致。
- key 用带版本的规范化输入计算 SHA-256，包含应用根路径、平台、应用身份、渲染输入、模板内容摘要、协议、工具版本和完整 NSH 版本标识。不能仅用 [nsh_version](../src/lib.rs) 当前提取的语义版本区分不同构建。SDK、架构和模式进入构建输入及报告键，纯 Rust 编辑不重建宿主。不得纳入证书、团队值、环境转储或私有 URL。
- 在选择设备前完成只读分流。取消时不创建宿主、不编译或安装。选定后取得应用级平台锁，复查冲突，再在同文件系统临时目录渲染、验证并 rename。已有合法宿主按模板文件摘要校验复用，忽略 IDE 和构建输出。来源不明、标记缺失、内容损坏或路径越界时拒绝覆盖，报告具体路径和重新生成方式。允许在同一平台锁内为已证明归属且损坏的缓存生成新一代，禁止递归删除用户提供的目录。旧键可留待用户清理缓存。
- 保留 `cli.lock → compile.lock → prepare.lock` 的顺序。CLI 持第一把，回调只取后两把，prepare 完成就释放末一把。禁止父进程持有子进程需要的同一把锁。日志跟随前按现有逻辑释放平台锁。不同模式可复用编译缓存，生成报告、临时文件和最终产物需按本次目标隔离。若 prepare 产物还引用官方重写的目录，先固定所需输入或延长保护范围，测试并发切换平台。
- 签名仍由 Xcode 和本机工具配置负责。托管 iPhone 沿用 NSH_IOS_TEAM 及本机描述文件，团队不写入共享模板。Gradle 使用本地 SDK/NDK 及 Debug 凭据。托管首版只承诺 CLI Debug，不承诺缓存目录中的 IDE 改动持久保存。自有工程的 IDE Run 与 Archive 继续工作。

## 3. 回调与版本演进

首批建议新模板版本 3、native 协议 2。保留模板 2 / 协议 1 的读取和构建分支。manifest 记录受管脚本摘要和实际能力，不能只比较版本数字。后续增加必需的脚本输出、Gradle 集成或 Xcode 设置时分别声明能力，已发布模板发生变化要提升模板版本。

1. Xcode 通过显式 Build Setting 传递 NSH_APP_ROOT，脚本在 env -i 前解析并向 CLI 传 `--project-root`。Gradle 用显式项目属性传递真实应用根。两端都传 `native … --host-root <宿主根>`。自有 IDE 没传覆盖值时才按两级祖先定位原根。路径通过独立 argv 传递，覆盖中文、空格和 Windows 前缀。
2. 解析真实应用根后，native 根据协议、目标、配置和 owner 标记重新验证宿主归属。传入 host-root 只用于匹配，不直接授予写权限。协议 1 继续使用自有布局，拒绝托管参数。校验失败发生在创建暂存目录及替换产物之前。
3. Android 输出限定为校验后 host_root 下的 `platform/android/app/build/generated/nsh/<mode>`，保留 [validate_output](../src/nsh.rs) 的目录、祖先、符号链接、Windows 路径检查。iOS 自有工程允许 IDE 自定 DerivedData，仍须满足既有后缀检查。托管 iOS 还须位于本次受控 DerivedData 下。不能放宽整个应用或临时目录的写入范围。
4. 旧协议没有新增需求时原样运行。有已识别的要求而模板无法消费时，指出字段、来源、所需能力和迁移文档。新工具先支持旧工程。旧工具遇到新协议要明确失败。通过独立空目录生成新模板对比，迁移受管脚本、输出声明和必要的工程设置后由 doctor 校验，禁止自动覆盖自有工程或直接篡改摘要。

## 4. 目标依赖图与可检查报告

把 [nsh::prepare](../src/nsh.rs) 拆为生成入口、解析目标、准备平台输入。保持官方目录只读。生成 runner 后，在同一 nightly、相同 Cargo 配置和 runner 工作目录执行 `cargo metadata --format-version 1 --filter-platform <triple> --manifest-path <runner>/Cargo.toml`。转换后的 workspace 首次可能需要裁剪或同步锁文件，先在编译锁内完成，再让报告与构建使用同一份解析结果。保留现有 --no-deps 查询用于调试优化，它不能提供 feature 图。

- 以 [NSH ModuleMeta](https://github.com/longbridge/nsh/blob/24aaed6/crates/nsh-cli/src/module_meta.rs) 为基准。以 resolve.nodes 中的 ID 关联 packages，稳定按 ID 排序，先合并包级声明，再按 node.features 顺序处理已启用分支。记录字段归属包、版本、声明目录及分支，不按同名包合并。每个目标独立计算，多架构产物要求应用级配置一致，不能表达的差异要列出目标和来源并停止。重复链接参数不得因多个架构重复叠加。
- 对 [write_retargeted](https://github.com/longbridge/nsh/blob/24aaed6/crates/nsh-cli/src/rust_app.rs#L3312) 产生的重定向包，只有在确认为本次官方生成、缺少相应 metadata、原目录标记有效且原包名版本匹配时才回查。用原包 cargo metadata --no-deps 兼容 workspace 继承，feature 仍取实际 runner。路径相对于原声明清单。发现身份不确定、重定向环或声明矛盾时失败。记录恢复标记，普通第三方 crate 的同名文件无效。
- `inspect` 运行到生成报告即可，不启动 Xcode、Gradle、设备或安装。允许在应用的生成目录创建描述和 runner，须提示可能触发 Cargo 构建。`--json` 的 stdout 只包含一个 JSON 对象，子进程日志走 stderr。以选定模板和默认变体模拟身份，报告明确标记尚未读取 IDE 最终设置。普通 doctor 继续轻量，不触发编译。
- 报告 v1 至少包含 schemaVersion、platform、target、mode、host、templateVersion、nativeProtocol、entries、diagnostics。单项提供脱敏的 package、version、sourceRef、feature、field、status、reason。状态为 applied、inactive、other-platform、unknown、unsupported、conflict。applied 表示本阶段具备消费路径，最终产物另验。未知字段警告。已知且影响当前构建的 unsupported 或 conflict 使 inspect 和实际构建均非零退出，机器输出仍能解析。禁用分支和其他平台不阻止当前目标。
- 结构化报告仅用于诊断，真实路径和参数保留在内部模型，不把报告反向解析成构建参数。默认不公开环境、签名材料、占位符值或含凭据的包 ID。实际构建以同一解析器复算，禁止沿用上次成功报告。失败不得安装旧应用。

## 5. 最终产物

### iOS

- `ios.linkerArgs` 按上游检查拒绝空参数、NUL 和换行。参数边界、顺序、重复项保持不变。用编译器驱动支持的响应文件转义，覆盖空格、引号、反斜线与连续 -force_load。原有 OTHER_LDFLAGS 与 libNshMobile.a 保留。不得拼接 shell 或将未知相对参数一律改成工程路径。
- [工程模板](../templates/ios/NshTemplate.xcodeproj/project.pbxproj) 在现有脚本阶段声明额外输出 `$(DERIVED_FILE_DIR)/NshMobile/link.rsp`，Debug 和 Release 的最终链接步骤消费它。无参数时生成空文件，验证首次构建依赖顺序。使用 Xcode 实际链接日志和可调用符号证明生效。若工具链提前展开响应文件，改为构建图生成前的显式准备步骤，同时证明 IDE 首次 Run 可用。禁止仅移除现有 build.rs 拒绝逻辑。已知 bin 输出需通过结构化参数等价替代，未识别输出继续报错。
- 对 `ios.infoPlist`、`infoPlistStrings` 和 `entitlements` 分别合并。遵守官方保留键、应用优先、列表去重、冲突和语言过滤。宿主显式设置优先保护，和声明不兼容时报出字段与来源。使用独立生成输入并接入 ProcessInfoPlistFile、资源及签名阶段，不能在签名后改包。先验证 Xcode 在冷构建读取 entitlement 的时点，如要求构建前存在则做独立预生成并明确 IDE 接入，未通过前按不支持处理。账户能力、Profile 和证书不由工具创建。

### Android

- `android.libraries` 的库路径相对声明清单解析，应用配置相对应用目录。应用项优先，同路径保留首项，版本替换按上游可识别的库规则执行。JAR/AAR 输入须在变体依赖解析前可用。建议在 [Gradle 脚本](../templates/android/nsh/mobile.gradle) 中按 variant 延迟提供文件集合，解析时通过协议 2 的 prepare-only 回调获取完整文件列表。CLI 与 Android Studio 使用同一路径，不能依赖 compileDebugNsh 结束后才复制文件。交给 AGP 处理类、资源、清单和 JNI 库。不得在 IDE 同步时触发安装或完整目标链接。
- 准备回调在独立进程完成并释放锁，输出带输入指纹的变体清单。编译阶段重新核对依赖、ABI 和身份，变化则提示重新同步并停止。禁止 Gradle 解析递归调用 Gradle。首次同步、增删库、切换 feature、离线缓存和多 ABI 均须验证。独立 DEX 先报不支持，后续以最小样例验证合并、类加载和重复类诊断，不能按普通 JAR 交给编译器。
- `permissions` 规范化并去重。`queries` 和 `application` 用官方标签白名单和 XML 结构约束检查。`manifestPlaceholders` 仅允许应用提供，applicationId 取变体实际值。通过 AGP 合并输入或合并产物转换接入，保留应用组件、NSH provider 和 launcher，核对冲突日志及 APK/AAB 最终清单。不能覆盖源 AndroidManifest.xml。

## 6. 范围与退出条件

每个里程碑必须有独立测试、旧工程回归和真实产物证据。尚未支持的已知需求要保留明确诊断。不会为了消除报错悄悄使用另一套打包流程。验证命令、测试包和失败条件见[计划](mobile-plan.md)。自有工程继续支持现有 Release 与导出，托管模式首版只扩展 Debug。桌面转发、任意 Swift Package 或 Kotlin 工程自动编译、签名托管及商店上传均不在本期。
