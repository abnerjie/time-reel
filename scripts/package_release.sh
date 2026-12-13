#!/usr/bin/env bash
# 打一个可以「直接发给别人」的 Windows 便携包（不含任何个人数据）
#
# 用法：scripts/package_release.sh [版本号]
# 产物：~/Share/TimeReel-v<版本>-win64/ 与同名 .zip
#
# 说明：
# - 只从 发布-Windows/ 复制 exe、WebView2Loader.dll、models/ 三样。
# - 用户数据（数据库/缩略图/人脸/向量）都在 Windows 的 %APPDATA%\com.timereel.app，
#   从来不在这个目录里；本脚本会再校验一遍，发现 .db/.jpg/face 就中止。
set -euo pipefail

VER="${1:-0.1.0}"
SRC="$(cd "$(dirname "$0")/.." && pwd)/发布-Windows"
OUT="$HOME/Share/TimeReel-v${VER}-win64"

[ -f "$SRC/time-reel.exe" ] || { echo "缺少 $SRC/time-reel.exe，先构建"; exit 1; }
[ -d "$SRC/models" ] || { echo "缺少 $SRC/models（语义模型）"; exit 1; }

rm -rf "$OUT"
mkdir -p "$OUT"
cp "$SRC/time-reel.exe" "$SRC/WebView2Loader.dll" "$OUT/"
cp -r "$SRC/models" "$OUT/models"

# 面向使用者的说明与许可（模板放在 docs/dist/ 下）
DIST_DOCS="$(cd "$(dirname "$0")/.." && pwd)/docs/dist"
[ -f "$DIST_DOCS/使用说明.txt" ] && cp "$DIST_DOCS/使用说明.txt" "$OUT/"
[ -f "$DIST_DOCS/第三方许可与说明.txt" ] && cp "$DIST_DOCS/第三方许可与说明.txt" "$OUT/"

# 干净度自检：不允许出现用户数据
if find "$OUT" -type f \( -name '*.db' -o -name '*.db-wal' -o -name '*.jpg' -o -iname '*face*' \) | grep -q .; then
  echo "❌ 发现疑似用户数据文件，已中止"; find "$OUT" -type f \( -name '*.db' -o -name '*.jpg' \); exit 1
fi
if grep -rIl -E '楠植|D:\\照片' "$OUT" --include='*.txt' 2>/dev/null | grep -q .; then
  echo "❌ 说明文档里残留个人路径/姓名，已中止"; exit 1
fi

( cd "$OUT" && sha256sum time-reel.exe WebView2Loader.dll models/*.onnx > SHA256SUMS.txt )

ZIP="$HOME/Share/TimeReel-v${VER}-win64.zip"
rm -f "$ZIP"
( cd "$HOME/Share" && zip -r -q "$ZIP" "TimeReel-v${VER}-win64" )

echo "✅ 已生成："
echo "   目录：$OUT"
echo "   压缩包：$ZIP ($(du -h "$ZIP" | cut -f1))"
sha256sum "$ZIP"
