#!/usr/bin/env bash
# 在 macOS 上打包 RustCSV.app（Apple 芯片 + Intel 通用版），输出 .dmg 和 .zip 到 target/macos/。
# 用法：bash scripts/bundle_macos.sh            # 通用版（两种芯片）
#       ARCHS=native bash scripts/bundle_macos.sh  # 只编当前机器的芯片，更快
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
OUT=target/macos
APP="$OUT/RustCSV.app"

# Metal 着色器默认在编译期预编译，需要完整 Xcode 的 metal 编译器；
# 只装了「命令行工具」时退回为运行时编译（首次启动多几十毫秒，功能相同）。
FEATURES=()
# 实际编一段着色器来探测（新版 Xcode 里 metal 命令可能存在，但工具链要另外下载）
PROBE=$(mktemp -d)
echo 'kernel void k() {}' > "$PROBE/p.metal"
if ! xcrun -sdk macosx metal -c "$PROBE/p.metal" -o "$PROBE/p.air" >/dev/null 2>&1; then
    echo "⚠️  未找到 Xcode 的 metal 编译器，改用运行时编译着色器"
    FEATURES=(--features runtime-shaders)
fi
rm -rf "$PROBE"

if [ "${ARCHS:-universal}" = "native" ]; then
    cargo build --release ${FEATURES[@]+"${FEATURES[@]}"}
    BINS=(target/release/RustCSV)
    SUFFIX="$(uname -m)"
else
    rustup target add aarch64-apple-darwin x86_64-apple-darwin
    cargo build --release --target aarch64-apple-darwin ${FEATURES[@]+"${FEATURES[@]}"}
    cargo build --release --target x86_64-apple-darwin ${FEATURES[@]+"${FEATURES[@]}"}
    BINS=(target/aarch64-apple-darwin/release/RustCSV target/x86_64-apple-darwin/release/RustCSV)
    SUFFIX="universal"
fi

# 防呆：GPUI 的 macOS 后端必须带 font-kit 才能渲染文字，否则界面只有图标没有任何文字
if ! cargo tree --target aarch64-apple-darwin -e features -i zed-font-kit >/dev/null 2>&1; then
    echo "❌ 未启用 gpui_platform 的 font-kit 特性，macOS 版将不显示文字（见 Cargo.toml）"; exit 1
fi

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
lipo -create -output "$APP/Contents/MacOS/RustCSV" "${BINS[@]}"
cp assets/icon.icns "$APP/Contents/Resources/icon.icns"
sed "s/__VERSION__/$VERSION/g" assets/macos/Info.plist > "$APP/Contents/Info.plist"

# 临时签名（ad-hoc）：Apple 芯片要求可执行文件至少有签名；没有开发者证书时用 "-"
codesign --force --deep --sign "${SIGN_IDENTITY:--}" "$APP"

NAME="RustCSV-$VERSION-macos-$SUFFIX"
rm -f "$OUT/$NAME.zip" "$OUT/$NAME.dmg"
(cd "$OUT" && ditto -c -k --keepParent RustCSV.app "$NAME.zip")
# DMG 里附一个「应用程序」快捷方式，打开后拖进去即可安装
STAGE="$OUT/dmg"
rm -rf "$STAGE" && mkdir -p "$STAGE"
cp -R "$APP" "$STAGE/" && ln -s /Applications "$STAGE/Applications"
# hdiutil 在 CI 上偶尔报 "Resource busy"，重试几次
for i in 1 2 3 4 5; do
    if hdiutil create -volname RustCSV -srcfolder "$STAGE" -ov -format UDZO "$OUT/$NAME.dmg" >/dev/null; then break; fi
    echo "hdiutil 失败，重试 $i…"; sleep 5
done
[ -f "$OUT/$NAME.dmg" ] || { echo "❌ DMG 生成失败"; exit 1; }
rm -rf "$STAGE"

echo "✅ $APP"
echo "✅ $OUT/$NAME.dmg"
echo "✅ $OUT/$NAME.zip"