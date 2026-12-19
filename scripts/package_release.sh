#!/usr/bin/env bash
# 打一个可以「直接发给别人」的 Windows 便携包（不含任何个人数据）
#
# 用法：
#   scripts/package_release.sh [版本号]
#   scripts/package_release.sh --check-only <目录>   # 仅运行干净度自检（便于自动化测试）
#
# 产物：~/Share/TimeReel-v<版本>-win64/ 与同名 .zip
#
# 说明：
# - 只从 发布-Windows/ 复制 time-reel.exe、WebView2Loader.dll、models/ 三样，绝不复制 data/。
# - 在输出目录写入空文件 portable.flag，对方解压到本地磁盘双击即自动启用便携模式（数据写到同级 data\）。
# - 干净度自检覆盖：data/、thumbs/、*.db、*.db-wal、*.db-shm、*.jpg、*face*、portable.flag，以及说明文档个人路径。
set -euo pipefail

verify_release_dir() {
  local target="$1"

  # 1. 禁止出现 data/ 或 thumbs/ 目录（及其下任何文件）
  if [ -e "$target/data" ] || find "$target" \( -iname 'data' -o -iname 'thumbs' \) | grep -q .; then
    echo "❌ 发现禁止打包的 data/ 或 thumbs/ 路径，已中止："
    find "$target" \( -iname 'data' -o -iname 'thumbs' \)
    return 1
  fi

  # 2. 禁止出现用户数据库/缩略图/人脸缓存等文件
  if find "$target" -type f \( -iname '*.db' -o -iname '*.db-wal' -o -iname '*.db-shm' -o -iname '*.jpg' -o -iname '*face*' \) | grep -q .; then
    echo "❌ 发现疑似用户数据文件，已中止："
    find "$target" -type f \( -iname '*.db' -o -iname '*.db-wal' -o -iname '*.db-shm' -o -iname '*.jpg' -o -iname '*face*' \)
    return 1
  fi

  # 3. 便携模式标记文件必须存在且为空文件
  if [ ! -f "$target/portable.flag" ] || [ -s "$target/portable.flag" ]; then
    echo "❌ 缺少空便携标记文件 portable.flag（或文件内容非空），已中止"
    return 1
  fi

  # 4. 禁止说明文档残留个人路径/姓名
  if grep -rIl -E '/home/|C:\\Users\\' "$target" --include='*.txt' 2>/dev/null | grep -q .; then
    echo "❌ 说明文档里残留个人路径，已中止"
    grep -rIl -E '/home/|C:\\Users\\' "$target" --include='*.txt' 2>/dev/null || true
    return 1
  fi

  return 0
}

if [ "${1:-}" = "--check-only" ]; then
  [ -n "${2:-}" ] || { echo "用法：$0 --check-only <待检查目录>"; exit 1; }
  verify_release_dir "$2"
  echo "✅ 干净度自检通过：$2"
  exit 0
fi

VER="${1:-0.1.0}"
ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
SRC="$ROOT_DIR/发布-Windows"
OUT="$HOME/Share/TimeReel-v${VER}-win64"

[ -f "$SRC/time-reel.exe" ] || { echo "缺少 $SRC/time-reel.exe，先构建"; exit 1; }
[ -d "$SRC/models" ] || { echo "缺少 $SRC/models（语义模型）"; exit 1; }

if [ -e "$SRC/data" ]; then
  echo "ℹ️  检测到源目录存在 $SRC/data，打包时将严格排除，不复制任何个人数据。"
fi

rm -rf "$OUT"
mkdir -p "$OUT"
cp "$SRC/time-reel.exe" "$SRC/WebView2Loader.dll" "$OUT/"

# 仅复制离线语义模型目录，并显式排除任何 data/ 或 thumbs/
mkdir -p "$OUT/models"
if command -v rsync >/dev/null 2>&1; then
  rsync -a --exclude='/data' --exclude='data/' --exclude='thumbs/' --exclude='*.db' --exclude='*.db-wal' --exclude='*.db-shm' "$SRC/models/" "$OUT/models/"
else
  cp -r "$SRC/models/." "$OUT/models/"
  rm -rf "$OUT/models/data" "$OUT/models/thumbs"
fi

# 写入空标记文件 portable.flag（让收到的包默认即以便携模式运行，数据落盘到同级 data\）
: > "$OUT/portable.flag"

# 面向使用者的说明与许可（模板放在 docs/dist/ 下）
DIST_DOCS="$ROOT_DIR/docs/dist"
[ -f "$DIST_DOCS/使用说明.txt" ] && cp "$DIST_DOCS/使用说明.txt" "$OUT/"
[ -f "$DIST_DOCS/第三方许可与说明.txt" ] && cp "$DIST_DOCS/第三方许可与说明.txt" "$OUT/"

# 打包前强制干净度自检
verify_release_dir "$OUT"

( cd "$OUT" && sha256sum time-reel.exe WebView2Loader.dll models/*.onnx > SHA256SUMS.txt )

ZIP="$HOME/Share/TimeReel-v${VER}-win64.zip"
rm -f "$ZIP"
( cd "$HOME/Share" && zip -r -q "$ZIP" "TimeReel-v${VER}-win64" -x '*/data' '*/data/*' '*/thumbs' '*/thumbs/*' )

echo "✅ 已生成："
echo "   目录：$OUT"
echo "   压缩包：$ZIP ($(du -h "$ZIP" | cut -f1))"
sha256sum "$ZIP"
