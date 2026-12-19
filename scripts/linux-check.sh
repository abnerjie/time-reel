#!/usr/bin/env bash
# 在无 GTK -dev 的 Linux 上用本地 sysroot 编译/检查 Time Reel
# 用法: ./scripts/linux-check.sh [cargo 子命令...]   默认 cargo check
set -e
export PKG_CONFIG_SYSROOT_DIR="$HOME/sysroot"
export PKG_CONFIG_PATH="$HOME/sysroot/usr/lib/x86_64-linux-gnu/pkgconfig:$HOME/sysroot/usr/share/pkgconfig"
export RUSTFLAGS="-L native=$HOME/sysroot/usr/lib/x86_64-linux-gnu -C link-arg=-L$HOME/sysroot/usr/lib/x86_64-linux-gnu"
cd "$(dirname "$0")/../src-tauri"
if [ $# -eq 0 ]; then set -- check; fi
exec cargo "$@"
