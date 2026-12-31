#!/usr/bin/env bash
# 构建并组装 macOS .app / .zip / .dmg 发布包。
#
# 用法：
#   scripts/package_macos.sh                         # 当前宿主架构完整构建并打包
#   scripts/package_macos.sh --arch arm64            # 指定 arm64 或 x86_64
#   scripts/package_macos.sh --skip-build            # 复用已有二进制，只装配 bundle
#   scripts/package_macos.sh --no-dmg               # 跳过 .dmg
#   scripts/package_macos.sh --no-go2rtc             # 不下载/打包 go2rtc 画面源
#   RELEASE_VERSION=0.5.1 scripts/package_macos.sh   # CI 可覆盖产物版本名
#   CODESIGN_IDENTITY="Developer ID Application: ..." scripts/package_macos.sh
#
# 未设置 CODESIGN_IDENTITY 时使用 ad-hoc 签名（codesign -）。GitHub Actions 产物未公证，
# 首次打开可能需要右键「打开」或 xattr -dr com.apple.quarantine。
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DIST_DIR="$ROOT_DIR/dist"
TARGET_MANIFEST="$ROOT_DIR/src-gpui/Cargo.toml"
APP_NAME="MiHomeDevice.app"
APP_DIR="$DIST_DIR/$APP_NAME"
BINARY_NAME="mihome-gpui"
ICON_NAME="AppIcon"
ICON_SRC="$ROOT_DIR/icons/128x128@2x.png"
ICON_FALLBACK="$ROOT_DIR/assets/brand/mi-logo.png"
GO2RTC_VERSION_FILE="$ROOT_DIR/assets/tools/go2rtc-VERSION.txt"
CARGO_TARGET_DIR_EFFECTIVE="${CARGO_TARGET_DIR:-$ROOT_DIR/target}"

HOST_ARCH="$(uname -m)"
ARCH="${ARCH:-$HOST_ARCH}"
SKIP_BUILD=0
NO_ZIP=0
NO_DMG=0
NO_GO2RTC=0
BIN_PATH="${BIN_PATH:-}"

cleanup_dirs=()
cleanup() {
    if [[ ${#cleanup_dirs[@]} -gt 0 ]]; then
        for d in "${cleanup_dirs[@]}"; do
            [[ -n "$d" ]] && rm -rf "$d"
        done
    fi
}
trap cleanup EXIT

while [[ $# -gt 0 ]]; do
    case "$1" in
        --arch)
            [[ $# -ge 2 ]] || { echo "错误：--arch 需要参数（arm64 或 x86_64）" >&2; exit 2; }
            ARCH="$2"; shift 2 ;;
        --arch=*) ARCH="${1#*=}"; shift ;;
        --skip-build) SKIP_BUILD=1; shift ;;
        --no-zip) NO_ZIP=1; shift ;;
        --no-dmg) NO_DMG=1; shift ;;
        --no-go2rtc) NO_GO2RTC=1; shift ;;
        -h|--help) sed -n '2,16p' "$0"; exit 0 ;;
        *) echo "错误：未知参数 $1" >&2; exit 2 ;;
    esac
done

case "$ARCH" in
    arm64|aarch64) ARCH="arm64"; TARGET_TRIPLE="aarch64-apple-darwin" ;;
    x86_64|amd64) ARCH="x86_64"; TARGET_TRIPLE="x86_64-apple-darwin" ;;
    *) echo "错误：不支持的 macOS 架构 '$ARCH'（仅支持 arm64 或 x86_64）" >&2; exit 2 ;;
esac
case "$HOST_ARCH" in
    aarch64) HOST_ARCH="arm64" ;;
esac

VERSION="$(sed -n 's/^version = "\([^"]*\)"$/\1/p' "$ROOT_DIR/Cargo.toml" | head -1)"
[[ -n "$VERSION" ]] || { echo "错误：无法从 Cargo.toml 读取版本号" >&2; exit 1; }
PACKAGE_VERSION="${RELEASE_VERSION:-$VERSION}"
if [[ ! "$PACKAGE_VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+([.-][0-9A-Za-z.-]+)?$ ]]; then
    echo "错误：无效的版本号格式: $PACKAGE_VERSION" >&2; exit 1
fi
GIT_REVISION="source"
if git -C "$ROOT_DIR" rev-parse --short=12 HEAD >/dev/null 2>&1; then
    GIT_REVISION="$(git -C "$ROOT_DIR" rev-parse --short=12 HEAD)"
fi
BUILD_ID="${MIHOME_BUILD_ID:-${PACKAGE_VERSION}+${GIT_REVISION}.$(date -u +%Y%m%d%H%M%S)}"

if [[ -z "$BIN_PATH" ]]; then
    if [[ "$ARCH" == "$HOST_ARCH" ]]; then
        BIN_PATH="$CARGO_TARGET_DIR_EFFECTIVE/release/$BINARY_NAME"
    else
        BIN_PATH="$CARGO_TARGET_DIR_EFFECTIVE/${TARGET_TRIPLE}/release/$BINARY_NAME"
    fi
fi

if [[ "$SKIP_BUILD" -eq 0 ]]; then
    echo "构建 macOS Release 二进制 (${TARGET_TRIPLE})..."
    if [[ "$ARCH" == "$HOST_ARCH" ]]; then
        MIHOME_BUILD_ID="$BUILD_ID" cargo build --release --manifest-path "$TARGET_MANIFEST"
    else
        MIHOME_BUILD_ID="$BUILD_ID" cargo build --release --target "$TARGET_TRIPLE" --manifest-path "$TARGET_MANIFEST"
    fi
fi

[[ -f "$BIN_PATH" ]] || { echo "错误：缺少可执行文件 $BIN_PATH" >&2; exit 1; }

echo "组装 $APP_DIR ..."
rm -rf "$APP_DIR"
mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources/assets/brand" "$APP_DIR/Contents/Resources/assets/tools"
cp "$BIN_PATH" "$APP_DIR/Contents/MacOS/$BINARY_NAME"
chmod +x "$APP_DIR/Contents/MacOS/$BINARY_NAME"

if [[ -d "$ROOT_DIR/assets/brand" ]]; then
    cp -R "$ROOT_DIR/assets/brand/." "$APP_DIR/Contents/Resources/assets/brand/"
fi
if [[ -f "$ROOT_DIR/assets/tools/go2rtc-LICENSE.txt" ]]; then
    cp "$ROOT_DIR/assets/tools/go2rtc-LICENSE.txt" "$APP_DIR/Contents/Resources/assets/tools/"
fi
if [[ -f "$ROOT_DIR/assets/tools/go2rtc-VERSION.txt" ]]; then
    cp "$ROOT_DIR/assets/tools/go2rtc-VERSION.txt" "$APP_DIR/Contents/Resources/assets/tools/"
fi

download_go2rtc() {
    if [[ "$NO_GO2RTC" -eq 1 ]]; then
        echo "跳过 go2rtc 下载"
        return 0
    fi
    local out="$APP_DIR/Contents/Resources/assets/tools/go2rtc"
    if [[ -f "$ROOT_DIR/assets/tools/go2rtc" ]]; then
        cp "$ROOT_DIR/assets/tools/go2rtc" "$out"
        chmod +x "$out"
        echo "使用本地 assets/tools/go2rtc"
        return 0
    fi
    local g2v=""
    if [[ -f "$GO2RTC_VERSION_FILE" ]]; then
        g2v="$(grep -Eo 'v[0-9]+\.[0-9]+\.[0-9]+' "$GO2RTC_VERSION_FILE" | head -1 || true)"
    fi
    if [[ -z "$g2v" ]]; then
        echo "警告：go2rtc-VERSION.txt 未找到版本号，跳过 go2rtc 下载" >&2
        return 0
    fi
    local asset="go2rtc_darwin_amd64.tar.gz"
    if [[ "$ARCH" == "arm64" ]]; then
        asset="go2rtc_darwin_arm64.tar.gz"
    fi
    local url="https://github.com/AlexxIT/go2rtc/releases/download/${g2v}/${asset}"
    local tmp
    tmp="$(mktemp -d)"
    cleanup_dirs+=("$tmp")
    echo "下载 go2rtc ${g2v} (${ARCH}) ..."
    if curl -fsSL --retry 3 --connect-timeout 20 "$url" -o "$tmp/go2rtc.tar.gz"; then
        tar -xzf "$tmp/go2rtc.tar.gz" -C "$tmp"
        local found
        found="$(find "$tmp" -type f -name 'go2rtc' | head -1 || true)"
        if [[ -z "$found" ]]; then
            found="$(find "$tmp" -type f -name 'go2rtc_darwin_*' | head -1 || true)"
        fi
        if [[ -n "$found" ]]; then
            cp "$found" "$out"
            chmod +x "$out"
            echo "go2rtc ready: $(stat -f%z "$out" 2>/dev/null || stat -c%s "$out") bytes"
        else
            echo "警告：go2rtc 压缩包内未找到 go2rtc 文件" >&2
        fi
    else
        echo "警告：go2rtc 下载失败，摄像头预览将提示缺少画面源" >&2
    fi
}
download_go2rtc || true

generate_icns_from_png() {
    local src_png="$1"
    local dst_icns="$2"
    if [[ ! -f "$src_png" ]] || ! command -v sips >/dev/null 2>&1 || ! command -v iconutil >/dev/null 2>&1; then
        return 1
    fi
    local work_dir
    work_dir="$(mktemp -d)"
    cleanup_dirs+=("$work_dir")
    local iconset_dir="$work_dir/${ICON_NAME}.iconset"
    mkdir -p "$iconset_dir"
    sips -z 16 16     "$src_png" --out "$iconset_dir/icon_16x16.png" >/dev/null 2>&1 \
        && sips -z 32 32     "$src_png" --out "$iconset_dir/icon_16x16@2x.png" >/dev/null 2>&1 \
        && sips -z 32 32     "$src_png" --out "$iconset_dir/icon_32x32.png" >/dev/null 2>&1 \
        && sips -z 64 64     "$src_png" --out "$iconset_dir/icon_32x32@2x.png" >/dev/null 2>&1 \
        && sips -z 128 128   "$src_png" --out "$iconset_dir/icon_128x128.png" >/dev/null 2>&1 \
        && sips -z 256 256   "$src_png" --out "$iconset_dir/icon_128x128@2x.png" >/dev/null 2>&1 \
        && sips -z 256 256   "$src_png" --out "$iconset_dir/icon_256x256.png" >/dev/null 2>&1 \
        && sips -z 512 512   "$src_png" --out "$iconset_dir/icon_256x256@2x.png" >/dev/null 2>&1 \
        && sips -z 512 512   "$src_png" --out "$iconset_dir/icon_512x512.png" >/dev/null 2>&1 \
        && sips -z 1024 1024 "$src_png" --out "$iconset_dir/icon_512x512@2x.png" >/dev/null 2>&1 \
        && iconutil -c icns "$iconset_dir" -o "$dst_icns" >/dev/null 2>&1
}

ICON_FILE_ENTRY=""
RESOURCES_DIR="$APP_DIR/Contents/Resources"
if [[ -f "$ICON_SRC" ]]; then
    if generate_icns_from_png "$ICON_SRC" "$RESOURCES_DIR/${ICON_NAME}.icns"; then
        ICON_FILE_ENTRY="$ICON_NAME"
    elif generate_icns_from_png "$ICON_FALLBACK" "$RESOURCES_DIR/${ICON_NAME}.icns"; then
        ICON_FILE_ENTRY="$ICON_NAME"
    else
        cp "$ICON_SRC" "$RESOURCES_DIR/AppIcon.png"
        ICON_FILE_ENTRY="AppIcon.png"
    fi
elif [[ -f "$ICON_FALLBACK" ]]; then
    cp "$ICON_FALLBACK" "$RESOURCES_DIR/AppIcon.png"
    ICON_FILE_ENTRY="AppIcon.png"
fi

ICON_FILE_PLIST=""
if [[ -n "$ICON_FILE_ENTRY" ]]; then
    ICON_FILE_PLIST="    <key>CFBundleIconFile</key>
    <string>${ICON_FILE_ENTRY}</string>
"
fi

cat > "$APP_DIR/Contents/Info.plist" <<PLIST_EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key>
    <string>com.qingkong9579.mihome-gpui</string>
    <key>CFBundleName</key>
    <string>MiHome Device</string>
    <key>CFBundleDisplayName</key>
    <string>米家设备</string>
    <key>CFBundleAllowMixedLocalizations</key>
    <true/>
    <key>CFBundleExecutable</key>
    <string>${BINARY_NAME}</string>
${ICON_FILE_PLIST}    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>${VERSION}</string>
    <key>CFBundleVersion</key>
    <string>${VERSION}</string>
    <key>LSMinimumSystemVersion</key>
    <string>13.0</string>
    <key>LSApplicationCategoryType</key>
    <string>public.app-category.utilities</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSSupportsAutomaticGraphicsSwitching</key>
    <true/>
    <key>NSBluetoothAlwaysUsageDescription</key>
    <string>米家设备需要访问蓝牙，用于识别和连接支持 BLE 的小米设备。</string>
    <key>NSLocalNetworkUsageDescription</key>
    <string>米家设备需要访问本地网络，用于连接同一局域网内的摄像头、充电站和其它米家设备。</string>
</dict>
</plist>
PLIST_EOF

mkdir -p "$RESOURCES_DIR/zh-Hans.lproj" "$RESOURCES_DIR/en.lproj"
cat > "$RESOURCES_DIR/zh-Hans.lproj/InfoPlist.strings" <<'STRINGS_EOF'
"CFBundleName" = "米家设备";
"CFBundleDisplayName" = "米家设备";
"NSBluetoothAlwaysUsageDescription" = "米家设备需要访问蓝牙，用于识别和连接支持 BLE 的小米设备。";
"NSLocalNetworkUsageDescription" = "米家设备需要访问本地网络，用于连接同一局域网内的摄像头、充电站和其它米家设备。";
STRINGS_EOF
cat > "$RESOURCES_DIR/en.lproj/InfoPlist.strings" <<'STRINGS_EOF'
"CFBundleName" = "MiHome Device";
"CFBundleDisplayName" = "MiHome Device";
"NSBluetoothAlwaysUsageDescription" = "MiHome Device uses Bluetooth to discover and connect to supported Xiaomi devices.";
"NSLocalNetworkUsageDescription" = "MiHome Device uses the local network to connect to cameras, charging stations and other Mi Home devices on the same LAN.";
STRINGS_EOF

if command -v codesign >/dev/null 2>&1; then
    SIGN_IDENTITY="${CODESIGN_IDENTITY:--}"
    echo "codesign identity=${SIGN_IDENTITY}"
    GO2RTC_PATH="$APP_DIR/Contents/Resources/assets/tools/go2rtc"
    if [[ -f "$GO2RTC_PATH" ]]; then
        codesign --force --sign "$SIGN_IDENTITY" "$GO2RTC_PATH"
    fi
    codesign --force --sign "$SIGN_IDENTITY" "$APP_DIR"
    codesign --verify --deep --strict "$APP_DIR"
else
    echo "警告：未找到 codesign，跳过代码签名" >&2
fi

RELEASE_NAME="mihome-gpui-${PACKAGE_VERSION}-macos-${ARCH}"
mkdir -p "$DIST_DIR"

if [[ "$NO_ZIP" -eq 0 ]]; then
    ZIP_PATH="$DIST_DIR/${RELEASE_NAME}.zip"
    rm -f "$ZIP_PATH" "$ZIP_PATH.sha256"
    ditto -c -k --keepParent "$APP_DIR" "$ZIP_PATH"
    (cd "$DIST_DIR" && shasum -a 256 "$(basename "$ZIP_PATH")" > "${RELEASE_NAME}.zip.sha256")
    echo "已生成 $ZIP_PATH"
fi

if [[ "$NO_DMG" -eq 0 ]] && command -v hdiutil >/dev/null 2>&1; then
    DMG_PATH="$DIST_DIR/${RELEASE_NAME}.dmg"
    rm -f "$DMG_PATH" "$DMG_PATH.sha256"
    STAGE_DIR="$(mktemp -d)"
    cleanup_dirs+=("$STAGE_DIR")
    ditto "$APP_DIR" "$STAGE_DIR/$APP_NAME"
    ln -s /Applications "$STAGE_DIR/Applications"
    hdiutil create -volname "米家设备" -srcfolder "$STAGE_DIR" -ov -format UDZO "$DMG_PATH" >/dev/null
    (cd "$DIST_DIR" && shasum -a 256 "$(basename "$DMG_PATH")" > "${RELEASE_NAME}.dmg.sha256")
    echo "已生成 $DMG_PATH"
fi

echo "版本 $PACKAGE_VERSION / 目标 $TARGET_TRIPLE / 产物目录 $DIST_DIR"
