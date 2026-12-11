#!/usr/bin/env bash
#
# update.sh — 拉取最新代码、在宿主机上编译、重建镜像并重启服务
#
# 把仓库强制同步到远端分支：丢弃本地对所有「已跟踪文件」的修改。
# 未跟踪的文件（.secret_key、blog.db、uploads/、target/ 等）不会被触碰。
#
# 为什么在宿主机上编译：本项目的服务器只有 8 核，拉 rust:1-bookworm（约 1.7GB）
# 在镜像里重编一遍要十几分钟、还多占一份 target；宿主机已经装了 Rust，直接
# cargo build --release，再用 Dockerfile.runtime 把二进制装进 debian-slim 就行。
# 想完全在镜像里构建（换机器 / CI）就用根目录的 Dockerfile：
#   docker build -t petal-blog:latest .
#
# 端口说明：
#   8848  = 公网（游客只读：首页 / 文章 / 评论 / 附件下载）
#   57773 = 管理端（写文章 / 草稿箱 / 文章管理 / 文件上传 / 站点设置）
#           这个端口**不要**在路由器 / 防火墙上放开，只给内网或 SSH 隧道用；
#           想彻底只给本机，就 ADMIN_BIND=127.0.0.1 ./update.sh
#
# 每次更新都会做三件「留后路」的事：
#   1. 停容器后先备份 blog.db 成 blog.db.bak-<时间戳>（默认留最近 10 份），
#      装了 sqlite3 的话顺手跑一次 PRAGMA integrity_check；
#   2. 新镜像同时打 :latest 和 :<时间戳>，旧容器改名成 <容器名>-prev 不删；
#   3. 两个端口都做健康检查，管理端查 /manage（公网查 /）。
# 回滚：docker rm -f blog && docker rename blog-prev blog && docker start blog
#
# 用法:
#   ./update.sh                          # 同步 origin/main + 编译 + 重建容器
#   DRY_RUN=1 ./update.sh                # 只预览，不改动工作区、不重启
#   NO_RESTART=1 ./update.sh             # 只更新代码，不编译、不重启
#   SKIP_BUILD=1 ./update.sh             # 用 target/release 里已有的二进制，只重建容器
#   NO_SYNC=1 ./update.sh                # 不 git 同步，就地用当前工作区编译
#   CONTAINER=blog2 ./update.sh          # 换一个容器名
#   PROXY= ./update.sh                   # 本次不走代理
#   PROXY=http://127.0.0.1:7890 ./update.sh
#   BRANCH=dev ./update.sh               # 同步到别的分支
#   ADMIN_BIND=127.0.0.1 ./update.sh     # 管理端只绑本机（走 SSH 隧道访问）

set -euo pipefail

REPO_URL="${REPO_URL:-https://github.com/HoLuc1078/blog.git}"
REMOTE="${REMOTE:-origin}"
BRANCH="${BRANCH:-main}"
PROXY="${PROXY-http://127.0.0.1:7890}"
DRY_RUN="${DRY_RUN:-0}"
NO_SYNC="${NO_SYNC:-0}"
CONTAINER="${CONTAINER:-blog}"
NO_RESTART="${NO_RESTART:-0}"
SKIP_BUILD="${SKIP_BUILD:-0}"
IMAGE="${IMAGE:-petal-blog:latest}"
APP_PORT="${APP_PORT:-8848}"
ADMIN_PORT="${ADMIN_PORT:-57773}"
ADMIN_BIND="${ADMIN_BIND:-0.0.0.0}"
CARGO="${CARGO:-}"
BACKUP_KEEP="${BACKUP_KEEP:-10}"
DB_BACKUP="${DB_BACKUP:-1}"
PRUNE="${PRUNE:-0}"

REPO_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$REPO_DIR"

log()  { printf '\033[1;34m==>\033[0m %s\n' "$*"; }
warn() { printf '\033[1;33m警告:\033[0m %s\n' "$*" >&2; }
die()  { printf '\033[1;31m错误:\033[0m %s\n' "$*" >&2; exit 1; }

STAMP="$(date +%Y%m%d-%H%M%S)"

# --- git 同步 ----------------------------------------------------------
if [ "$NO_SYNC" != "1" ]; then
  # git 2.35+ 会因为目录属主与当前用户不一致而拒绝操作，这里补一条例外
  if ! git config --global --get-all safe.directory 2>/dev/null | grep -qxF "$REPO_DIR"; then
    git config --global --add safe.directory "$REPO_DIR"
  fi

  if [ ! -d .git ]; then
    log "未检测到 .git，初始化仓库"
    git init -q -b "$BRANCH"
  fi
  git remote get-url "$REMOTE" >/dev/null 2>&1 || git remote add "$REMOTE" "$REPO_URL"

  # 代理只写在仓库级 git config 里，不污染全局配置。
  # 代理端口没人监听时自动放弃，免得卡在一次要几分钟的超时上。
  if [ -n "$PROXY" ]; then
    port="$(printf '%s' "$PROXY" | sed -E 's#.*:([0-9]+)/?$#\1#')"
    if [ -n "$port" ] && ! (ss -ltn 2>/dev/null || netstat -ltn 2>/dev/null) | grep -q "[:.]$port "; then
      warn "代理 $PROXY 看起来没在监听，本次不走代理"
      PROXY=""
    fi
  fi
  if [ -n "$PROXY" ]; then
    log "使用代理 $PROXY"
    git config http.proxy "$PROXY"
    git config https.proxy "$PROXY"
    export http_proxy="$PROXY" https_proxy="$PROXY" HTTP_PROXY="$PROXY" HTTPS_PROXY="$PROXY"
  else
    log "不使用代理"
    git config --unset http.proxy 2>/dev/null || true
    git config --unset https.proxy 2>/dev/null || true
  fi

  TARGET="$REMOTE/$BRANCH"

  log "拉取 $TARGET"
  git fetch --prune "$REMOTE" "$BRANCH" \
    || die "拉取失败，检查网络或代理 $PROXY 是否可用"

  if [ -n "$(git status --porcelain --untracked-files=no)" ]; then
    warn "以下本地改动将被丢弃："
    git status --short --untracked-files=no
  fi

  if git rev-parse --verify -q HEAD >/dev/null; then
    INCOMING="$(git log --oneline "HEAD..$TARGET")"
    if [ -n "$INCOMING" ]; then
      log "即将合入的提交："
      printf '%s\n' "$INCOMING"
    else
      log "已是最新，没有新提交"
    fi
  fi

  if [ "$DRY_RUN" = "1" ]; then
    log "DRY_RUN=1，未改动工作区"
    exit 0
  fi

  log "重置工作区到 $TARGET"
  git reset --hard "$TARGET"
  git branch --set-upstream-to="$TARGET" "$BRANCH" >/dev/null 2>&1 || true

  log "当前版本："
  git log -1 --format='  %h %ad %s' --date=short
fi

[ "$DRY_RUN" = "1" ] && { log "DRY_RUN=1，到此为止"; exit 0; }

if [ "$NO_RESTART" = "1" ]; then
  warn "NO_RESTART=1，跳过编译与重启（新代码尚未生效）"
  exit 0
fi

# --- 编译 --------------------------------------------------------------
BIN="$REPO_DIR/target/release/petal-blog"

if [ "$SKIP_BUILD" = "1" ]; then
  [ -x "$BIN" ] || die "SKIP_BUILD=1 但 $BIN 不存在"
  warn "SKIP_BUILD=1，直接使用已有二进制 $BIN"
else
  if [ -z "$CARGO" ]; then
    if command -v cargo >/dev/null 2>&1; then
      CARGO="$(command -v cargo)"
    elif [ -x "$HOME/.cargo/bin/cargo" ]; then
      CARGO="$HOME/.cargo/bin/cargo"
    else
      die "没找到 cargo：先装 Rust（https://rustup.rs）或设 CARGO=/path/to/cargo"
    fi
  fi

  log "编译 release（$("$CARGO" --version)）"
  # 服务器直连 crates.io 很慢，~/.cargo/config.toml 里换成了国内镜像；
  # 这里只保证 cargo 找不到配置时也能编（不覆盖已有配置）。
  "$CARGO" build --release --manifest-path "$REPO_DIR/Cargo.toml" \
    || die "编译失败，线上仍是旧容器（未改动）"

  [ -x "$BIN" ] || die "编译结束但没找到 $BIN"
  log "编译完成：$(ls -lh "$BIN" | awk '{print $5}')  $("$BIN" --version 2>/dev/null || true)"
fi

command -v docker >/dev/null 2>&1 || die "没找到 docker 命令"

# --- 备份数据库 --------------------------------------------------------
# 先停容器再备份：SQLite 没有写入时副本才一定干净。
DB="$REPO_DIR/blog.db"

backup_db() {
  [ "$DB_BACKUP" = "1" ] || { log "DB_BACKUP=0，跳过数据库备份"; return 0; }
  [ -f "$DB" ] || { warn "没找到 $DB，跳过数据库备份"; return 0; }

  dest="$DB.bak-$STAMP"
  if command -v sqlite3 >/dev/null 2>&1; then
    if sqlite3 "$DB" ".backup '$dest'" 2>/dev/null; then
      log "数据库已备份：$(basename "$dest")"
    else
      cp -p "$DB" "$dest" || die "数据库备份失败"
      warn "sqlite3 .backup 失败，已改用 cp"
    fi
  else
    cp -p "$DB" "$dest" || die "数据库备份失败"
    log "数据库已备份：$(basename "$dest")（没装 sqlite3，用的是 cp）"
  fi
  if [ -f "$DB-wal" ]; then cp -p "$DB-wal" "$dest-wal" 2>/dev/null || true; fi

  # 只留最近 BACKUP_KEEP 份，免得目录越来越大
  old="$(ls -1t "$DB".bak-* 2>/dev/null | tail -n +$((BACKUP_KEEP + 1)) || true)"
  if [ -n "$old" ]; then printf '%s\n' "$old" | xargs -r rm -f; fi

  if command -v sqlite3 >/dev/null 2>&1; then
    check="$(sqlite3 "$dest" 'PRAGMA integrity_check;' 2>&1 | head -n 1 || true)"
    if [ "$check" = "ok" ]; then
      log "数据库完整性检查：ok"
    else
      warn "数据库完整性检查没通过：$check"
      warn "备份留在 $(basename "$dest")，建议先人工修库再继续"
    fi
  fi
}

# --- 停旧容器 + 备份 ----------------------------------------------------
PREV="$CONTAINER-prev"
if docker ps -a --format '{{.Names}}' | grep -qx "$CONTAINER"; then
  log "停止旧容器 $CONTAINER"
  docker stop "$CONTAINER" >/dev/null || die "停容器失败"
fi
backup_db

# --- 打包运行时镜像 ------------------------------------------------------
# 只把二进制 + ca-certificates 装进 debian-slim，构建上下文只有几 MB。
TAG="${IMAGE%:*}:$STAMP"
STAGE="$REPO_DIR/.docker-build"

log "构建镜像 $IMAGE（同时打标签 $TAG）"
rm -rf "$STAGE"
mkdir -p "$STAGE"
cp "$BIN" "$STAGE/petal-blog"
cp "$REPO_DIR/Dockerfile.runtime" "$STAGE/Dockerfile"
DOCKER_BUILDKIT=1 docker build -t "$IMAGE" -t "$TAG" "$STAGE" \
  || die "镜像构建失败，旧容器已停：docker start $CONTAINER 可先恢复"
rm -rf "$STAGE"

# --- 重建容器 ----------------------------------------------------------
# 数据目录挂到 /app：blog.db / uploads / templates / static / .secret_key 都在那儿。
if docker ps -a --format '{{.Names}}' | grep -qx "$CONTAINER"; then
  docker rm -f "$PREV" >/dev/null 2>&1 || true
  log "旧容器改名为 $PREV（留作回滚；数据在挂载目录里，不受影响）"
  docker rename "$CONTAINER" "$PREV" || die "容器改名失败"
fi

log "启动容器 $CONTAINER"
docker run -d --name "$CONTAINER" \
  --restart unless-stopped \
  -p "$APP_PORT:8848" \
  -p "$ADMIN_BIND:$ADMIN_PORT:57773" \
  -v "$REPO_DIR:/app" \
  -e DEBUG="${DEBUG:-0}" \
  -e TRUST_PROXY="${TRUST_PROXY:-0}" \
  -e THEME_FROM_BG="${THEME_FROM_BG:-0}" \
  "$IMAGE" >/dev/null \
  || die "容器启动失败，回滚：docker rm -f $CONTAINER; docker rename $PREV $CONTAINER; docker start $CONTAINER"
log "容器 $CONTAINER 已启动（$APP_PORT 公网 / $ADMIN_BIND:$ADMIN_PORT 管理端）"

# --- 健康检查 ----------------------------------------------------------
check_port() {
  p="$1"; name="$2"; path="${3:-/}"; code=""
  for _ in $(seq 1 30); do
    code="$(curl -s -o /dev/null -w '%{http_code}' --noproxy '*' --max-time 2 \
            "http://127.0.0.1:$p$path" 2>/dev/null || true)"
    [ "$code" = "200" ] && break
    sleep 1
  done
  if [ "$code" = "200" ]; then
    log "健康检查通过：$name http://127.0.0.1:$p$path 返回 200"
  else
    warn "健康检查没通过（$name，最后一次状态码：${code:-无响应}），容器最近日志："
    docker logs --tail 30 "$CONTAINER" 2>&1 | sed 's/^/    /' || true
    warn "回滚：docker rm -f $CONTAINER && docker rename $PREV $CONTAINER && docker start $CONTAINER"
  fi
}

check_port "$APP_PORT" "公网站点" "/"
check_port "$ADMIN_PORT" "管理端" "/manage"

if [ "$PRUNE" = "1" ]; then
  log "清理悬空镜像"
  docker image prune -f >/dev/null 2>&1 || true
fi

echo
log "更新完成：$TAG（容器 $CONTAINER，上一版容器 $PREV）"
