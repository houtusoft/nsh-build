# 从 Rust 包接入原生依赖

库在 Cargo.toml 中声明平台需求。使用方启用相应依赖和 feature，模板 3 在构建时解析真实目标的 Cargo 图。库文件路径相对声明它的包，发布前用 `cargo package --list` 核对文件是否随包发布。

~~~toml
[features]
camera = []

[package.metadata.nsh.ios]
linkerArgs = ["-ObjC"]

[package.metadata.nsh.features.camera.android]
permissions = ["CAMERA"]
~~~

## 预检

~~~sh
nsh-build inspect ios --target aarch64-apple-ios-sim --managed --json
nsh-build inspect android --target aarch64-linux-android --mode release
~~~

第一条用于无 iOS 工程的应用，第二条用于自有 Android 工程。托管只支持 Debug。预检可能运行 NSH 描述程序、Cargo 和依赖的构建脚本，并更新生成目录。只在可信工程执行。预检不选择设备、不安装应用、不创建托管宿主。仅检查环境可用 doctor。

报告 v1 的 stdout 是单个 JSON 对象，外部工具日志在 stderr。schemaVersion、platform、target、mode、host 描述请求。templateVersion 和 nativeProtocol 描述宿主，报告生成失败时可为 null。identitySource 为 preview，实际 ID 和版本以 Xcode 或 Gradle 回调为准。diagnostics 包含需关注的问题。entries 按声明记录 package、version、sourceRef、feature、field、recovered、status 和 reason，不包含字段原值。请同时检查退出码，报告生成失败时空数组不能代表通过。

| status | 处理 |
| --- | --- |
| applied | 已纳入目标输入，仍须由平台工具构建与签名 |
| inactive | feature 未启用或声明为空 |
| other-platform | 仅其他平台使用 |
| unknown | 警告，需检查拼写或自有工程配置 |
| unsupported | 宿主或协议缺少能力，阻止构建 |
| conflict | 声明无效或合并冲突，阻止构建 |

## 原生输入

- iOS 支持 linkerArgs、infoPlist、infoPlistStrings、entitlements。最终链接由 Xcode 消费有序参数。使用共享 Scheme，保留预处理步骤。修改权限后重新构建，签名能力由开发者账号和描述文件决定。
- Android 支持 libraries 中的本地 JAR、AAR 和独立 DEX，以及 permissions、queries、application。manifestPlaceholders 仅在应用 nsh.json 的 android 下设置。applicationId 由变体提供。声明权限不会代替运行时授权。
- Android 的准备回调提供变体输入，编译时重新校验指纹。发生变化请重新同步和构建。多 ABI 要求各目标的应用级输入一致。独立 DEX 接入依赖 AGP 8.12.0 内部接口，升级 AGP 需重新核验 APK、AAB 和运行时类加载。
- 模板 2 遇到需要新能力的声明会中止。按[迁移说明](mobile-host-migration.md)更新自有工程。不要只修改 manifest 中的协议号或摘要。
