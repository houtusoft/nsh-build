#!/bin/sh
# 独立 Xcode 回归。只替代耗时的 NSH 描述步骤，Cargo、Clang、Xcode 及回调使用本机工具链。
# 使用一个新的工作目录；默认不安装，显式给出临时模拟器 UDID 时才检查运行结果。
set -eu
fixtures="$(cd "$(dirname "$0")" && pwd -P)"
build="$1"
mkdir "$2"
cd "$2"
root="$PWD"
mkdir -p bin .nsh/rust-describe/rust-ios 'Native 模块'
export CARGO_BUILD_JOBS=2 RUSTUP_TOOLCHAIN=nightly
cat >nsh.json <<'JSON'
{"name":"NshAppleProof","id":"org.nsh.appleproof","version":"1.0.0","build":7,"root":"App","rust":"Native 模块",
 "locales":["zh-Hans"],"ios":{"infoPlist":{"ProofNumbers":[3,1]}}}
JSON
cat >bin/nsh <<'SH'
#!/bin/sh
set -eu
case "$1" in
    --version) echo 'nsh 0.10.1 (fixture)' ;;
    build) mkdir -p "$3"; echo '{}' >"$3/app.json" ;;
    *) exit 1 ;;
esac
SH
cat >bin/callback <<'SH'
#!/bin/sh
set -eu
export PATH="$(dirname "$0"):$PATH" CARGO_BUILD_JOBS=2
exec "$(dirname "$0")/tool" "$@"
SH
chmod +x bin/callback bin/nsh
ln -s "$build" bin/tool
export PATH="$root/bin:$PATH"
cat >.nsh/rust-describe/rust-ios/Cargo.toml <<TOML
[workspace]
[package]
name="nsh-apple-proof"
version="0.1.0"
edition="2024"
[[bin]]
name="proof"
path="main.rs"
[dependencies]
native={path='$root/Native 模块'}
TOML
echo 'fn main() {}' >.nsh/rust-describe/rust-ios/build.rs
cat >.nsh/rust-describe/rust-ios/main.rs <<'RS'
mod nsh_ios_app {
    pub fn run_rust(_: native::App) { println!("nsh runner reached"); }
}
fn main(){
    let app = native::App
        .app_id("original")
        .app_info_json("{}")
        ;
    nsh_ios_app::run_rust(app);
}
RS
cat >'Native 模块/lib.rs' <<'RS'
pub struct App;
impl App {
    pub fn app_id(self, _: &str) -> Self { self }
    pub fn app_info_json(self, _: &str) -> Self { self }
}
RS
cat >base.toml <<'TOML'
[workspace]
[package]
name="native"
version="0.1.0"
edition="2024"
[lib]
path="lib.rs"
TOML
cp base.toml 'Native 模块/Cargo.toml'
cargo generate-lockfile --offline --manifest-path .nsh/rust-describe/rust-ios/Cargo.toml
cp .nsh/rust-describe/rust-ios/Cargo.lock .nsh/rust-describe/
"$build" --project-root "$root" init ios
cp platform/ios/App/main.swift base.swift
cp "$fixtures/main.swift" platform/ios/App/
echo 'nsh_mobile_start()' >>platform/ios/App/main.swift
printf '\nint nsh_probe_first(void);\nint nsh_probe_second(void);\n' >>platform/ios/App/Bridge.h

# 两组 -force_load 按声明顺序传给 Clang，覆盖带空格与中文的绝对路径。
compile_libs() {
    sdk="$1"
    triple=arm64-apple-ios15.0
    if [ "$sdk" = iphonesimulator ]; then triple="$triple-simulator"; fi
    for name in first second; do
        xcrun --sdk "$sdk" clang -target "$triple" -c "$fixtures/$name.c" -o "$name.o"
        xcrun ar -rcs "Native 模块/$name probe.a" "$name.o"
    done
    cat base.toml >'Native 模块/Cargo.toml'
    cat >>'Native 模块/Cargo.toml' <<TOML
[package.metadata.nsh.ios]
linkerArgs=["-ObjC","-force_load",'$root/Native 模块/first probe.a',"-force_load",'$root/Native 模块/second probe.a',"-ObjC"]
[package.metadata.nsh.ios.infoPlist]
ProofNumbers=[1,2]
NSCameraUsageDescription="Scan"
[package.metadata.nsh.ios.infoPlistStrings.zh-Hans]
NSCameraUsageDescription="扫码"
[package.metadata.nsh.ios.infoPlistStrings.de]
NSCameraUsageDescription="Scannen"
[package.metadata.nsh.ios.entitlements]
"com.example.ios-proof"=true
TOML
}
build_app(){
    cd platform/ios
    log="$root/$4.log"
    destination="$1"
    configuration="$2"
    signing="$3"
    shift 4
    if [ "$#" -eq 0 ]; then set -- build; fi
    xcodebuild -jobs 2 -project NshAppleProof.xcodeproj -scheme NshAppleProof \
        -destination "generic/platform=$destination" -configuration "$configuration" -derivedDataPath "$root/data" \
        ARCHS=arm64 CODE_SIGN_IDENTITY=- DEVELOPMENT_TEAM= CODE_SIGNING_ALLOWED="$signing" \
        "NSH_BUILD_BIN=$root/bin/callback" "$@" >"$log" 2>&1 || { tail -20 "$log"; exit 1; }
    cd "$root"
}
check_app(){
    app="$1"
    symbols="${2:-$app/NshAppleProof}"
    plutil -extract NSCameraUsageDescription raw -o - "$app/Info.plist" | grep -x Scan
    plutil -extract ProofNumbers json -o - "$app/Info.plist" | grep -F '[3,1,2]'
    plutil -extract NSCameraUsageDescription raw -o - "$app/zh-Hans.lproj/InfoPlist.strings" | grep -x 扫码
    test ! -e "$app/de.lproj"
    xcrun nm "$symbols" | grep 'T _nsh_probe_first'
    xcrun nm "$symbols" | grep 'T _nsh_probe_second'
    xcrun nm "$symbols" | grep 'T _nsh_mobile_start'
}
compile_libs iphonesimulator
build_app 'iOS Simulator' Debug YES debug
check_app data/Build/Products/Debug-iphonesimulator/NshAppleProof.app
find data -name '*-Simulated.xcent' -exec plutil -p {} \; | grep 'com.example.ios-proof.*true'
if [ -n "${3:-}" ]; then
    xcrun simctl install "$3" "$app"
    installed="$(xcrun simctl get_app_container "$3" org.nsh.appleproof.nshdebug app)"
    xcrun otool -l "$installed/NshAppleProof" | grep 'sectname __entitlements'
    strings "$installed/NshAppleProof" | grep 'com.example.ios-proof'
    if ! timeout 60 xcrun simctl launch --console "$3" org.nsh.appleproof.nshdebug >launch.log 2>&1; then
        echo "模拟器启动失败或超过 60 秒，请检查 $root/launch.log" >&2
        exit 1
    fi
    grep 'nsh probes = 42' launch.log
    grep 'nsh runner reached' launch.log
fi
cp base.toml 'Native 模块/Cargo.toml'
cp base.swift platform/ios/App/main.swift
build_app 'iOS Simulator' Debug YES removed
test ! -e "$app/zh-Hans.lproj/InfoPlist.strings"
if plutil -p "$app/Info.plist" | grep NSCameraUsageDescription; then exit 1; fi
if find data -name '*-Simulated.xcent' -exec plutil -p {} \; | grep com.example.ios-proof; then exit 1; fi
if xcrun nm "$app/NshAppleProof" | grep _nsh_probe_; then exit 1; fi
test -z "$(find data -name link.rsp -size +0c)"
cp "$fixtures/main.swift" platform/ios/App/
echo 'nsh_mobile_start()' >>platform/ios/App/main.swift
compile_libs iphonesimulator
build_app 'iOS Simulator' Release NO release
check_app data/Build/Products/Release-iphonesimulator/NshAppleProof.app
compile_libs iphoneos
build_app iOS Release NO iphoneos
check_app data/Build/Products/Release-iphoneos/NshAppleProof.app

# Archive 默认剥除符号，按 UUID 配对归档内的 dSYM。
archive="$root/Unsigned.xcarchive"
build_app iOS Release NO archive -archivePath "$archive" archive
product="$archive/Products/Applications/NshAppleProof.app"
debug="$archive/dSYMs/NshAppleProof.app.dSYM/Contents/Resources/DWARF/NshAppleProof"
uuid="$(xcrun dwarfdump --uuid "$product/NshAppleProof" | awk '{print $2}')"
test -n "$uuid"
test "$uuid" = "$(xcrun dwarfdump --uuid "$debug" | awk '{print $2}')"
check_app "$product" "$debug"

# 宿主从任意目录通过 Copy Bundle Resources 提供同名翻译时，脚本也必须在签名前拒绝冲突。
compile_libs iphonesimulator
mkdir -p platform/ios/Resources/zh-Hans.lproj
echo '"NSCameraUsageDescription" = "Host-Only";' >platform/ios/Resources/zh-Hans.lproj/InfoPlist.strings
pbx=platform/ios/NshAppleProof.xcodeproj/project.pbxproj
sed -i '' '
/Begin PBXBuildFile section/a\
        CC0000000000000000000001 = {isa = PBXBuildFile; fileRef = CC0000000000000000000002; };
/Begin PBXFileReference section/a\
        CC0000000000000000000002 = {isa = PBXVariantGroup; children = (CC0000000000000000000003,); name = InfoPlist.strings; sourceTree = "<group>"; };\
        CC0000000000000000000003 = {isa = PBXFileReference; lastKnownFileType = text.plist.strings; name = "zh-Hans"; path = "Resources/zh-Hans.lproj/InfoPlist.strings"; sourceTree = SOURCE_ROOT; };
/Assets.xcassets in Resources \*\/,/a\
                CC0000000000000000000001,
' "$pbx"
if (build_app 'iOS Simulator' Debug YES collision) >collision.out 2>&1; then exit 1; fi
grep -F '宿主已提供 zh-Hans.lproj/InfoPlist.strings' collision.log
grep Host-Only platform/ios/Resources/zh-Hans.lproj/InfoPlist.strings
