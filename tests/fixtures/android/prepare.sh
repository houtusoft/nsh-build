#!/bin/sh
# 用法：sh tests/fixtures/android/prepare.sh <测试应用根目录>，将输出的 android.json 合并到 nsh.json。
set -eu
sdk=${ANDROID_HOME:-${ANDROID_SDK_ROOT:?缺少 Android SDK}}
src=$(cd "$(dirname "$0")" && pwd)
app=${1:?需要指定测试应用根目录}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
libs="$app/原生 输入"
mkdir -p "$libs" "$work/classes" "$work/aar/res/values" "$work/dex"
javac --release 8 -d "$work/classes" "$src/Api.java" "$src/Indep.java"
jar cf "$libs/api.jar" -C "$work/classes" probe/Api.class
"$sdk/build-tools/36.0.0/d8" --min-api 26 --output "$work/dex" "$work/classes/probe/Indep.class"
cp "$work/dex/classes.dex" "$libs/independent.dex"
javac --release 8 -classpath "$sdk/platforms/android-36/android.jar:$libs/api.jar" -d "$work/classes" "$src/Probe.java"
jar cf "$work/aar/classes.jar" -C "$work/classes" probe/Probe.class
cat > "$work/aar/AndroidManifest.xml" <<'XML'
<manifest xmlns:android="http://schemas.android.com/apk/res/android" package="probe.aar">
    <application>
        <provider android:name="probe.Probe" android:authorities="${applicationId}.${PROBE}" android:exported="false" />
    </application>
</manifest>
XML
echo '<resources><string name="metadata_probe">aar</string></resources>' > "$work/aar/res/values/strings.xml"
echo 'int string metadata_probe 0x0' > "$work/aar/R.txt"
cat > "$work/probe.c" <<'C'
#include <jni.h>
JNIEXPORT jstring JNICALL Java_probe_Probe_suffix(JNIEnv *env, jclass cls) {
    return (*env)->NewStringUTF(env, "jni");
}
C
for spec in arm64-v8a:aarch64-linux-android armeabi-v7a:armv7a-linux-androideabi x86_64:x86_64-linux-android; do
    jni="$work/aar/jni/${spec%:*}"
    mkdir -p "$jni"
    "$sdk"/ndk/27.0.12077973/toolchains/llvm/prebuilt/*/bin/"${spec#*:}26-clang" -shared -fPIC -Wl,-z,max-page-size=16384 "$work/probe.c" -o "$jni/libmetadata_probe.so"
done
jar cf "$libs/probe.aar" -C "$work/aar" .
cat > "$libs/android.json" <<'JSON'
{
  "android": {
    "libraries": ["原生 输入/api.jar", "原生 输入/probe.aar", "原生 输入/independent.dex"],
    "permissions": ["ACCESS_NETWORK_STATE"],
    "queries": ["<package android:name=\"org.example.probe\"/>"],
    "application": ["<meta-data android:name=\"probe.source\" android:value=\"${applicationId}.${PROBE}\"/>"],
    "manifestPlaceholders": {"PROBE":"metadata"}
  }
}
JSON
