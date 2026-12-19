#!/bin/sh
# 用法：sh tests/fixtures/android/verify.sh "$PWD/target/debug/nsh-build" <新目录>
# 只替代 NSH 描述生成器。使用真实 Cargo、NDK、Gradle、AGP 及独立的临时 Debug 签名，不安装。
set -eu
src=$(cd "$(dirname "$0")" && pwd -P)
export NSH_BUILD_BIN="$1"
mkdir "$2"
cd "$2"
root=$(pwd -P)
export ANDROID_USER_HOME="$root/android-home" CARGO_NET_OFFLINE=true CARGO_BUILD_JOBS=2 RUSTUP_TOOLCHAIN=nightly
unset ANDROID_PREFS_ROOT ANDROID_SDK_HOME NSH_ANDROID_KEYSTORE NSH_ANDROID_STORE_PASSWORD NSH_ANDROID_KEY_PASSWORD NSH_ANDROID_KEY_ALIAS
export ANDROID_HOME=${ANDROID_HOME:-${ANDROID_SDK_ROOT:?缺少 Android SDK}}
export PATH="$root/bin:$PATH"
mkdir -p bin "$ANDROID_USER_HOME" .nsh/rust-describe/rust-android backend/java/com/longbridge/nsh
sh "$src/prepare.sh" "$root"
cat > bin/nsh <<'CMD'
#!/bin/sh
set -eu
case "$1" in
    --version) echo 'nsh 0.10.1 (fixture)' ;;
    build) mkdir -p "$3"; echo '{}' >"$3/app.json" ;;
    *) exit 1 ;;
esac
CMD
chmod +x bin/nsh
cat >nsh.json <<'JSON'
{"name":"NshAndroidProof","version":"1.0.0","build":7,"id":"org.example.androidprobe","root":"App","rust":"backend",
"android":{"manifestPlaceholders":{"PROBE":"metadata"},"permissions":["ACCESS_NETWORK_STATE"]}}
JSON
cat >backend/Cargo.toml <<'TOML'
[package]
name="nsh-platform-android"
version="1.0.0"
edition="2024"
[workspace]
[lib]
path="lib.rs"
[features]
probe=[]
[package.metadata.nsh.features.probe.android]
libraries=["../原生 输入/api.jar","../原生 输入/probe.aar","../原生 输入/independent.dex"]
queries=['<package android:name="org.example.probe"/>']
application=['<meta-data android:name="probe.source" android:value="${applicationId}.${PROBE}"/>']
TOML
echo 'pub struct Android;' >backend/lib.rs
echo 'package com.longbridge.nsh; public class AppActivity extends android.app.Activity {}' >backend/java/com/longbridge/nsh/AppActivity.java
echo 'package com.longbridge.nsh; public class FilesProvider extends android.content.ContentProvider { public boolean onCreate(){return true;} public android.database.Cursor query(android.net.Uri u,String[] p,String s,String[] a,String sort){return null;} public String getType(android.net.Uri u){return null;} public android.net.Uri insert(android.net.Uri u,android.content.ContentValues v){return null;} public int delete(android.net.Uri u,String s,String[] a){return 0;} public int update(android.net.Uri u,android.content.ContentValues v,String s,String[] a){return 0;} }' >backend/java/com/longbridge/nsh/FilesProvider.java
runner=.nsh/rust-describe/rust-android
cat >"$runner/Cargo.toml" <<TOML
[package]
name="fixture"
version="1.0.0"
edition="2024"
[workspace]
[lib]
path="lib.rs"
[dependencies]
nsh-platform-android={path='$root/backend',features=['probe']}
TOML
cat >"$runner/lib.rs" <<'RS'
mod nsh {
    macro_rules! main { ($($token:tt)*) => { #[unsafe(no_mangle)] pub extern "C" fn proof() {} } }
    pub(crate) use main;
}
nsh::main!(root()
    .app_id("initial")
    .app_info_json("{}")
);
RS
echo 'fn main(){}' > "$runner/build.rs"
cargo generate-lockfile --offline --manifest-path "$runner/Cargo.toml"
cp "$runner/Cargo.lock" .nsh/rust-describe/Cargo.lock
"$NSH_BUILD_BIN" --project-root "$root" init android
gradle_build() {
    (cd platform/android && ./gradlew --offline --max-workers 2 -Pnsh.devAbi=arm64-v8a "$@")
}
cat > resolve.gradle <<'G'
gradle.projectsEvaluated {
    gradle.rootProject.project(':app').tasks.register('resolveNshClasspath') {
        doLast {
            def files = project.configurations.debugRuntimeClasspath.files.collect { it.name }
            assert files.contains('api.jar') && files.contains('probe.aar') && !files.contains('independent.dex')
        }
    }
}
G
gradle_build -I "$root/resolve.gradle" :app:resolveNshClasspath
test ! -d target/aarch64-linux-android
gradle_build :app:assembleDebug :app:bundleRelease
apk=platform/android/app/build/outputs/apk/debug/app-debug.apk
aab=platform/android/app/build/outputs/bundle/release/app-release.aab
aapt="$ANDROID_HOME/build-tools/36.0.0/aapt2"
"$aapt" dump resources "$apk" | grep metadata_probe
"$aapt" dump xmltree "$apk" --file AndroidManifest.xml > manifest.txt
for expected in org.example.androidprobe.nshdebug.metadata org.example.probe probe.Probe com.longbridge.nsh.AppActivity com.longbridge.nsh.FilesProvider android.permission.ACCESS_NETWORK_STATE; do
    grep -F "$expected" manifest.txt
done
python3 - "$apk" "$aab" <<'PY'
from pathlib import Path
import sys,zipfile
for path in sys.argv[1:]:
    aab=path.endswith(".aab")
    with zipfile.ZipFile(path) as archive:
        dex=[archive.read(n) for n in archive.namelist() if n.endswith(".dex")]
        assert Path("原生 输入/independent.dex").read_bytes() in dex
        for name in [b"Lprobe/Api;",b"Lprobe/Probe;"]:
            assert any(name in chunk for chunk in dex)
        for abi in (["arm64-v8a","x86_64","armeabi-v7a"] if aab else ["arm64-v8a"]):
            for lib in ["libmetadata_probe.so","libnsh.so"]:
                assert archive.read(("base/" if aab else "")+"lib/"+abi+"/"+lib).startswith(b"\x7fELF")
        if aab:
            assert b"org.example.androidprobe.metadata" in archive.read("base/manifest/AndroidManifest.xml")
            assert b"metadata_probe" in archive.read("base/resources.pb")
PY
cp "$apk" with-probe.apk
sed "s/features=\['probe'\]/features=[]/" "$runner/Cargo.toml" > new.toml
mv new.toml "$runner/Cargo.toml"
gradle_build :app:assembleDebug
python3 - "$apk" <<'PY'
import sys,zipfile
with zipfile.ZipFile(sys.argv[1]) as apk:
    assert not any("libmetadata_probe" in n for n in apk.namelist())
    for name in apk.namelist():
        if name.endswith(".dex"):
            assert b"Lprobe/" not in apk.read(name)
PY
echo 'Android APK、AAB 及关闭 feature 后的增量构建检查通过'
