#!/usr/bin/env bash
# 本机开发包：不下载依赖、不修改系统安全策略、不删除已有应用。
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
NATIVE="$ROOT/apps/desktop/macos"
APP="$ROOT/target/macos-local/QuotaNest.app"
EXT="$APP/Contents/PlugIns/QuotaNestWidget.appex"
DERIVED="$ROOT/target/widget-xcode"
if [[ "$(uname -s)" != Darwin ]]; then
  echo '此脚本只在 macOS 上运行。' >&2
  exit 1
fi
ARCH="$(uname -m)"
# 构建号三段分别为 2020 年以来天数、小时、分钟；主程序与扩展共用。
VERSION="$(plutil -extract version raw "$ROOT/apps/desktop/src-tauri/tauri.conf.json")"
BUILD_NUMBER="${QUOTANEST_BUILD_NUMBER:-$(python3 -c 'from datetime import datetime; n=datetime.now(); print(f"{(n-datetime(2020,1,1)).days}.{n.hour}.{n.minute}")')}"
export PATH="$HOME/.cargo/bin:$PATH"
cd "$ROOT/apps/desktop"
pnpm build
cd "$ROOT"
cargo build -p quotanest-desktop --features tauri/custom-protocol
xcodebuild -quiet -project "$NATIVE/QuotaNestWidget.xcodeproj" -scheme QuotaNestWidget \
  -configuration Release -destination 'generic/platform=macOS' -derivedDataPath "$DERIVED" \
  CODE_SIGNING_ALLOWED=NO ARCHS="$ARCH" ONLY_ACTIVE_ARCH=YES \
  MARKETING_VERSION="$VERSION" CURRENT_PROJECT_VERSION="$BUILD_NUMBER" build
# 保留旧构建资源，再建立干净目录，避免旧 .zip 混入新的应用安装包。
if [[ -d "$APP/Contents/Resources/plugins" ]]; then
  PLUGIN_BACKUP="$(mktemp -d "$ROOT/target/macos-plugin-resources.XXXXXX")"
  mv "$APP/Contents/Resources/plugins" "$PLUGIN_BACKUP/plugins"
fi
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources/plugins" "$APP/Contents/PlugIns"
for plugin in pomodoro calendar usage system notch skill-usage; do
  ditto --norsrc --noextattr "$ROOT/target/plugin-packages/$plugin.qn" "$APP/Contents/Resources/plugins/$plugin.qn"
done
ditto --norsrc --noextattr "$ROOT/target/debug/quotanest-desktop" "$APP/Contents/MacOS/quotanest-desktop"
ditto --norsrc --noextattr "$ROOT/apps/desktop/src-tauri/icons/icon.icns" "$APP/Contents/Resources/icon.icns"
# Xcode 的 app-extension 目标使用 NSExtensionMain，不能用普通 swiftc 可执行文件替代。
ditto --norsrc --noextattr "$DERIVED/Build/Products/Release/QuotaNestWidget.appex" "$EXT"
cat > "$APP/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleIdentifier</key><string>dev.quotanest.desktop</string>
  <key>CFBundleName</key><string>QuotaNest</string>
  <key>CFBundleDisplayName</key><string>QuotaNest</string>
  <key>CFBundleExecutable</key><string>quotanest-desktop</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleVersion</key><string>1</string>
  <key>CFBundleShortVersionString</key><string>0.1.0</string>
  <key>CFBundleIconFile</key><string>icon.icns</string>
  <key>LSMinimumSystemVersion</key><string>14.0</string>
  <key>NSCalendarsFullAccessUsageDescription</key><string>在弹窗日历中显示您的 macOS 日程；应用只读取日程，不修改或上传日历内容。</string>
  <key>LSUIElement</key><true/>
  <key>CFBundleURLTypes</key><array><dict><key>CFBundleURLName</key><string>dev.quotanest.desktop.widget-settings</string><key>CFBundleURLSchemes</key><array><string>quotanest</string></array></dict></array>
  <key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
plutil -replace CFBundleShortVersionString -string "$VERSION" "$APP/Contents/Info.plist"
plutil -replace CFBundleVersion -string "$BUILD_NUMBER" "$APP/Contents/Info.plist"
codesign --force --sign - --entitlements "$NATIVE/Widget.entitlements" "$EXT"
codesign --force --sign - "$APP"
codesign --verify --deep --strict "$APP"
echo "已生成临时签名应用：$APP"
echo "主程序与扩展版本：$VERSION ($BUILD_NUMBER)"
echo '运行 python3 tools/install-macos-widget.py 安装到 ~/Applications，再在桌面「编辑小组件」中添加额度、今日 Token 或用量明细。'
