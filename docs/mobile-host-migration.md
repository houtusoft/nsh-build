# 移动端宿主迁移

已有模板 2、native 协议 1 的工程可以继续使用原有命令。先更新 CLI，再按应用的实际需求迁移模板。自有工程中的签名、应用 ID、版本和 IDE 配置由应用维护。

## 从托管调试转为自有工程

以下命令从含 `nsh.json` 的真实应用根运行，按需将 `ios` 换成 `android`。

```sh
nsh-build doctor ios --managed
nsh-build dev ios --managed --no-logs
```

`doctor` 只读检查。第二条命令在选定设备后创建缓存并安装 Debug 应用。取消选择不会创建工程。托管模式仅适用于没有对应 `platform/<os>` 的应用。即使目标为空、残缺或是断链，工具也会保留原件并报冲突。

需要持久编辑 Xcode 或 Gradle 工程、构建 Release 或导出时，在应用根执行以下命令。

```sh
nsh-build init ios
nsh-build doctor ios
```

之后使用 `nsh-build dev ios`。无需复制缓存。缓存宿主位于 `.nsh/mobile/hosts/<os>/<key>`，iOS 的 DerivedData 位于 `target/mobile/managed/ios/<key>`。模板、应用身份、路径或工具输入变化会生成新键。若工具提示缓存损坏，先停止正在使用它的构建，核对提示路径并移走需保留的内容，再把有问题的那一代目录移出缓存。下一次选择设备后会重新生成。请勿手改 `owner.json` 或把自有工程移入缓存。

## Android 预测性返回

在应用根运行 `nsh-build upgrade android --dry-run` 预览，再运行 `nsh-build upgrade android`。无需重新初始化。标准宿主在 `platform/android/app/src/main/AndroidManifest.xml` 的 `<application>` 上启用 `android:enableOnBackInvokedCallback="true"`，需要 compileSdk 33 或更高。升级保留显式值，若用占位符或按构建类型覆盖，请检查合并后的清单。

Android 12 及以下继续走原按键路径。Android 13 起，系统可以把返回手势直接交给新回调。仅依赖旧版 `onBackPressed()` 或 `KEYCODE_BACK` 的自定义 Activity 可能收不到手势，请先接入 AndroidX 的 `OnBackPressedDispatcher` 或平台 `OnBackInvokedDispatcher`。Android 14 起 NSH 0.11 可在手势期间预览页面和弹层动画。升级后检查取消侧滑、逐层返回、键盘收起以及在首页返回桌面。

## 升级自有工程到模板 3、协议 2

在应用根生成独立参考副本，避免覆盖自有工程。以下示例用于 macOS 或 Linux，可以只执行所需平台的初始化。

```sh
reference="$(mktemp -d)"
cp nsh.json "$reference/nsh.json"
nsh-build --project-root "$reference" init ios
nsh-build --project-root "$reference" init android
diff -ru "$reference/platform/ios" platform/ios
diff -ru "$reference/platform/android" platform/android
```

`diff` 发现差异时返回 1。先保存自定义改动，再逐项核对。

- Xcode 要核对 `nsh/build.sh`、共享 Scheme 的 Build 前置步骤、应用目标的脚本输出和 Debug、Release 的 Build Settings。保留应用原有的库和链接参数，核对生成的 Info.plist、权限文件及链接响应文件的路径。CLI 设置 `NSH_APP_ROOT`，自有工程从 IDE 启动时可省略。
- Gradle 要核对 `nsh/mobile.gradle`、`app/build.gradle.kts` 的变体、源集和依赖接入。CLI 通过 `-Pnsh.appRoot` 指明应用目录。自有工程从 IDE 启动时沿用默认的两级祖先。
- 两端回调都要传入 `--project-root <应用根> native <os> --protocol 2 --host-root <宿主根>`。自有模式下两个根相同。路径应分别作为独立参数传入。先完成工程接入，再同步与脚本配套的 `nsh/manifest.json`。仅修改版本或摘要不会增加工程能力。协议 1 不接受 `--host-root`。

回到真实应用根执行 `nsh-build doctor ios` 或 `nsh-build doctor android`，核对模式、模板、协议、工具及脚本修改警告。让 IDE 的 `NSH_BUILD_BIN` 指向同一份 CLI，用新的构建目录验证首次 Debug 构建，再验证增量构建和实际使用的 Release 流程。诊断通过本身不能证明最终链接、权限、签名或安装包中的资源符合预期。

Xcode 构建阶段应按 Copy Bundle Resources、NSH 脚本、Compile Sources 排列，防止宿主翻译覆盖生成文件。托管 Android 安装前使用 SDK Build Tools 中的 aapt2 核对 APK 内的应用标识、版本和构建号。
