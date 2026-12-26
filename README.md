# nsh-build

命令从当前目录向上查找 `nsh.json`，传入 `nsh-build --project-root DIR …` 可指定应用。

## 安装与更新

安装 Rust nightly 和官方 NSH CLI 后，可在任意目录运行以下命令。GitHub 默认分支有新提交时，重新执行同一条命令即可更新。

~~~sh
cargo +nightly install --locked --git https://github.com/ploytoy-org/nsh-build.git
~~~

需要固定版本时，在命令末尾追加 `--rev <提交哈希>`。

## 命令与平台

`nsh-build dev` 在本机转发 `nsh run`（支持 `macos`、`windows`、`linux`、`gpui` 及 `mac`/`win` 简写）。`run` 是 `dev` 的别名。桌面 `build` 与 `package` 都直接转发 `nsh package --target <平台>`（含 macOS 签名参数在内的默认行为均跟随当前 NSH CLI，例如 `nsh-build package macos -- --sign -` 或 `nsh-build package linux -- --format deb`）。移动端使用下方独立工程。

桌面命令启动时会在标准错误流显示转发的命令和平台。在 macOS 和 Linux 交互终端中，如果官方 CLI 在 3 秒内没有输出进度，会显示等待秒数，收到第一段标准错误输出后自动清除计时。Windows、重定向日志或无法创建伪终端时只加启动提示。可追加 `--verbose` 查看编译日志，依赖解析期间仍可能没有详细输出。

新建工程使用模板 3、native 协议 2。模板 2、协议 1 仍可构建无需新增原生字段的应用。CLI 通过 `NSH_BUILD_BIN` 让 Xcode 与 Gradle 回调当前工具。IDE 直接构建时可用 NSH_BUILD_BIN 指定绝对路径，否则按 Cargo 安装位置和 PATH 查找。移动端适配以 NSH 的 Rust standalone 工程为准。

## 开始开发

在包含 `nsh.json` 的应用根目录执行。没有对应平台工程时，可显式使用托管 Debug，无需运行 init。

~~~sh
nsh-build doctor ios --managed
nsh-build dev ios --managed
nsh-build dev android --managed
nsh-build inspect android --managed --target aarch64-linux-android --json
~~~

托管工程保存在 `.nsh/mobile/hosts`。已有对应平台目录时会拒绝托管。需要自定义原生代码或发布时使用自有工程。

在 iPhone 真机上运行托管示例时，通过 `NSH_IOS_TEAM` 指定 Apple 开发团队的 Team ID。Xcode 需要有可用于 Debug 标识（如 `org.example.app.nshdebug`）的签名证书和描述文件。遇到 `requires a development team` 时先检查该变量，无需修改托管缓存。模拟器无需指定团队。

~~~sh
NSH_IOS_TEAM=你的团队ID nsh-build dev ios --managed
~~~

已有自有工程可直接执行以下命令。

~~~bash
nsh-build doctor
nsh-build dev ios
nsh-build dev android
~~~

- 在终端用 ↑ / ↓ 移动，Enter 确认，Esc 或 `q` 取消。即使只有一台设备，也要确认后才会安装。长列表可用 Page Up / Page Down 翻页。管道输入或简易终端下，`dev` 保留编号选择，输入结束时取消。
- iOS 默认列出全部可用设备，依次为真机、已启动的模拟器和未启动的模拟器。列表超过终端高度时可滚动。选中未启动的模拟器后会自动开机并等待系统就绪，构建时只编译所选模拟器的当前架构。
- Android 只展示 `adb devices -l` 中已授权且在线的设备。Debug 构建只编译所选设备的 ABI。
- 以 org.example.app 为例，两端的 Debug 标识均为 `org.example.app.nshdebug`，与现有正式版和旧开发版隔离。Release 使用 `org.example.app`。

### 构建输出与 Rust 日志

移动端 `dev`、`build` 和 `package` 都会显示当前阶段、耗时和编译输出。交互终端在等待时显示动态省略号，并保留 Cargo 的状态和诊断颜色。重定向时 Cargo 默认输出纯文本。可用 `CARGO_TERM_COLOR=never` 或 `CARGO_TERM_COLOR=always` 手动控制。默认折叠 Xcode 的环境设置、临时路径和 Gradle 跳过的任务。需要排查完整命令时追加 `--verbose`。详细输出可能包含本机路径、签名信息和环境变量，请检查后再分享。

`dev` 默认在启动后持续输出应用日志。Rust 业务代码可以用 `log::info!`、`log::warn!` 和 `log::error!`。Android 请优先使用 `log`，不要依赖 `println!`。

- iOS 模拟器通过 `simctl`、真机通过 `devicectl` 连接标准输出和标准错误。Ctrl+C 会结束控制台会话，信号可能一并终止应用。
- Android 根据本次启动的进程号过滤 `adb logcat`，默认展示 NSH 日志、AndroidRuntime 错误和 libc 致命错误。`--verbose` 可显示此进程的其他日志。Ctrl+C 停止监听，应用可继续运行。
- 只需安装并启动时，使用 `nsh-build dev ios --no-logs` 或 `nsh-build dev android --no-logs`。改动源码后重新执行 `dev` 或使用 IDE 构建，日志跟随不会自动重新编译。

## 工具与原生配置

| 范围 | 本项目验证的配置 |
| --- | --- |
| 通用 | 已安装的 Rust nightly、NSH CLI、仓库根目录的 `nsh.json` |
| iOS | macOS、Xcode 27.0、iOS Simulator 运行时。最低部署版本为 iOS 15，签名由 Xcode 管理 |
| Android | JDK 17、Android SDK 36、Platform Tools、NDK 27.0.12077973。最低 API 26，使用工程内的 Gradle Wrapper |

`nsh-build doctor` 会打印环境信息并核对接入脚本的 SHA-256。它不会安装工具、修改工程或代替签名验证。可用 `rustup target list --installed --toolchain nightly` 检查本机目标。仅在缺少目标时添加所需项。

~~~bash
# Apple Silicon 模拟器和 iPhone
rustup target add --toolchain nightly aarch64-apple-ios-sim aarch64-apple-ios
# Intel 模拟器另需 x86_64-apple-ios
rustup target add --toolchain nightly aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
~~~

Android SDK 可通过 `ANDROID_HOME` 配置，工具也识别 `ANDROID_SDK_ROOT` 和 PATH 中的 `adb`。Android Studio 可使用本机 `local.properties` 指定 SDK。IDE 启动的构建需要能找到 `cargo` 和 `nsh`。

### iOS

打开 `platform/ios/Example.xcodeproj`，选择 Example Scheme 和设备，直接 Run。新增 Swift 文件时选中应用 Target。Team 可在 Signing & Capabilities 设置，或写入仅限本机的 `platform/ios/Local.xcconfig`，内容为 `DEVELOPMENT_TEAM = 你的团队ID`。该文件已忽略。CLI 可用 `NSH_IOS_TEAM` 覆盖团队。真机运行需配对设备并准备对应 Debug Bundle ID 的描述文件。

`platform/ios/App/main.swift` 通过 `platform/ios/App/Bridge.h` 进入 Rust 静态库。NSH 的 `nsh_ios_app::run_rust` 负责 standalone 生命周期，`platform/ios/App/Info.plist` 声明 UIScene。Rust 中的组件注册、状态栏等配置保留在 NSH 生成的入口中。签名、权限、Framework、部署版本、Bundle ID、版本和构建号在 Xcode 中维护。

Xcode 可以在 Swift 入口直接断点。在调试控制台可用 `breakpoint set --file app.rs --line 12` 给当前 Rust 根组件设断点，行号随源码调整。Rust 根组件运行在 `nsh-engine` 线程。本机 Xcode 的 LLDB 可以按源码行暂停，缺少 Rust 语言插件时，部分局部变量显示会受限。

### Android

用 Android Studio 打开 `platform/android`。在 `platform/android/app/build.gradle.kts` 维护应用 ID、版本、ABI、SDK 和签名，在 `platform/android/app/src/main/AndroidManifest.xml` 配置权限和 Activity。可直接添加 Kotlin 或 Java 源码。默认使用 NSH 的 `com.longbridge.nsh.AppActivity` 和 Rust standalone 入口，Gradle 按构建类型加载生成的 Java、JNI 和资源。

IDE 的 Debug 构建默认包含项目配置的 ABI。CLI 使用选中设备的 ABI 缩短开发构建时间。调试时可在 Android Studio 的 Logcat 中按应用 ID 筛选。未剥离的 Debug 原生库位于 `platform/android/app/build/generated/nsh/debug/jniLibs/<ABI>/libnsh.so`。

## 构建和打包

移动端 `build` 和 `package` 默认使用 Release。两者都不会上传到商店。

- 交互终端执行 `build` 时先选设备，编译后安装到该设备，不自动启动。**Release 可能更新同包名的已安装应用**。开发调试请使用 `dev`。
- 只编译时运行 `nsh-build build ios --no-install` 或 `nsh-build build android --no-install`。标准输入或输出重定向时，`build` 自动跳过选择和安装。建议 CI 显式加 `--no-install`，即使分配了终端也不会等待输入。
- 移动端 `build` 默认在最终应用中剥离非必要的原生符号。需要在应用里调试原生代码时使用 `nsh-build build ios --keep-symbols --no-install` 或 `nsh-build build android --keep-symbols --no-install`。这仍然是 Release，Android 的 `libnsh.so` 保留调试信息后 APK 可能增大到原来的十几倍。
- `--keep-symbols` 只适用于移动端 `build`。Rust 中间库保留调试信息，供 Xcode 提取 dSYM 和 Gradle 输出原生符号。分析发布版本的崩溃时，保存对应版本的独立符号即可。
- `package` 始终不选设备、不安装。命令会完成构建、导出和符号校验，无需先执行 `build`。

| 命令 | 默认产物 |
| --- | --- |
| `nsh-build build ios` | `target/mobile/ios/Build/Products/Release-<sdk>/Example.app` |
| `nsh-build build android` | `platform/android/app/build/outputs/apk/release/app-release.apk` |
| `nsh-build package ios` | `dist/ios/debugging/Example.ipa` 和 `App.xcarchive`，dSYM 位于归档中的 `dSYMs/` |
| `nsh-build package android` | `dist/android/local/` 中的 `app-release.apk`、每个 ABI 的 `app-<abi>-release.apk`、`app-release.aab` 和 `native-debug-symbols.zip` |

iOS 选择模拟器时 `<sdk>` 为 `iphonesimulator`，真机和纯构建时为 `iphoneos`。

### Android 分发

已有工程先用新版 CLI 运行一次 `nsh-build upgrade android`，再执行 `nsh-build package android`。分包使用工程 Release 的 ABI 配置。默认模板会同时导出以下四个可以独立安装的 APK。普通 `build android` 仍只生成一个通用 APK。

| GitHub Releases 文件 | 适用设备 |
| --- | --- |
| `app-release.apk` | 包含工程配置的所有 ABI，适合不清楚设备架构的用户 |
| `app-arm64-v8a-release.apk` | 目前大多数 Android 手机和平板 |
| `app-armeabi-v7a-release.apk` | 支持 32 位 ARM 应用的设备 |
| `app-x86_64-release.apk` | x86_64 设备和相应模拟器 |

每台设备只需下载其中一个 APK。更新应用需保持签名一致并递增版本号。Google Play 使用 `app-release.aab`，商店按设备生成安装包。请单独归档 `native-debug-symbols.zip` 用于崩溃分析。调整 ABI 列表后，发布时只选取本次启用的架构，输出目录里可能保留以前的其他文件。

### 签名

**签名和编译模式分别控制。** 默认本地包适合验收，不能直接用来上架。Android 的本地 Release 包和正式应用共用包名，若设备已安装不同签名的正式应用，请用独立 Debug 版测试，避免卸载或覆盖已有数据。

- iOS 使用 `platform/ios/ExportOptions.plist` 的 `debugging` 导出方式，IPA 只能安装到描述文件允许的设备。通过 `NSH_IOS_EXPORT_OPTIONS` 指定自己的导出 plist，可选择 `app-store-connect`、`release-testing`、`enterprise` 等方式。只允许本地导出，输出目录为 `dist/ios/<method>/`。请预先在 Xcode 配好对应的证书和描述文件。
- Android 本地 Release 用开发 keystore 签名。发布时通过环境变量设置 `NSH_ANDROID_KEYSTORE`（建议使用绝对路径）、`NSH_ANDROID_STORE_PASSWORD`、`NSH_ANDROID_KEY_ALIAS` 和 `NSH_ANDROID_KEY_PASSWORD`。使用独立签名配置时输出到 `dist/android/distribution/`。请在 CI 密钥管理中配置凭据。
- 在分发流程中设置 `NSH_REQUIRE_DISTRIBUTION=1`，可以拒绝 Android 默认开发密钥及 iOS 的 `debugging` 导出。该检查只约束签名配置，不能替代商店的证书和上架校验。本地开发时取消设置该变量。

打包先在临时目录里生成文件。iOS 校验 IPA 签名、应用标识及 IPA、归档、dSYM 的 UUID。Android 核对 DEX、应用标识及各 ABI 从 Rust 库到 APK、AAB、调试符号的 ELF Build ID。校验成功后才替换对应产物。保留每次分发的整套符号文件，下次成功打包会刷新同名文件。

## 工程初始化与升级

`nsh-build init ios` 和 `nsh-build init android` 仅用于新工程。工具读取 `nsh.json` 的应用名称、ID、版本和构建号，把 [templates](templates) 写入不存在或为空的 `platform/<平台>`。已有内容和符号链接会被拒绝。初始化后以原生工程的 ID、版本号和构建号为准，应用名称及 Rust 根组件仍从 NSH 配置读取。

升级 NSH CLI 后，在含 `nsh.json` 的目录执行以下命令。也可从仓库根目录使用 `nsh-build --project-root examples/gallery upgrade`。

~~~sh
nsh-build upgrade --dry-run
nsh-build upgrade
nsh-build doctor
~~~

- `upgrade` 默认核对已有的 iOS 和 Android 自有工程。只处理一个平台可用 `upgrade android` 或 `upgrade ios`。托管 Debug 缓存无需升级。
- 命令检查协议和脚本摘要。当前模板的受管脚本有更新时，会同步脚本和摘要。NSH 版本变化时会更新 `platform/<平台>/nsh/manifest.json` 的 `nshVersion`。重复执行无变化，日常构建和 doctor 只提示版本差异。
- 任一所选工程有本地脚本改动时，预检失败并保留所有工程。请先备份并核对差异，将自定义逻辑移到应用工程，恢复原受管脚本后重试。工具不改签名、业务源码、应用版本或 Cargo 依赖。
- Android 新工程默认启用预测性返回。已有工程即使 NSH 版本未变，也可以运行 `nsh-build upgrade android --dry-run` 预览，再运行 `nsh-build upgrade android`。对于声明了 `com.longbridge.nsh.AppActivity` 的标准宿主，升级仅在主清单的 `<application>` 缺少该属性时补上 `android:enableOnBackInvokedCallback="true"`，保留显式值、占位符和 Activity 单独配置。自定义宿主请[手动核对返回处理](docs/mobile-host-migration.md#android-预测性返回)。
- 模板 2 同步 NSH 版本与 Android 返回配置，保留协议 1 和原接入脚本。跨模板升级需按[自有工程迁移说明](docs/mobile-host-migration.md)核对 IDE 设置。升级后请分别验证实际构建。

## 实现边界

1. 在项目目录或子目录使用 nsh-build。运行时无需工具源代码。
2. `platform/ios/nsh/build.sh` 和 `platform/android/nsh/mobile.gradle` 调用内部 `native` 子命令。它先执行 `nsh build`，取得 NSH 生成的组件入口和资源。移动端不依赖 NSH 自定义 target，也不会在 Debug 时执行 `nsh package`。
3. [nsh.rs](src/nsh.rs) 从 `.nsh/rust-describe` 读取 NSH CLI 生成的 Rust 入口，写到 `.nsh/mobile/<平台>/<模式>`，再按原生工程的实际身份构建。iOS 链接 `staticlib`，Android 使用 `cdylib` 和 Cargo 解析出的同版本 Java 宿主。生成目录与 Cargo 的 `target/` 都可以重新构建，不需要手工编辑。
4. 适配依赖 NSH 生成工程的内部结构。升级时重点检查入口格式、原生链接项、Java 宿主和资源布局。模板和正式工程分开维护，日常构建不会用模板替换原生源码。

## 移动端文档

- [宿主选择与迁移](docs/mobile-host-migration.md) 说明如何从模板 2 迁移并保留自有工程改动。
- [原生声明与预检](docs/native-inputs.md) 列出字段、报告格式和限制。

- [需求与验收](docs/mobile-requirements.md) 说明自有与托管两类宿主、官方打包字段和交付优先级。
- [技术设计](docs/mobile-design.md) 说明应用根、缓存、模板协议、目标依赖图和平台构建时序。
- [实施计划](docs/mobile-plan.md) 提供子 agent 的任务边界、测试及交接方式。

完整验证范围和未覆盖项见[移动端验收记录](docs/mobile-acceptance.md)。
