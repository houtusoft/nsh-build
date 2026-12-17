# 移动端验收记录

本轮采用 NSH 0.9.0、Rust nightly、Xcode 27、iOS 18.1 模拟器及 Android arm64 USB 真机。使用本地构建的 nsh_build，避免误用已安装版本。

## 复验

~~~sh
cargo +nightly fmt --all --check
cargo +nightly clippy --locked --all-targets -- -D warnings
cargo +nightly test --locked
cargo +nightly build --locked
export NSH_BUILD_BIN="$PWD/target/debug/nsh_build"
~~~

自有示例使用模板 2 和协议 1。iOS 模拟器显示组件首页，Android 真机安装并启动，复查进程存活。托管示例使用同一组件库，验收后应确认没有创建 platform。

### iOS 原生声明

用独立的最小描述夹具隔离最终链接与签名输入。以下脚本需要新目录，提供模拟器标识后会安装测试应用。

~~~sh
sh tests/fixtures/apple/verify.sh "$NSH_BUILD_BIN" "$TMPDIR/ios-proof-$$" "$SIMULATOR_UDID"
~~~

真实 Cargo 和 Xcode 已通过模拟器 Debug、模拟器和 iphoneos 无签名 Release。运行时两份静态库的调用结果为 42，核对了中文翻译、Info.plist 数组、模拟器二进制中的权限。增量移除后对应符号、翻译、权限和配置键均消失，链接响应文件为空。模拟器临时签名无法证明真机证书和分发权限有效。

### Android 原生声明

在独立 NSH 应用中运行 `sh tests/fixtures/android/prepare.sh "$APP"`，把生成的 android.json 中的 android 对象合并进应用 nsh.json。使用 JDK 17、SDK 36、NDK 27.0.12077973 和 AGP 8.12.0。独立 Gradle 工程已离线验证 Debug APK、Release AAB、三种 ABI 的 JNI、AAR 资源与组件、变体占位符及增量删除独立 DEX。

复验脚本为 `sh tests/fixtures/android/verify.sh "$NSH_BUILD_BIN" "$TMPDIR/android-proof-$$"`。独立夹具使用最小描述器、真实 Cargo 与 AGP，关闭 feature 后旧 JAR、AAR、DEX 和 JNI 均已清除。另用官方 NSH 描述器和托管工程构建完整测试应用，在 USB 真机按应用 PID 过滤日志，得到 `NSH_METADATA_TEST: jar+aar+dex+jni`，确认四种输入实际加载。

## 综合结果

- 两套示例均经本地 CLI 在 iOS 18.1 模拟器和 Android arm64 真机安装并启动。iOS 截图核对了相同组件首页，Android 核对了进程和托管示例的前台 Activity。托管示例无 platform 目录。独立宿主快照另通过双架构模拟器及 Android 单 ABI 构建。
- Rust 测试 80 项通过，2 项依赖 SDK 的测试默认跳过。格式、严格 Clippy 和 Git 差异空白检查通过。Xcode 无签名 Archive 和 dSYM 已核验，资源冲突时构建失败且保留宿主原件。
- 未验证 Android Studio 或 Xcode 图形界面、Windows、iPhone 真机签名及 IPA 导出。官方 CLI 示例基线与专用夹具分开验证，未逐字段比对官方打包产物。iOS 专用夹具首次运行返回 42，后续一次重复启动超时，最终无安装矩阵及两套实际示例启动均通过。
