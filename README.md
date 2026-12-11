# 樱羽小筑 · Petal Blog

毛玻璃 + 樱花粉的个人博客：**Rust 后端**（axum + rusqlite）+ 原生 HTML/CSS/JS 前端，无账号系统，Markdown / LaTeX 渲染语义参考洛谷。

## 这是什么

- 后端是**一个静态二进制** `petal-blog`（Rust 2021 / axum 0.8 / tokio / rusqlite bundled / minijinja），没有 Python、Node 之类的运行时。
- 数据仍然是**同一个 SQLite 文件** `blog.db`：表结构、列名、时间格式、CSV 字段都和 Flask 版一致，老库可以直接用（启动时会幂等补表、补列）。
- 前端一行没改：`templates/` 还是原来那套 Jinja2 模板，由 minijinja 渲染（兼容 Jinja2 语法，模板里的 `{{ }}` / `{% %}` / 过滤器写法不用动）；`static/` 原样。
- **双端口**：8848 是公网侧，只有游客能看的东西；57773 是管理端，整站 + 写文章 / 草稿箱 / 管理 / 上传 / 站点设置。管理端**没有口令、没有登录**。
- `:::charge` 评论解锁、验证码、限流、CSP、上传白名单等业务约定与 Flask 版一致。

## 快速开始

需要稳定版 Rust 工具链（axum 0.8 要求 1.75+）。在**仓库根目录**执行：

```bash
cargo build --release
./target/release/petal-blog          # Windows: .\target\release\petal-blog.exe
```

启动后控制台打印一行、两个地址：

```
Petal Blog: http://0.0.0.0:8848  (public)  http://0.0.0.0:57773  (admin, debug=off)
```

然后：

- 游客视角：<http://127.0.0.1:8848>
- 站长视角：<http://127.0.0.1:57773> —— 直接就是站长，**不需要设置口令**，顶栏的「写文章 / 草稿箱 / 管理 / 上传」只在管理端出现。

**必须在仓库根目录运行**：`templates/`、`static/`、`uploads/`、`blog.db` 都是按进程的当前工作目录（`current_dir`）找的。库路径可以用 `DB_PATH` 指到别处，但模板和静态目录没有对应的环境变量。

本地开发时不想让管理端被局域网访问，把管理端绑到回环即可：

```bash
ADMIN_HOST=127.0.0.1 cargo run --release        # Linux / macOS
${env:ADMIN_HOST="127.0.0.1"}; cargo run --release   # PowerShell
```

改完代码要**重新编译再启动**：Rust 版没有热重载（`DEBUG` 也不会打开自动重载）。

### 两个端口分别有什么

| 端口 | 默认 | 谁能访问 | 内容 |
| --- | --- | --- | --- |
| `PORT` | `8848` | 公网 / 所有人 | 首页、文章、评论、验证码 `/captcha.png`、附件 `/u/…`、`/static/`、favicon、错误页 |
| `ADMIN_PORT` | `57773` | **只能本机 / 内网 / SSH 隧道** | 公网侧全部页面 + `/write`、`/drafts`、`/manage`、`/files`、`/a/<id>/edit`、`/api/site`、`/api/avatar`、`/api/preview`、`/api/manage/…`、`/api/upload/*` |

站长相关路由在公网 listener 上**根本没有注册**，从 8848 访问就是 404（不是 403、不是跳登录页）。`/admin` 在管理端只做一件事：302 到 `/manage`。

> ⚠️ **安全边界只有一条：57773 不能被公网访问到。** 没有口令意味着「谁能连上 57773，谁就是站长」。详见下面的「安全」。

## 功能

- **界面**：毛玻璃樱花粉、全站直角面板与虚线分隔，顶栏三档切换「浅色 / 护眼 / 暗黑」（护眼档带强度滑块）；`static/js/petals.js` 提供花瓣粒子 canvas。
- **正文**：`src/md.rs` 按洛谷格式手册实现 CommonMark + GFM + 洛谷 directive（折叠框、`:::align`、题记、三线表、代码行号与区间高亮等）和 KaTeX 公式，输出经 HTML 白名单净化；KaTeX 资源放在本站 `static/vendor/katex/`（0.16.11，含 20 个 woff2 字体，不再依赖 CDN —— 国内首屏曾要等 1-3 秒）。
- **本站扩展语法**：
  - `~luogu+P1001` / `~luoguP1001` —— 洛谷题号自动变成题目链接（`CF1999A`、`AT_abc001_a` 这类带字母前缀的也认），**文章标题里也能用**。
  - `~[标题](地址)` —— 渲染成外链卡片（带「点击观看 / 点击阅读」按钮）。**不再内嵌视频或 iframe**：传上来的视频 / 音频会用 `*[]()` 文件卡片给出，点了下载或在新标签打开。
  - `*[文件名](地址)` 文件 —— 渲染成带扩展名徽标与「下载」按钮的卡片，点击直接下载（同源附件会带上原文件名）。
  - `:::charge[标题]` … `:::` 评论解锁 —— 没在本页评论过的访客**拿不到里面的 HTML**（不是用 CSS 遮住，查看源码也是空的）；在本页评论过的人正常看到内容，管理端永远可见。评论被删掉后解锁自动失效。
- **图片**：正文图片默认按屏幕缩放（宽不溢出、高不超过一屏 82%），不再是原始像素尺寸，也不带任何透明度；点一下进灯箱，可滚轮缩放、拖动平移、双击切换原图，Esc / 点背景关闭。
- **发文**：打开 57773 就能写，不用解锁。编辑页支持摘要、标签、置顶量、发布时间、过滤标记（不安全 / 负能量 / 非学术）、图标搜索与随机、存草稿，右侧有拖放区可直接传图 / 文件。
- **原题传送门**：给文章打上「题解」标签时，编辑页多出一个「原题链接」输入框（可选）；填了就在文章最顶部显示「原题传送门」，点一下跳原题。没填但标题里写了 `~luoguP1001`，也会自动指向洛谷那道题。
- **标题锚点**：正文里每个标题自动带 `#` 锚点（hover 才显示，点一下 URL 变成 `…/a/1#h-标题`）；有两个及以上标题的文章页顶部会列出目录（不限级别，按出现顺序）。
- **创建 / 修改时间**：新文章只显示「创建于」；之后在编辑页点发布才会刷新「修改于」——存草稿不算修改。想手工调这两个时间，去 `/manage`。
- **附件上传**：管理端顶栏「上传」进 `/files` —— 拖拽 / 选择 / 直接 Ctrl+V 粘贴都能传，传完立刻给出 Markdown 与直链（一键复制），下面按类型列出以前传过的所有文件（缩略图、原始文件名、大小、时间、删除）。编辑页右侧拖放区同样能传，**粘贴或拖入图片会自动上传**并插入 Markdown。
  **没有总大小限制**：文件按 4MB 分段上传（单次请求 body 上限 9MB），每段带进度与重试，浏览器记着上传会话，传不完 / 断网后重选同一个文件会接着传（断点续传）；下载走 `/u/<路径>`，支持 `Range`，大文件同样能断点续。**保留原文件名**（同名自动加 `(2)`、`(3)`…，不再随机改名）。文件落在仓库里的 `uploads/YYYY/MM/`，只经 `/u/<路径>` 这一个出口对外；图片 / 音视频内联，其余一律 `Content-Disposition: attachment` 强制下载。扩展名走白名单（`.html` / `.svg` / `.js` 一律不收），且图片 / 音视频还要过文件头魔数校验。
- **后台管理 `/manage`**：一页列出所有文章，可当场改置顶量、创建时间、修改时间、发布 / 草稿状态，或点「编辑」进编辑页。**只有这里手填的修改时间能直接落库**，编辑页点发布一律用当前时间。
- **阅读**：首页一次渲染全部已发布文章，`static/js/index.js` 在前端完成过滤、标签筛选与翻页（零请求）；「不显示不安全内容」**默认勾选**（其他两个默认不勾，选择记在 localStorage）；选中多个标签时按命中标签数排序（命中越多越靠前，相同再比置顶量），每张卡片都显示置顶量。
- **作者栏**：公网侧正常展示昵称、简介、联系方式、友链、头像与统计（这些是公开资料）；「编辑作者栏」按钮只在管理端出现。
- **草稿**：只有管理端可见（公网打开草稿链接是 404），顶栏「草稿箱」可继续编辑 / 发布 / 删除。
- **评论**：不用登录，填名字 + 噪点图形验证码即可（评论会记录 IP，公网页面上半隐藏成 `60.**.**.67` 并同时显示省市与运营商，例如「中国 山东济南联通」；完整 IP 只在管理端的页面里出现）；支持多级回复（统一挂在顶层线程下）与连带删除回复；同一浏览器两次评论间隔 15 秒，同 IP 10 分钟最多 20 次提交尝试（验证码答错也计数）；验证码是一张表单一个 token（有效期 1 小时、可重试 5 次，答错不废掉评论内容），`/captcha.png` 与「换一张」每浏览器 10 分钟最多 60 张。

## 图标

- **站内 27 个**（`static/icons-local.svg`）：24 个水果（`icon-caomei` … `icon-shizi`）+ `icon-sakura` / `icon-rainbow` / `icon-clover`，在编辑页图标选择器里排最前。
  其中 19 个取自 [Twemoji](https://github.com/jdecked/twemoji)（**CC-BY 4.0**，© Twitter, Inc. and other contributors）；
  火龙果 / 荔枝 / 榴莲 / 龙眼 / 山竹 / 石榴 / 西梅 / 柿子这 8 个没有对应 emoji，按同一画风自绘。**再分发时请保留这份署名。**
- **其余 380 个** `ic-*` 来自 `static/icons.svg`（iconfont sprite）。
- 这两套都是**按需引用**：编辑器图标选择器直接 `<use href="/static/icons-local.svg#名字">` / `/static/icons.svg#名字`（各只拉一次，之后走缓存）；文章页 / 首页 / 草稿箱只把本页真正用到的那一两个 `<symbol>` 内联进 HTML（`post_icon_sprites()`），既不额外拉整份 sprite，也不会把 27 个水果全塞进每个页面。
- 没选图标、或图标名已失效的文章统一显示 `icon-sakura`（`DEFAULT_ICON`）。
- `templates/icons.html` 里只剩 5 个**界面图标**：`icon-sun` / `icon-eye` / `icon-moon` / `icon-pen` / `icon-close`，它们随每个页面内联，可以直接 `<use href="#名字">`。界面上一律用 SVG，不用 emoji。

## 部署

### 1. 直接跑二进制

```bash
cargo build --release
cd /srv/blog                     # 仓库根，templates/static/uploads 都在这儿
ADMIN_HOST=127.0.0.1 ./target/release/petal-blog
```

用 systemd / supervisor 之类托管时，把 `WorkingDirectory` 指到仓库根即可。**不要**设 `ADMIN_HOST=0.0.0.0` 之后又把端口映射到公网。

nginx 只反代 8848（**不要**给 57773 写 server / location）：

```nginx
location / {
    proxy_pass http://127.0.0.1:8848;
    proxy_set_header Host $host;
    proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
    proxy_set_header X-Forwarded-Proto $scheme;
}
```

反代之后才能设 `TRUST_PROXY=1`（并用 `PROXY_HOPS` 声明可信跳数，默认 1）。设了之后服务端会信 `X-Forwarded-For` / `X-Forwarded-Proto`，**直连场景一律别开**，否则客户端可以伪造来源 IP 绕过评论限流。

### 2. Docker

```bash
docker build -t petal-blog:latest .
docker run -d --name blog --restart unless-stopped \
  -p 8848:8848 \
  -p 127.0.0.1:57773:57773 \
  -v /srv/blog:/app \
  petal-blog:latest
```

- 镜像是多阶段构建（`rust:1-bookworm` 编译 → `debian:bookworm-slim` 运行，只装 `ca-certificates`），**只含二进制**，模板 / 静态 / 上传 / 数据库都在挂载进来的 `/app` 里。
- 容器内 `WORKDIR` 就是 `/app`，所以模板与 `blog.db` 的路径和直接跑二进制时完全一样。
- 管理端在宿主机上绑 `127.0.0.1`，需要时走 SSH 隧道：`ssh -L 57773:127.0.0.1:57773 user@server`，然后本地开 <http://127.0.0.1:57773>。
- 端口、数据库路径等都可以用 `-e PORT=… -e ADMIN_PORT=… -e DB_PATH=…` 覆盖。

### 3. 部署脚本（`update.sh`，不在仓库里）

真正在用的部署脚本是 `update.sh`，**它不提交到 git**（`.gitignore` 里有），只放在服务器的仓库目录（本项目是 `/var/blog/update.sh`）。理由：它是这台机器的运维脚本，不是应用源码，塞进仓库会让每次同步都牵扯到一个和代码无关的文件。

脚本的流程：`git fetch` + `reset --hard` → **在宿主机上** `cargo build --release` → 现生成一个最小 Dockerfile（`debian:bookworm-slim` + ca-certificates + 这个二进制）并 `docker build` → 停旧容器、**备份 `blog.db`**（`blog.db.bak-<时间戳>`，默认留 10 份，装了 `sqlite3` 还会跑一遍 `PRAGMA integrity_check`）→ 重建容器 → 健康检查（公网 `GET /`、管理端 `GET /manage`，30 次 ×1s，失败打印 `docker logs --tail 30` 和回滚命令）。

每次更新都留两条后路：新镜像同时打 `:latest` 和 `:<时间戳>`；旧容器不删，改名成 `<容器名>-prev`。回滚：`docker rm -f blog && docker rename blog-prev blog && docker start blog`。

为什么不在镜像里编译：服务器访问 crates.io 只有几十 KB/s，拉 `rust:1-bookworm`（约 1.7GB）再编一遍要十几分钟、还多占一份 `target/`。宿主机已经装了 Rust（`rustup`，并在 `~/.cargo/config.toml` 里换成 USTC 镜像），编完只把 15MB 的二进制装进运行时镜像，重建通常十几秒。

```bash
./update.sh                      # 同步 origin/main、编译、重建镜像、重启容器
DRY_RUN=1 ./update.sh            # 只预览，不动工作区
NO_SYNC=1 ./update.sh            # 不同步，就地用当前工作区编译
NO_RESTART=1 ./update.sh         # 只同步代码，不编译、不重启
SKIP_BUILD=1 ./update.sh         # 用 target/release 里已有的二进制，只重建容器
PROXY= ./update.sh               # 本次 git 不走代理
REPO_DIR=/var/blog /tmp/update.sh # 脚本不在仓库目录时，显式指定仓库路径
```

| 变量 | 默认 | 作用 |
| --- | --- | --- |
| `BRANCH` | `main` | 同步哪个分支 |
| `PROXY` | `http://127.0.0.1:7890` | git 走的代理；`PROXY=` 关掉 |
| `DRY_RUN` | `0` | `1` = 只打印将要做什么 |
| `NO_SYNC` | `0` | `1` = 跳过 git 同步 |
| `NO_RESTART` | `0` | `1` = 到此为止，不编译不重启 |
| `SKIP_BUILD` | `0` | `1` = 不编译，直接用已有的 `target/release/petal-blog` |
| `CARGO` | 自动找 | cargo 路径（`~/.cargo/bin/cargo` 也算） |
| `CONTAINER` | `blog` | 容器名 |
| `IMAGE` | `petal-blog:latest` | 镜像 tag |
| `APP_PORT` | `8848` | 宿主机上的公网端口 |
| `ADMIN_PORT` | `57773` | 宿主机上的管理端口 |
| `ADMIN_BIND` | `0.0.0.0` | 管理端口绑哪个地址；设 `127.0.0.1` 就只给本机（走 SSH 隧道） |
| `DB_BACKUP` | `1` | 重启前备份 `blog.db`；`0` = 不备份 |
| `BACKUP_KEEP` | `10` | 保留最近几份 `blog.db.bak-*` |
| `PRUNE` | `0` | `1` = 重建完顺手 `docker image prune -f` |

注意：

- 默认把两个端口都发布在 `0.0.0.0`（`-p "$APP_PORT:8848" -p "$ADMIN_BIND:$ADMIN_PORT:57773"`）。**务必用防火墙挡住 `ADMIN_PORT`**，或者 `ADMIN_BIND=127.0.0.1 ./update.sh` 让管理端只绑本机，再用 `ssh -L 57773:127.0.0.1:57773 user@server` 连进去。
- `git reset --hard` 会丢弃本地对**已跟踪文件**的改动（未跟踪的 `blog.db` / `.secret_key` / `uploads/` / `target/` 不受影响）。
- 容器名沿用 `blog`，数据目录仍挂 `/var/blog` 到 `/app`。**1Panel 里那个 python 运行时「blog」应用不要在面板上启动 / 升级**：它的 compose 模板会拉起 `python:3.12.12` 并抢占 8848。确认新站稳定后可以直接把那个应用条目删掉，以后的更新全走 `update.sh`。

## 环境变量

| 变量 | 默认 | 作用 |
| --- | --- | --- |
| `PORT` | `8848` | 公网侧监听端口 |
| `ADMIN_PORT` | `57773` | 管理端监听端口 |
| `HOST` | `0.0.0.0` | 公网侧绑定地址 |
| `ADMIN_HOST` | `0.0.0.0` | 管理端绑定地址（建议 `127.0.0.1`） |
| `DB_PATH` | `<当前工作目录>/blog.db` | SQLite 文件路径 |
| `SECRET_KEY` | 无 | 签名密钥。不设则读仓库根的 `.secret_key`，没有就随机生成一个写回去 |
| `THEME_FROM_BG` | 关 | 设 `1` 由 `src/theme.rs` 从 `static/bg.jpg` 提取主色（覆盖手写配色） |
| `TRUST_PROXY` | 关 | 设 `1` 才信任 `X-Forwarded-For` / `X-Forwarded-Proto`；**只有部署在自有反代之后才能开** |
| `PROXY_HOPS` | `1` | 可信代理跳数，配合 `TRUST_PROXY` |
| `DEBUG` | 关 | 兼容旧配置的开关：现在只剩启动日志里打印 `debug=on/off` 这一处作用。**没有热重载，错误页也不会显示堆栈**，线上保持不设即可 |

布尔变量的判定和 Flask 版一致：不设、或者设成 `0` / `false` / `no` / `off`（大小写不敏感）都算关，其它任意值算开。`PORT` / `ADMIN_PORT` 填 `0` 或非数字会退回默认值。

## 数据与升级

- 数据是单文件 SQLite（`blog.db`）。启动时按 `src/db.rs` 的 `SCHEMA` 幂等建表，并给老库补上后来加的列（`articles.problem_url`、`comments.ip_geo`、`upload_parts.kind`），所以 **Flask 版的库可以直接拿来用**，不需要导出导入。升级前建议先备份：`cp blog.db blog.db.bak-$(date +%F)`。
- `captchas.created_at` 兼容旧库里 REAL 类型的行；`uploads` 表为空时，打开 `/files` 会自动把 `uploads/` 目录里已有的文件补录进去。
- 图标名对齐属于**一次性数据订正**，Rust 启动时不做。老库里若还有旧名字，手动改一下即可（当年那个迁移脚本是 Python 的，已随 Flask 版一起删掉）：
  ```sql
  UPDATE articles SET icon='icon-taozi' WHERE icon='icon-peach';
  -- 其余指向已不存在图标的名字 / 空值，统一成默认图标：
  UPDATE articles SET icon='icon-sakura' WHERE icon='' OR icon IS NULL;
  ```
- `site_cfg.owner_pass_hash`（旧站长口令哈希）已经没有任何代码读取，留着不影响运行，想清掉也可以。
- 会话签名密钥可用 `SECRET_KEY` 覆盖；**换掉密钥会让所有已签发的 cookie 失效**（CSRF 会话、评论解锁 `petal_unlock`）。
- `blog.db`、`.secret_key`、`uploads/`、`On_server/`、`target/`、`*.bak-*` 都在 `.gitignore` 里，不要 `git add -f`。

## 目录

```
Cargo.toml / Cargo.lock   依赖与构建配置（release: LTO thin, opt-level 2）
src/                      后端全部源码（见下）
templates/                Jinja2 模板（minijinja 渲染，前端未改）
static/                   样式、脚本、图标 sprite、背景图、头像、favicon
uploads/                  附件（YYYY/MM/<原文件名>.<ext>；.parts/ 是分片暂存；不进版本库）
（update.sh / Dockerfile / .dockerignore 这些部署脚手架**不入库**，
   它们在服务器上生成和维护，见上一节「部署」）
README.md / AGENTS.md     本文 / 面向维护者的说明
```

`src/` 里的模块：

```
main.rs      进程入口：读配置、开库、清过期分片、起两个 listener（public / admin）
config.rs    环境变量与路径（PORT / ADMIN_PORT / HOST / DB_PATH / SECRET_KEY …）
web.rs       路由表、CSP、安全响应头、签名会话中间件、413 兜底
state.rs     minijinja 环境、模板过滤器与全局函数、AppState、错误页与重定向
pages.rs     页面：首页 / 文章 / 草稿箱 / 管理 / 编辑页壳 / favicon / 404
actions.rs   写操作：发文 / 改文 / 发布 / 删除、后台字段、站点设置、头像、预览
comments.rs  评论：发表（校验 + 限流 + 验证码 + 冷却）、删除整棵子树
api.rs       验证码图片与「换一张」
captcha.rs   验证码实现（font8x8 点阵 + 旋转 + 模糊 → PNG，PNG 由 image crate 编码）
db.rs        SQLite 连接与 SCHEMA（幂等建表 / 补列 / 补索引）
util.rs      常量、时间、站点配置、图标、标签、限流、IP 与掩码、上传类型白名单
upload.rs    分片上传、/u/ 下载出口、/files 页面、目录与表同步
session.rs   签名 cookie 与会话（CSRF、浏览器 id、15 秒冷却、:::charge 解锁签名）
md.rs        Markdown + LaTeX 渲染管线与 HTML 白名单净化
theme.rs     从背景图取主色生成 11 个 CSS 变量
geo.rs       IP 归属地（pconline 主源 + ip-api 兜底，GBK 解码，进程内缓存）
```

## 安全

**最重要的一条：管理端没有口令。** 57773 上不校验任何凭证，凡是能建立 TCP 连接的人拿到的就是完整站长权限（写文章、删文章、删评论、传文件、改站点设置）。因此：

- 只绑回环 / 内网（`ADMIN_HOST=127.0.0.1`，Docker 用 `-p 127.0.0.1:57773:57773`），要远程操作就开 SSH 隧道；
- 防火墙 / 安全组**必须**挡住 57773，不要做端口映射、不要放到 CDN 或公网反代后面；
- 如果 57773 曾经暴露过，默认按「已被拿站」处理。

公网侧（8848）只挂游客功能，站长路由在那边**不注册**，访问是 404 —— 这是纵深防御，不是替代上面的端口隔离。

其余措施：

- SQL 全参数化（rusqlite `params!`）；模板默认转义，Markdown 渲染结果都过一个 HTML 白名单再标 `safe`。
- 所有 POST 都要 CSRF 令牌：会话是 HMAC-SHA256 签名的 `pb_sess` cookie，表单放隐藏域 `_csrf`，fetch 放 `X-CSRF-Token` 头。
- 头像与附件上传都校验文件头魔数，上传只认扩展名白名单；附件只经 `/u/<路径>` 一个出口，非图片 / 音视频强制 `Content-Disposition: attachment`。
- 评论走严格净化（站外图片改为点击后加载、链接强制 `rel`、类名收紧，且不内嵌第三方播放器）；评论 IP 对游客半隐藏，完整 IP 只出现在管理端页面（那些响应额外带 `Cache-Control: no-store, private`）。
- `:::charge` 的解锁凭证是 `(文章 id, 评论 id)` 的 HMAC 签名 cookie —— cookie 明文存在客户端，不签名就等于谁都能自己编一条「我评论过」；渲染时还会回库确认那条评论确实还在。
- CSP 的 `script-src` 用每请求一个 nonce 取代 `'unsafe-inline'`，站外资源 0 个（KaTeX 已本地化到 `static/vendor/katex/`）；`frame-src 'none'`、`media-src 'self'`（站内不再内嵌第三方播放器）；渲染入口会把用户输入里的私有区占位字符（U+E000~U+E009）剥掉 —— 那是渲染器的内部 token，留着能在属性位置造出 XSS。
- 限流在进程内做（滑动窗口）：评论同浏览器 15 秒冷却 + 同 IP 10 分钟 20 次提交尝试（计数排在验证码校验**之前**，答错也算），验证码每浏览器 10 分钟 60 张。真实 IP 默认取 TCP 对端，只有 `TRUST_PROXY=1` 时才看 `X-Forwarded-For`。

## 和 Flask 版的关系

- 现役实现就是 `src/*.rs`，构建与运行只依赖 Cargo。Flask 版的 `app.py`、`md_math.py`、`theme.py`、`migrate.py`、`requirements.txt` **已全部删除**，仓库里不再有任何 Python 代码，也不需要再装 Python 依赖；想对照旧实现只能翻 git 历史（`3249cc1` 及更早的提交）。
- 对齐程度：模板逐字节可比（`templates/` 的 CRLF 会归一成 LF，minijinja 多转义的 `&#x2f;` 会还原成 `/`）；时间格式、CSV 字段、验证码表 `captchas`、解锁 cookie `petal_unlock` 的名字与语义都没变。
- 有意为之的差异：
  - `/admin` 不再是「设口令 / 输口令」页面，而是 302 到 `/manage`；会话里也不再有 `owner`，站长身份 = 你连的是哪个端口。
  - `DEBUG` 只影响启动日志打印，不再有自动重载，也不会把堆栈给访客。
  - 验证码改用 font8x8 点阵 + `image` crate 画 PNG（不再依赖 Pillow）；`THEME_FROM_BG` 用 `image` 复刻原算法（96px 缩略、24 色相桶、同样 11 个 CSS 变量），数值可能有 ±2° 的色相差异，属正常。
