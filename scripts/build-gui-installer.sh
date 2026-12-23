#!/usr/bin/env bash
# 组装 GUI 独立安装包:内嵌 daemon/cli release 资产到 resources → tauri build → 平台安装器
#
# 用法: scripts/build-gui-installer.sh [target-triple]
#   交叉构建传 triple(与 cargo --target 同款);也兼容 release.yml 的 TARGET 环境变量
#   (位置参数优先于环境变量,两者皆空时取 rustc host triple)
#
# 产物(按平台):
#   windows → target[/triple]/release/bundle/nsis/*-setup.exe
#   linux   → target[/triple]/release/bundle/{deb/*.deb,rpm/*.rpm}
#   mac     → target[/triple]/release/bundle/dmg/*.dmg
#             + bundle/macos/Planet Port_<ver>_<arch>.pkg
#             (Tauri 无 pkg target,由本脚本用 pkgbuild 从 .app 另打;postinstall 装 daemon)
#
# resources 布局(消费端 crates/gui/src-tauri/src/bootstrap.rs 与 src-tauri/packaging/ 钩子):
#   resources/<triple>/{planet-portd[, .exe], planet-port[, .exe][, wintun.dll], manifest.json}
#   manifest.json 精确格式 {"daemon":"X.Y.Z","cli":"X.Y.Z","target":"<triple>"}
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
# 锚定仓库根:cargo(靠 cwd 找 workspace)与 third_party/wintun 等相对路径都依赖调用目录,
# 跨目录绝对路径调用时若不切根,相对路径会落到错误位置
cd "$ROOT"
GUI="$ROOT/crates/gui"
HOST="$(rustc -vV | awk '/^host:/ {print $2}')"
TRIPLE="${1:-${TARGET:-}}"
[ -n "$TRIPLE" ] || TRIPLE="$HOST"
# 交叉构建(tauri --target / cargo --target)要求目标 triple 已安装;
# host 目标时 rustup 幂等空操作。LOCAL_BINS 与 release 资产两条路径都要过
rustup target add "$TRIPLE"

case "$TRIPLE" in *windows*) WIN_TARGET=1 ;; *) WIN_TARGET=0 ;; esac
RES="$GUI/src-tauri/resources/$TRIPLE"

# 0. 内嵌二进制来源:默认取各自最新稳定 release 资产(daemon/cli 独立发版
#    后,GUI 只内嵌已发布版本,永不内嵌未发布的本地构建,保证版本如实);
#    PLANET_LOCAL_BINS=1 时回退本地构建(开发调试/迁移期无 release 可拉)。
#    GUI 自身不依赖 zt-core(仅 planet-port-api);但 PLANET_LOCAL_BINS=1 会本地构建
#    daemon,须先跑 scripts/bootstrap.sh 拉取 ZT 核心源码。
REPO="planet-port/planet-port-desktop"

resolve_latest_tag() { # $1=tag前缀(如 planet-portd/v) $2=allow_prerelease(true/false)
  gh api "repos/${REPO}/releases?per_page=50" --jq \
    "[.[] | select(.tag_name | startswith(\"$1\"))] |
     (if \"$2\" == \"true\" then .[0] else ([.[] | select(.draft == false) | select(.prerelease == false)][0]) end) |
     .tag_name // empty"
}

latest_git_tag() { # $1=tag前缀 $2=allow_prerelease(true/false)
  local refs
  refs="$(gh api "repos/${REPO}/git/matching-refs/tags/$1" --paginate --jq '.[].ref')"
  [ "$2" = true ] || refs="$(printf '%s\n' "$refs" | grep -v -- '-beta\.')"
  printf '%s\n' "$refs" | sed 's|^refs/tags/||' | sort -V | tail -1
}

# 并发发版顺序保障:daemon/cli 与 gui 同批推 tag 时,若抢在对应 Release
# 发布前解析"最新 release",会嵌到上一版(daemon 与 gui 同时推 tag 的
# v0.8.0 即栽在此)。远端 git tag 比已发布 Release 新即有发版在途,
# 轮询等它落地再取资产(上限 30 分钟,超时红构建——宁可失败也不嵌错
# 版本;发版管线失败不会自愈,超时后须人工处理后重跑本 job)
await_latest_release() { # $1=tag前缀(如 planet-portd/v) $2=allow_prerelease(true/false)
  local prefix="$1" allow="$2" rel git_tag deadline
  deadline=$(( $(date +%s) + 1800 ))
  git_tag="$(latest_git_tag "$prefix" "$allow")"
  while :; do
    rel="$(resolve_latest_tag "$prefix" "$allow")"
    if [ -z "$git_tag" ] || [ "$git_tag" = "$rel" ]; then
      [ -n "$rel" ] || { echo "未找到 ${prefix} release" >&2; return 1; }
      echo "$rel"; return 0
    fi
    [ "$(date +%s)" -ge "$deadline" ] && { echo "等待 ${git_tag} Release 发布超时(30 分钟)" >&2; return 1; }
    echo "… ${git_tag} 已推 tag 未发布,等待 Release 落地" >&2
    sleep 60
  done
}

# 解 zip:Windows runner 的 Git Bash 没有 unzip,退到系统自带 bsdtar
# (System32\tar.exe 原生支持 zip;Git Bash 自带的 GNU tar 不支持,须写全路径)
extract_zip() { # $1=zip $2=dest
  if command -v unzip >/dev/null 2>&1; then unzip -oq "$1" -d "$2"
  else /c/Windows/System32/tar.exe -xf "$1" -C "$2"; fi
}

fetch_assets() { # $1=tag $2=triple $3=bin名(无扩展) → 解出二进制到 $RES。
  # find 定位不依赖归档内部布局(顶层目录有无均可)
  gh release download "$1" --repo "$REPO" \
    --pattern "planet-port*-${2}.tar.xz" --pattern "planet-port*-${2}.zip" \
    --dir "$RES.dl" --clobber
  # gh release download 只落盘不解包;pattern 可同时命中两种归档,须全部就地展开
  local archive
  for archive in "$RES.dl"/*.tar.xz "$RES.dl"/*.zip; do
    [ -e "$archive" ] || continue
    case "$archive" in
      *.tar.xz) tar -xJf "$archive" -C "$RES.dl" ;;
      *.zip) extract_zip "$archive" "$RES.dl" ;;
    esac
  done
  local bin
  # -type f 排除与二进制同名的顶层目录(否则 find 先命中目录,mv 会搬走整个目录);
  # -print -quit 取首个命中,避免管道 + pipefail 下 head 提前退出误伤
  bin="$(find "$RES.dl" -type f \( -name "$3" -o -name "$3.exe" \) -print -quit)"
  [ -n "$bin" ] || { echo "资产中未找到 $3（$1 $2）" >&2; exit 1; }
  mv "$bin" "$RES/"
  chmod +x "$RES/$3" "$RES/$3.exe" 2>/dev/null || true
  rm -rf "$RES.dl"
}

# resources 组装:目录整体重建,保证无上一轮残留(本地拷贝与 release 解包都落满目录)
rm -rf "$RES"
mkdir -p "$RES"
if [ "${PLANET_LOCAL_BINS:-}" = "1" ]; then
  if [ "$TRIPLE" = "$HOST" ]; then
    cargo build --release -p planet-port -p planet-portd --bins
    BIN="$ROOT/target/release"
  else
    cargo build --release -p planet-port -p planet-portd --bins --target "$TRIPLE"
    BIN="$ROOT/target/$TRIPLE/release"
  fi
  DAEMON_VER="$(awk '/^version = /{gsub(/"/, "", $3); print $3; exit}' "$ROOT/crates/daemon/Cargo.toml")"
  CLI_VER="$(awk '/^version = /{gsub(/"/, "", $3); print $3; exit}' "$ROOT/crates/cli/Cargo.toml")"
  [ -n "$DAEMON_VER" ] || { echo "无法提取 daemon 版本" >&2; exit 1; }
  [ -n "$CLI_VER" ] || { echo "无法提取 cli 版本" >&2; exit 1; }
  if [ "$WIN_TARGET" = 1 ]; then
    cp "$BIN/planet-portd.exe" "$BIN/planet-port.exe" "$RES/"
  else
    cp "$BIN/planet-portd" "$BIN/planet-port" "$RES/"
    chmod +x "$RES/planet-portd" "$RES/planet-port"
  fi
else
  command -v gh >/dev/null || { echo "缺 gh CLI(拉取 release 资产需登录态)" >&2; exit 1; }
  # 本次构建为 beta 发版(ref 带 -beta.)时放宽到最新含 prerelease,与
  # suite job 口径一致——首个稳定版发布前 beta 链路否则无资产可嵌;
  # 正式版与本地构建始终取最新稳定
  ALLOW=false
  case "${GITHUB_REF_NAME:-}" in *-beta.*) ALLOW=true ;; esac
  DAEMON_TAG="$(await_latest_release 'planet-portd/v' "$ALLOW")" \
    || { echo "未找到 planet-portd release,先发 daemon" >&2; exit 1; }
  CLI_TAG="$(await_latest_release 'planet-port/v' "$ALLOW")" \
    || { echo "未找到 planet-port release,先发 cli" >&2; exit 1; }
  fetch_assets "$DAEMON_TAG" "$TRIPLE" planet-portd
  fetch_assets "$CLI_TAG" "$TRIPLE" planet-port
  DAEMON_VER="${DAEMON_TAG#planet-portd/v}"
  CLI_VER="${CLI_TAG#planet-port/v}"
fi

# 2. 版本与平台杂项:manifest 记 daemon/cli 各自版本;wintun 随安装包分发
# GUI 自身版本:pkg 文件名与版本剥离用(发版时三源已由 release.sh 同步)
GUI_VER="$(awk '/^version = /{gsub(/"/, "", $3); print $3; exit}' "$ROOT/crates/gui/src-tauri/Cargo.toml")"
[ -n "$GUI_VER" ] || { echo "无法提取 gui 版本" >&2; exit 1; }

if [ "$WIN_TARGET" = 1 ]; then
  # wintun 随安装包分发(NSIS 落 resources,内嵌 CLI install 需同目录有它);SHA256 与 dist 管线同款口径,不符即中止
  cp "$ROOT/third_party/wintun/wintun.dll" "$RES/"
  want="e5da8447dc2c320edc0fc52fa01885c103de8c118481f683643cacc3220dafce"
  # SHA256 工具探测:macOS 无 sha256sum,优先 shasum,Linux/CI 用 sha256sum(与 bootstrap.sh 同款口径)
  SHA256_TOOL=(shasum -a 256)
  command -v shasum >/dev/null 2>&1 || SHA256_TOOL=(sha256sum)
  got="$("${SHA256_TOOL[@]}" "$RES/wintun.dll" | awk '{print $1}')"
  [ "$got" = "$want" ] || { echo "wintun.dll SHA256 不符(实际 ${got:0:16}…),拒绝组包" >&2; exit 1; }
else
  # bundle 资源拷贝后执行位不确定,安装走提权 exec,显式补 +x
  chmod +x "$RES/planet-portd" "$RES/planet-port"
fi
printf '{"daemon":"%s","cli":"%s","target":"%s"}\n' "$DAEMON_VER" "$CLI_VER" "$TRIPLE" > "$RES/manifest.json"

# 3. GUI 构建:按平台选 bundle 目标——win → nsis,linux → deb,rpm,mac → app+dmg。
#    mac 必须显式带 app:仅打 dmg 时 tauri 收尾会清理中间 .app,下方 pkgbuild
#    就没有 payload 可用。tauri 2 以 CLI 调用目录(crates/gui)为 beforeBuildCommand 的 cwd
case "$TRIPLE" in
  *windows*) BUNDLES=nsis ;;
  *linux*)   BUNDLES=deb,rpm ;;
  *)         BUNDLES=app,dmg ;;
esac
cd "$GUI"
pnpm install --frozen-lockfile
if [ "$TRIPLE" = "$HOST" ]; then
  pnpm tauri build --bundles "$BUNDLES"
  BUNDLE_DIR="$ROOT/target/release/bundle"
else
  # 交叉构建:GUI 与 daemon/cli 同 target,bundle 落 target/<triple>/release/bundle
  pnpm tauri build --target "$TRIPLE" --bundles "$BUNDLES"
  BUNDLE_DIR="$ROOT/target/$TRIPLE/release/bundle"
fi

# 4. macOS pkg:payload 为 tauri 产出的 .app(与 dmg 同一 .app,不维护两套),落
#    /Applications;postinstall 在 src-tauri/packaging/macos,以 root 跑内嵌 CLI install。
#    pkgbuild 是宿主工具,Intel 交叉构建同样适用。pkg 版本号只认 x.y.z,剥掉 -dev/-beta 段
case "$TRIPLE" in
  *apple-darwin*)
    APP="$BUNDLE_DIR/macos/Planet Port.app"
    [ -d "$APP" ] || { echo "未找到 $APP,dmg 构建未产出 .app" >&2; exit 1; }
    PKG_VER="$(printf '%s' "$GUI_VER" | sed -E 's/^([0-9]+(\.[0-9]+){0,2}).*/\1/')"
    PKG="$BUNDLE_DIR/macos/Planet Port_${GUI_VER}_${TRIPLE%%-*}.pkg"
    PKGROOT="$BUNDLE_DIR/macos/pkgroot"
    rm -rf "$PKGROOT"; mkdir -p "$PKGROOT"
    # ditto 保留 .app 内符号链接与元数据(cp -R 在部分宿主上会丢)
    ditto "$APP" "$PKGROOT/Planet Port.app"
    pkgbuild --root "$PKGROOT" --identifier com.planetport.desktop --version "$PKG_VER" \
      --install-location /Applications --scripts "$GUI/src-tauri/packaging/macos" "$PKG"
    rm -rf "$PKGROOT"
    ;;
esac

echo "installer build done: $TRIPLE daemon v$DAEMON_VER + cli v$CLI_VER"
