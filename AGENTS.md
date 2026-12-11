# AGENTS.md —— 樱羽小筑 · Petal Blog

给在这个仓库里干活的人（和 AI）看的说明：项目是什么、每个文件干什么、改代码要守哪些约定。
**每次动代码前先扫一眼「关键约定」和「改动检查清单」两节。**

---

## 1. 项目是什么

一个**个人博客**：Rust（axum）+ SQLite 单体应用，无账号系统，毛玻璃 + 樱花粉主题。

- **后端**：Rust 2021，axum 0.8 + tokio + rusqlite（bundled）+ minijinja，编译成**单个二进制** `petal-blog`，没有 Python / Node 运行时。
- **前端**：原生 HTML/CSS/JS（**不用任何前端框架、没有构建步骤**），Jinja2 模板由 minijinja 渲染（语法兼容 Jinja2）+ 少量 vanilla JS。前端在从 Flask 迁移到 Rust 时**一行没改**。
- **Markdown / LaTeX**：渲染语义对齐「洛谷 Markdown 格式手册」，实现在 `src/md.rs`。
- **权限模型**：没有注册登录，**也没有口令**。站长身份 = 你连的是哪个端口：
  - `PORT`（默认 8848）= 公网侧，只有游客功能；
  - `ADMIN_PORT`（默认 57773）= 管理端，同一个进程的第二个 listener，`is_owner` 恒为 true，全部页面与接口都在。
  谁能连上 57773 谁就是站长 —— 这个端口只能在本机 / 内网 / SSH 隧道里用。
- **入口**：`http://0.0.0.0:8848`（公网）与 `http://0.0.0.0:57773`（管理端），端口可用 `PORT` / `ADMIN_PORT` 改。

## 2. 快速开始

需要稳定版 Rust 工具链（axum 0.8 要求 1.75+）。在**仓库根目录**：

```bash
cargo build --release
cargo run --release          # 或直接 ./target/release/petal-blog
cargo test                   # 16 个单元测试，见第 7 节
```

启动后打印一行：

```
Petal Blog: http://0.0.0.0:8848  (public)  http://0.0.0.0:57773  (admin, debug=off)
```

打开 <http://127.0.0.1:8848> 是游客视角；<http://127.0.0.1:57773> 直接就是站长，顶栏会出现「写文章 / 草稿箱 / 管理 / 上传」。
**没有设口令这一步**（旧文档里的 `/admin` 设口令流程已随 Flask 版一起退役，`/admin` 现在只做 302 → `/manage`）。

注意两点：

1. **进程的工作目录必须是仓库根**：`templates/`、`static/`、`uploads/`、`blog.db` 全部按 `current_dir()` 拼出来；只有库路径可以用 `DB_PATH` 改。
2. **没有热重载**。改完 `.rs` 要重新 `cargo build`（或 `cargo run`）再启动；改模板 / 静态文件不用重启（模板每次读文件、`?v=` 按 mtime 变），但**改 Rust 代码必须重编译**。`DEBUG` 不会打开自动重载（见下）。

本机开发建议把管理端绑到回环，避免被同网段的人当成站长：

```bash
ADMIN_HOST=127.0.0.1 cargo run --release
```

### 环境变量一览（`src/config.rs`）

| 变量 | 默认 | 作用 |
| --- | --- | --- |
| `PORT` | `8848` | 公网侧端口 |
| `ADMIN_PORT` | `57773` | 管理端端口 |
| `HOST` | `0.0.0.0` | 公网侧绑定地址 |
| `ADMIN_HOST` | `0.0.0.0` | 管理端绑定地址（**生产建议 `127.0.0.1`**） |
| `DB_PATH` | `<cwd>/blog.db` | SQLite 文件 |
| `SECRET_KEY` | 无 | 签名密钥。不设则读 `<cwd>/.secret_key`，没有就 `random_hex(32)` 写回 |
| `THEME_FROM_BG` | 关 | 由 `src/theme.rs` 从 `static/bg.jpg` 取主色 |
| `TRUST_PROXY` | 关 | 信任 `X-Forwarded-For` / `X-Forwarded-Proto`（只在自有反代之后开） |
| `PROXY_HOPS` | `1` | 可信代理跳数（`.max(1)`，填 0 也按 1 算） |
| `DEBUG` | 关 | **只剩一处作用**：启动那行日志打印 `debug=on/off`。不控制热重载，也不让错误页显示堆栈 |

布尔开关的判定与 Flask 版一致（`Config::load` 里的 `env_flag`）：不设或 `0` / `false` / `no` / `off`（大小写不敏感）为关，其它任意值为开。`PORT` / `ADMIN_PORT` 用 `env_u16`，解析失败或等于 0 都退回默认值。

## 3. 目录结构与职责

```
Cargo.toml           依赖与 release profile（opt-level=2 / lto=thin / codegen-units=4）
src/                 后端全部源码，16 个模块（见下）
templates/           Jinja2 模板（前端未改，minijinja 渲染）
static/              样式 / 脚本 / 图标 sprite / 背景图 / 头像 / favicon
uploads/             站长上传的附件（不进版本库）
Dockerfile           多阶段构建：rust:1-bookworm 编译 → debian:bookworm-slim 运行
.dockerignore        构建上下文排除项（target / uploads / blog.db / .secret_key / *.py …）
update.sh            服务器同步 + 构建 + 备份 blog.db + 重建容器（旧的改名 -prev 留作回滚）
                     + 双端口健康检查（公网 /、管理端 /manage）
README.md            面向使用者的说明（运行方式、双端口、功能、部署、数据、安全）
AGENTS.md            本文件：面向维护者的结构说明与约定
```

### `src/` 模块（`main.rs` 里 `mod` 逐个声明）

```
main.rs       进程入口：Config::load() → db::open() → upload::gc_parts() →
              起两个 listener（public / admin，同一份 Db 与同一套模板环境）。
              admin 与 public 的唯一区别是 make_state(..., admin: bool)。
config.rs     环境变量与路径：PORT / ADMIN_PORT / HOST / ADMIN_HOST / DB_PATH /
              SECRET_KEY（或 .secret_key）/ THEME_FROM_BG / TRUST_PROXY / PROXY_HOPS。
              base = current_dir()，static/templates/uploads 全挂在它下面。
db.rs         Db = Arc<parking_lot::Mutex<Connection>>（全站单连接，busy_timeout 5s）、
              SCHEMA（幂等建表 + 建索引）、init() 用 ALTER 给老库补列。
state.rs      AppState、ReqCtx（每请求的 csrf / nonce / owner，走 tokio task_local）、
              minijinja 环境与所有模板全局：过滤器 md / md_comment / md_title /
              md_title_text / urlencode，函数 csrf_token / csp_nonce / theme_css /
              post_icons / post_icon / post_icon_ref / post_icon_sprites /
              flag_list / input_dt / fmt_size；AppState::render() 注入 site /
              is_owner / asset_v / all_tags / stats；AppError 错误页与 redirect/redirect_safe。
web.rs        router()：公网路由 + is_owner 时才挂的管理端路由；CSP 常量、
              security_headers、session_mw（签名会话）、DefaultBodyLimit 9MB、413 兜底。
pages.rs      页面 handler：index / article_page / drafts / manage / editor_new /
              editor_edit / favicon / not_found；thread_comments（两级拍平 +
              owner 才给完整 IP）、problem_id()（从标题或链接认洛谷题号）。
actions.rs    写操作：csrf_ok、read_payload、write_article / edit_article /
              publish_article / delete_article、api_manage_article、api_site、
              api_avatar、api_preview。
comments.rs   add_comment（字段校验 → 限流 → 验证码 → 15 秒冷却 → 入库 → 归属地 →
              写 petal_name / petal_unlock → 302 #comments）、delete_comment（递归 CTE
              删整棵子树，仅管理端）。
api.rs        /captcha.png 与 /api/captcha：按浏览器（会话 sid）限流、过期返 410、
              换一张时同时换 token。
captcha.rs    验证码本身：4 位、字母表去掉易混字符、TTL 3600、最多 5 次、
              font8x8 点阵 + 旋转 + 高斯模糊，用 image crate 编码 PNG（不再依赖 Pillow）。
upload.rs     分片上传 init / chunk / complete / abort、/files 页面、/u/{*path} 下载
              （Range / inline vs attachment）、sync_uploads（目录 ↔ uploads 表）、
              delete_upload、gc_parts（启动清过期分片）。
session.rs    签名会话 cookie pb_sess（base64url(JSON) + "." + HMAC-SHA256 前 16 字节）、
              petal_name、petal_unlock；charge_sig / grant_charge / charge_unlocked。
md.rs         Markdown + LaTeX 渲染管线：token 保护 → 容器 → 块级解析 → 表格 /
              cute-table / 代码行号 → sanitize 白名单 → 回填 → 标题锚点；
              对外只有 render / render_comment / outline / plain_excerpt /
              title_html / title_text。
theme.rs      image crate 复刻 theme.py：96px 缩略、24 色相桶、11 个 CSS 变量。
geo.rs        IP 归属地：pconline 主源（GBK）+ ip-api 兜底，成功缓存 6h / 失败 10min，
              最多 2000 条；内网直接「内网」。
util.rs       常量（各类长度上限、限流窗口、分片大小、上传白名单）、时间（now_str /
              fmt_dt / parse_created / input_dt）、site_cfg 读写、图标 IconCache、
              标签 / 过滤标记、RateLimiter、ip_of / mask_ip、save_avatar、asset_v。
```

### `templates/`（Jinja2 模板；除 editor.html 外都 extends base.html）

```
base.html          全站骨架：<head>、主题预设脚本、图标 sprite、花瓣 canvas、顶栏
                   （主题三档切换 + 管理 / 上传 / 草稿箱 / 写文章）、toast 容器、公共脚本。
                   顶栏那组站长入口包在 {% if is_owner %} 里 —— 只在管理端出现。
                   站点 / 作者栏的「最近文章」列表已删（需求如此，别再塞回来）。
icons.html         内联 sprite：**只剩 5 个界面图标**（icon-sun / eye / moon / pen / close），
                   每个页面都 include，所以这些图标可以直接 <use href="#名字">。
                   文章标题用的那 27 个已经搬到 static/icons-local.svg（见下）。
index.html         首页：过滤条（不安全 / 负能量 / 非学术 + 标签 chips）、文章卡片列表、
                   空状态、底部翻页 + 「每页 N 篇」数字输入框（**可手输，1–200，没有"全部"**）。
article.html       文章页：标题 / 图标 / 元信息 / 正文（md 渲染）/ 评论区（多级回复、
                   验证码、管理端删除按钮）/ 管理端编辑入口。
                   owner 专属按钮统一由 can_edit（= is_owner）控制，公网侧不渲染。
editor.html        发文 / 改文页（洛谷风格全屏编辑器，独立页面不继承 base）：
                   **没有顶部工具条**，左右双栏 + 右侧文章设置（摘要、标签、置顶量、
                   发布时间、过滤标记、图标搜索、「图片 / 文件」上传卡、存草稿）。
                   逻辑在 static/js/editor.js，分片上传在 static/js/uploader.js。
manage.html        后台管理页 /manage：每篇文章一行，可直接改置顶量 / 创建时间 /
                   修改时间 / 状态，或跳去编辑。逻辑在 static/js/manage.js。
drafts.html        草稿箱：列出草稿并可继续编辑 / 发布 / 删除。
uploads.html       上传页 /files：拖拽 / 选择 / 粘贴上传 + 已上传列表（缩略图、筛选、
                   分页、复制 Markdown / 直链、删除）。逻辑在 static/js/uploads.js。
author_col.html    首页右侧作者栏（3:1 分栏的 1）：头像、昵称、简介、联系方式、友链、
                   数据统计；「编辑」按钮只在 is_owner 时出现。
author_edit_modal.html  编辑作者栏 / 站点的弹窗（base.html 里按 is_owner 引入）。
admin.html         **历史页面**：Flask 版的「设口令 / 输口令」。Rust 版 /admin 直接 302
                   到 /manage，这个模板已不再被渲染（留着没删，别照它写新逻辑）。
error.html         404 / 400 / 403 / 410 / 413 / 500 的统一样式错误页。
```

### `static/`

```
css/style.css      全站样式：CSS 变量、三档主题（浅色 / 护眼 / 暗黑）、毛玻璃面板、
                   直角与虚线分隔、首页卡片、编辑器、评论区、弹窗、翻页等。
js/petals.js       花瓣粒子 canvas（1300 片自下而上飘动，鼠标附近被吸附绕转；
                   尊重 prefers-reduced-motion）。
js/app.js          全站公共脚本：toast、带 CSRF 头的 fetch 封装、KaTeX 客户端渲染、
                   代码块复制、删除确认、作者栏编辑弹窗、验证码刷新、评论回复框、灯箱
                   （bindImageZoom）。
js/index.js        首页列表：过滤 / 标签筛选 / 翻页 / 每页篇数（**全部在前端做，零请求**）；
                   选择存 localStorage；多选标签时按命中标签数降序、再按置顶量降序重排。
js/editor.js       编辑器逻辑：编辑-预览切换、快捷插入 Markdown 与 LaTeX、附件上传
                   （右侧拖放区 / 选文件 / 粘贴 / 拖入编辑区自动插入）、摘要、标签编辑、
                   图标搜索与随机、置顶量、发布时间、过滤标记、本地草稿、提交前校验。
js/uploader.js     分片上传内核（两处共用）：petalUpload(file,{onProgress}) 切 4MB 片、
                   逐片重试、进度回调、localStorage 记 uid 以便断点续传；postJSON 也在里面。
js/uploads.js      上传页 /files 的逻辑：上传（走 uploader.js）、结果卡片、复制、插新卡片。
js/manage.js       后台管理页 /manage 的逻辑：搜索 / 只看草稿过滤、逐行保存（置顶 / 时间 / 状态）。
icons.svg          iconfont sprite：380 个 ic-* 图标（约 800KB）。编辑器图标选择器直接
                   <use href="/static/icons.svg#ic-x">；文章页只内联用到的那几个 <symbol>。
icons-local.svg    站内那 27 个图标（24 水果 + 樱花 / 彩虹 / 四叶草，约 33KB）。
                   19 个取自 Twemoji（CC-BY 4.0，README 里有署名，别删）；
                   火龙果/荔枝/榴莲/龙眼/山竹/石榴/西梅/柿子 8 个没有对应 emoji，同画风自绘。
                   viewBox 统一 0 0 36 36，只含 <symbol>，不放 <script> / 事件属性。
bg.jpg             背景图（同时是 THEME_FROM_BG 取色来源）。
avatar.png         博主头像：**固定就这一个文件**，上传即覆盖，不存路径。
favicon.svg        站点图标 + 顶栏 logo（favicon-dark.svg 是暗色主题的蓝色版）。
sakura.svg         空状态插画（首页无文章 / 筛选无结果；sakura-dark.svg 暗色蓝色版）。
note.svg           草稿箱空状态插画（note-dark.svg 暗色蓝色版）。
                   三张 -dark 版由 CSS 的 .theme-light-only / .theme-dark-only 按 data-theme 切换。
```

### `uploads/`（**不进版本库**）

站长上传的附件，路径 `uploads/YYYY/MM/<原文件名>.<ext>`，**不用随机名**：同名自动加 `(2)`、`(3)`…；
原文件名会清洗路径分隔符 / 控制字符 / Windows 保留名（CON / PRN / AUX / NUL / COM1-9 / LPT1-9 前加 `_`）。
分片暂存在 `uploads/.parts/<uid>/`（uid 是 24 位小写 hex，超过 `PART_TTL` 3 天的由 `upload::gc_parts()` 在启动时清掉）。
**刻意放在 static/ 之外**：静态目录会被按扩展名猜 MIME 直接内联，放外面才能统一走 `/u/<路径>` 这个受控出口
（普通附件强制下载，支持 `Range`，缓存一年 `immutable`）。

### 历史文件（Flask 版遗留，**不是现役代码**）

```
app.py           旧后端（路由 / 口令 / 验证码 / 限流 / 安全头）→ 已由 src/*.rs 取代
md_math.py       旧渲染管线 → 已由 src/md.rs 取代
theme.py         旧取色脚本 → 已由 src/theme.rs 取代
migrate.py       一次性数据迁移（图标名对齐、清账号系统残留）；依赖 app.py，仅作对照
requirements.txt Flask / Markdown / Pillow 依赖清单；Rust 版不需要
gen_bg.py / recover_db.py   旧环境的临时工具（生成背景图 / 从备份恢复库）
```

这些文件不参与构建、不参与运行，删不删都不影响 Rust 版；新逻辑**一律写进 `src/`**，不要往这里加。

## 4. 数据模型（`src/db.rs` 的 `SCHEMA`，启动时幂等建表 + 补列）

- **articles**：`id` / `title` / `summary` / `content_md` / `tags`（CSV，最多 12 个、每个 ≤20 字）/
  `pin`（置顶量 -999–999，可为负数，越小越靠后）/ `status`（`published` | `draft`）/ `flags`（CSV：unsafe, negative, nonacademic）/
  `icon`（图标名，空 = 用默认 `icon-sakura`）/ `problem_url`（题解文章的原题链接，空 = 不显示传送门）/
  `views` / `created_at` / `updated_at`。新列由 `init()` 里的 `ALTER TABLE` 补（`CREATE TABLE IF NOT EXISTS` 不会加列）。
- **comments**：`id` / `article_id` / `parent_id`（0 = 顶层）/ `author_name` / `ip` / `ip_geo` / `content` / `created_at`。
  展示时由 `pages::thread_comments()` 拍平成「顶层 + 其下所有回复」两级；`ip` 由 `util::ip_of()` 在提交时写入，
  `ip_geo` 是「中国 山东济南联通」这种归属地（提交时 `geo::lookup()` 查一次，查不到留空、内网记「内网」）。
  页面上的 IP 是**半隐藏**的：游客只看到 `60.**.**.67` + 归属地（`util::mask_ip()` / `geo::lookup()`），
  **完整 IP 只出现在管理端那份 HTML 里**（`thread_comments(rows, owner)` 在服务端就决定，不是前端裁剪，
  也不走任何接口）；管理端页面额外带 `Cache-Control: no-store, private`。
- **uploads**：`id` / `rel`（相对 `uploads/` 的路径，唯一）/ `name`（原始文件名）/ `ext` /
  `kind`（image / video / audio / file）/ `size` / `created_at`。`/files` 页面靠它列出历史附件；
  目录里已有、表里没有的文件由 `upload::sync_uploads()` 补录（每次打开 `/files` 跑一次）。
- **upload_parts**：`id` / `name` / `ext` / `kind` / `size` / `total` / `received` / `created_at` / `updated_at`。
  分片上传的会话表：`id` 就是前端拿到的 uid（24 位 hex），`received` 是逗号分隔的已收片号；
  分片本体在 `uploads/.parts/<uid>/<片号>.part`。
- **captchas**：`token`（主键，24 位 hex）/ `code`（答案，只在服务端）/ `tries`（已答错次数）/
  `created_at`（Unix 秒；旧库里 REAL 类型的行也能读）。图片接口按 `?t=<token>` 画；
  过期行在 `captcha::issue()` 里顺手清掉。
- **site_cfg**：键值表。站点标题 / 副标题 / 页脚 / 昵称 / 简介 / 联系方式 JSON（`author_contacts`）/ 友链 JSON（`author_links`）/
  `contacts_split`（旧 author_links 拆到联系方式的一次性标记）。键名与默认值见 `util::load_cfg()`。
  旧的 `owner_pass_hash` 已没有代码读取（口令机制整个取消），留着无害。
- **索引**：`idx_articles_created`、`idx_comments_article`、`idx_uploads_created`、
  `idx_upload_parts_updated`、`idx_captchas_created`。
- **无新表**：`:::charge` 的解锁状态不落库，走签名 cookie `petal_unlock`（见第 5 节第 13 条）。
- **并发**：全站一个 `Connection`，包在 `parking_lot::Mutex` 里，`busy_timeout` 5 秒；两个 listener 共用同一个 `Db`。
- **迁移**：`SCHEMA` 是 `CREATE TABLE IF NOT EXISTS` + `init()` 里的补列，**加表 / 加索引用它就够了**；
  改数据（图标名对齐之类）Rust 启动时不做，需要时手动 SQL 或跑旧的 `migrate.py`（依赖 Flask 版环境）。

## 5. 关键约定（改代码前先看）

1. **时间统一存 UTC**，格式 `YYYY-MM-DD HH:MM:SS`；展示时用 `util::fmt_dt()` 转东八区，
   反向用 `util::parse_created()`（`src/util.rs`）、模板里取 `input_dt()`。别在别处自己拼时间字符串。
   **创建 / 修改时间的语义**（需求如此，别改回去）：新建文章时 `created_at = updated_at = 现在`；
   存草稿不动 `updated_at`；在编辑页点「发布」才把 `updated_at` 刷成现在（= 修改时间）；
   文章页只在 `updated_at != created_at` 时显示「修改于 …」（`pages::article_page` 里的 `edited`）。
   **只有 `/manage` 手动改的时间能直接写进库**（`actions::api_manage_article` 收 `created` / `updated`，
   `created > updated` 时把 `updated` 顶成 `created`），其余任何路径都别接受用户自报的修改时间。
2. **首页筛选 / 标签 / 翻页 / 每页篇数全在前端**（`static/js/index.js`）：`pages::index` 一次把全部已发布文章给模板，
   之后不发任何请求。要加筛选维度就得同时改 `index.html`（卡片上的 `data-*` 属性）和 `index.js`（`matches()` 等）。
   多选标签时：命中标签数多的文章排前面，命中数相同再比置顶量；卡片上的置顶量
   （`data-pin`，可为 0 / 负数）每篇都显示。
   「每页 N 篇」是数字输入框，范围 1–200，**没有"全部"这一档**；越界由 `clampPer()` 夹紧。
3. **草稿对游客彻底隐身**：`status='draft'` 的文章在公网打开链接直接 404（`pages::article_page` 判断 `!owner`），
   且不进任何列表 / 统计。
4. **图标分三处，取值统一走函数，别手写 `<use href>`**：
   - `static/icons-local.svg`：站内 27 个（`util::LOCAL_ICONS`，选择器里排最前）→ `/static/icons-local.svg#名字`
   - `static/icons.svg`：380 个 iconfont `ic-*` → `/static/icons.svg#名字`
   - `templates/icons.html`：只剩 5 个界面图标，随页面内联 → `#名字`
   一律用模板函数 `post_icon(post)` 取名字、`post_icon_ref(name)` 取引用地址、`post_icon_sprites(posts)` 内联本页用到的
   （前两处**不**随每个页面下发；27 个水果要是又内联回去，每个页面白白多背 33KB）。
   `util::IconCache` 按 sprite 文件 mtime 缓存，改了 svg 立即生效。
5. **正文与评论渲染分开**：正文 `{{ text | md | safe }}`，评论用 `| md_comment`（严格净化：
   禁站外图片、强制 `rel`、收紧 class）。渲染结果都经过 `md::sanitize()` 白名单，别绕过。
   标题用 `| md_title` / `| md_title_text`（列表卡片套在 `<a>` 里，只能出纯文本，否则链接嵌套）。
6. **权限只有一个开关：`AppState::admin`（模板里是 `is_owner`）**，它不是用户状态，而是「这个 listener 是不是管理端」：
   - 公网 router 只注册游客路由；站长路由（`/write` `/drafts` `/manage` `/files` `/a/<id>/edit` `/admin`
     `/api/site` `/api/avatar` `/api/preview` `/api/manage/*` `/api/upload/*`）**根本没挂**，访问就是 404。
   - 管理端 router = 公网路由 + 上面这些，`is_owner` 恒 true，不需要任何口令 / 会话判断。
   - 写操作 handler 里还保留了 `if !st.admin { ... }` 的第二道闸（例如 `actions::api_site`、
     `comments::delete_comment`）；评论删除这条路由在两个 listener 上都注册了，靠 handler 里的
     `!st.admin → 404` 拦住，别以为「公网没有这条路由」。
   - 新增管理功能时：路由要加在 `web.rs` 的 `if st.admin` 块里，不要只靠 handler 判断。
7. **所有 POST 都要 CSRF 令牌**：会话是 HMAC 签名的 `pb_sess` cookie，CSRF 值存在会话里；
   表单放隐藏域 `_csrf`，fetch 放 `X-CSRF-Token` 头（`csrf_token()` 在模板里可取，
   `static/js/app.js` 的 `csrfToken()` 读 `<meta name="csrf-token">`）。
   校验函数是 `csrf_ok(headers, payload, sess)`：`src/actions.rs` 与 `src/upload.rs` **各有一份私有实现**
   （逻辑相同：头优先、再 `_csrf`，失败 400「安全校验失败，请刷新页面」）。新加表单 / 接口别忘了。
8. **验证码「一张表单一个 token」，答案只在服务端**：`captcha::issue(conn)` 往 `captchas` 表里
   存答案（token / code / tries / created_at），只把不透明 token 交给页面：隐藏域
   `captcha_token` + 图片 URL `/captcha.png?t=<token>`；`captcha::check(conn, token, value)` 按 token 查。
   **别再把 token 塞进 session**：会话里只能存「当前那一张」，同一浏览器多开一个文章页、
   浏览器预渲染 / 后台刷新就会把手里这张顶掉 —— 屏幕上是旧图、服务端已是新答案，怎么输都
   「验证码不正确」（这个 bug 就是这么来的）。答案落库还顺带解决进程重启把待填的图作废。
   有效期 1 小时（`TTL=3600`）、同一 token 最多试 `MAX_TRIES=5` 次、答对即删，**答错不立刻作废**
   （手滑重打同一张图就行）。`/api/captcha` 是「换一张」：发新 token，前端必须同时更新
   隐藏域和 `<img>`，只换图不换 token 等于把人往坑里推。
9. **限流**：`util::RateLimiter::ok(key, limit, window)`，进程内滑动窗口（key 超过 20000 个时整体清空）。
   评论同浏览器 15 秒冷却、同 IP 10 分钟 20 次**提交尝试**（`st.rates.ok("cmt:{ip}", 20, 600)` 必须排在
   `captcha::check()` **前面**：验证码是「答对才通过」，把限流放它后面，答错的请求一条都不计数，等于没限流）；
   `/captcha.png` 与 `/api/captcha` 共用「每浏览器 10 分钟 60 张」的额度（key 是 `captcha:{sid}`，
   `api::browser_id()` 取签名会话里的 sid，**不按 IP** —— 挂在反代 / 隧道后面时服务端看到的来源 IP 是全站同一个内网地址，
   按 IP 限流等于全站共用一个额度）。真实 IP 由 `util::ip_of()` 决定，默认**不信任** `X-Forwarded-For`。
   `util::UNLOCK_RATE` 是旧口令限流的遗留常量，当前没有路由使用 —— 要么别用，要么用之前先想清楚语义。
10. **CSP 收紧**（`src/web.rs` 的 `CSP` 常量，`security_headers` 每请求按 nonce 替换）：外链只放行 `cdn.jsdelivr.net`，
    `connect-src 'self'`。`script-src` **没有 `'unsafe-inline'`**：页首那段「先写主题再加载 CSS」的内联脚本靠
    **每请求一个 nonce** 放行（`session_mw` 里 `nonce = random_hex(12)`；模板里写 `nonce="{{ csp_nonce() }}"`）——
    **新加内联 `<script>` 忘了写 nonce 会被浏览器静默拦掉**。KaTeX 已改为本站资源
    （`static/vendor/katex/`，见 `base.html` / `editor.html`），所以现在站外资源是 0 个；
    如果以后再引 CDN，一律带 `integrity`（SRI）+ `crossorigin="anonymous"`，并同步 `CSP`。
    `CSP` 里的 `cdn.jsdelivr.net` 可以留着（KaTeX 迁走后再没用到）。
    `frame-src 'none'`、`media-src 'self'`：站内已不再内嵌 B 站 / YouTube / `<video>`，别再为嵌入播放器放开这两条。
    `style-src` 仍保留 `'unsafe-inline'`（模板里大量 `style="…"` 属性 + `theme_css()` 的 `<style>` 块，nonce 管不到属性）。
    新增外部资源必须同步改 CSP，否则会被浏览器拦掉。`is_https` 只在 `TRUST_PROXY=1` 时看 `X-Forwarded-Proto`，
    为真才加 HSTS。
11. **没有构建步骤**：改 JS/CSS 就是改文件。模板里的静态引用都带 `?v={{ asset_v }}`
    （`AppState::render()` 每次现算 `util::asset_v()`：取 `static/css`、`static/js` 的最新 mtime），
    改完普通刷新就生效；**新增静态引用也要带上**，否则浏览器会按 Last-Modified 做启发式缓存，看着像「改了没反应」。
    模板是**每次请求读文件**的（自定义 minijinja loader，顺带把 CRLF/CR 归一成 LF，保持与 Flask 版逐字节一致），
    改 `.html` 不用重启；改 `.rs` 必须重新编译，没有任何自动重载。
12. **入库的边界**：`blog.db` / `.secret_key` / `On_server/` / `uploads/` / `*.bak-*` / `target/` /
    `__pycache__/` 都被 `.gitignore` 忽略，**不要 `git add -f`**。数据库结构变更：改 `src/db.rs` 的 `SCHEMA`，
    并用 `init()` 里的 `add_column_if_missing` 给老库补列；Rust 版没有迁移框架，也没有需要保持同步的
    Python 建表语句。
13. **`:::charge` 的解锁凭证必须签名**（`session::charge_sig()` / `grant_charge()` / `charge_unlocked()`，
    渲染侧是 `pages::charge_unlocked_in_db()`）：在本页评论成功后往 cookie `petal_unlock` 里塞一条
    `文章id:评论id:HMAC(secret_key)`，最多 20 条、400 天有效（同一文章只保留最新一条）。
    cookie 是明文存在客户端的，**不签名就等于谁都能自己编一条「我评论过」**；
    渲染时还会回库确认那条评论确实还在（删掉评论 = 解锁失效）。管理端永远算解锁。
14. **上传只走 `/u/<路径>` 这一个出口，目录在 `uploads/`（不在 `static/` 里）**：静态目录会被按扩展名猜 MIME
    直接内联，一个 `.txt` 也可能被当页面渲染。现在只有图片 / 音频 / 视频内联，其余统一
    `Content-Disposition: attachment`。`util::UPLOAD_KINDS` 是**扩展名白名单**
    （`.html` / `.svg` / `.js` / `.xml` 一律不收），会内联的几类还要过 `upload::magic_type()` 文件头校验。
    要加新类型就改 `UPLOAD_KINDS`，别放开白名单。
    上传结果会记进 `uploads` 表（`/files` 页面用），但**落盘成功才算成功**：入库失败只是列表里
    少一条，不该让整次上传失败；反过来的幽灵条目由 `upload::sync_uploads()` 清掉。
15. **`src/md.rs` 的每个「保护类」都要占一段独立的私有代理字符**（文件顶部常量）：
    `M_BEGIN/M_END` = `\uE000/\uE001` 数学、`C_BEGIN/C_END` = `\uE002/\uE003` 行内代码、
    `H_BEGIN/H_END` = `\uE004/\uE005` 容器、`K_BEGIN/K_END` = `\uE006/\uE007` cute-table、
    `V_BEGIN/V_END` = `\uE008/\uE009` 视频 / 文件卡片。**加新语法时一定要挑一段没人用的**——
    `split_containers()`（容器）和 `protect()`（行内）是**两个各自从 0 开始计数的 `TokenStore`**，
    共用同一段字符时第 0 个容器会和第一个行内块生成完全相同的 token，回填时后者被顶掉
    （实测过一次：带视频的文章里 `:::charge` 整块消失）。渲染入口会先把用户输入里的 U+E000~U+E009 删掉，
    所以这些字符不能当正文用。

## 6. 常见改动落在哪里

| 想做的事 | 改哪里 |
| --- | --- |
| 加 / 改接口、路由、权限 | `src/web.rs` 的 `router()`（游客路由写在上面，站长路由写进 `if st.admin` 块）；`src/pages.rs` / `src/actions.rs` / `src/comments.rs` / `src/upload.rs` 里加 handler |
| 改鉴权 / 会话 / CSRF / 解锁 cookie | `src/session.rs`（`Session::load` / `encode` / `charge_*`）、`src/web.rs` 的 `session_mw`、`src/actions.rs` 与 `src/upload.rs` 的 `csrf_ok` |
| 改限流窗口 / 阈值 | `src/util.rs` 常量 `COMMENT_RATE` / `COMMENT_COOLDOWN` / `CAPTCHA_RATE` 与 `RateLimiter::ok` 的调用点（`src/comments.rs`、`src/api.rs`） |
| 改 Markdown / LaTeX 语法或净化白名单 | `src/md.rs`（`split_containers` / `protect` / `sanitize` / `heading_anchors`），并同步 README 的语法清单 |
| 改首页卡片、过滤条、翻页区 | `templates/index.html` + `static/js/index.js` + `static/css/style.css` |
| 改编辑器界面与交互 | `templates/editor.html` + `static/js/editor.js` |
| 改配色 / 主题档位 | `static/css/style.css` 的 CSS 变量；暗黑 / 护眼各有一整块 `html[data-theme="..."]` 变量。护眼档是**整套米黄纸底色 + 底图层换米黄纱**，不是只叠一层暖色盖层（盖层压不了亮度，白面板还是白的）；想让主色跟着背景图走则开 `THEME_FROM_BG=1`（取色在 `src/theme.rs`） |
| 加图标 | 站内那 27 个加进 `static/icons-local.svg` + `src/util.rs` 的 `LOCAL_ICONS`；iconfont 的丢进 `static/icons.svg`；纯界面图标放 `templates/icons.html`（三处都自动识别，按 mtime 缓存） |
| 改站点文案 / 昵称 / 链接的默认值 | `src/util.rs` 的 `load_cfg()` 与 `templates/author_col.html`；保存入口 `src/actions.rs` 的 `api_site()` |
| 加 / 改扩展语法（视频、文件卡片、`:::charge` 之类） | `src/md.rs`：行内指令加在 `protect()` 那一套里，容器加在 `split_containers()`；**新占一段私有代理字符**（第 5 节第 15 条），并同步 README 的语法清单 |
| 改图片缩放 / 灯箱 | `static/css/style.css` 的 `.md-body img` 与 `.img-zoom*` + `static/js/app.js` 的 `bindImageZoom()` |
| 改验证码外观 / 字符集 | `src/captcha.rs`（`ALPHABET` / `LEN` / `TTL` / `MAX_TRIES` + 画图流程） |
| 改上传的类型限制 | `src/util.rs` 的 `UPLOAD_KINDS` / `upload_kind()` + `src/upload.rs` 的 `magic_type()`（**没有总大小上限**，别再加 MAX_UPLOAD*）；前端在 `static/js/uploader.js` |
| 改分片上传协议 | `src/upload.rs` 的 `init` / `chunk` / `complete` / `abort` + `src/util.rs` 的 `CHUNK_SIZE` / `MAX_CHUNK` 与 `upload_parts` 表；前端 `static/js/uploader.js` |
| 改时间语义 / 后台批量改文章 | `src/actions.rs` 的 `write_article()` / `edit_article()` / `publish_article()` / `api_manage_article()` + `templates/manage.html` / `static/js/manage.js` |
| 改原题传送门 / 标题题号链接 | `src/actions.rs` 的 `clean_problem_url()` + `src/pages.rs` 的 `problem_id()`（在 `article_page()` 里算 `post.problem`）+ `templates/article.html` 的 `.art-portal`；标题渲染用 `md::title_html()` / `title_text()` |
| 改标题锚点 / 目录 | `src/md.rs` 的 `slugify()` / `heading_anchors()` / `outline()`（锚点 id 形如 `h-标题`，净化白名单在 `sanitize` 里）+ `templates/article.html` 的 `.art-toc` |
| 改上传页 /files | `templates/uploads.html` + `static/js/uploads.js` + `src/upload.rs` 的 `files_page()` / `delete_upload()` / `sync_uploads()`；`uploads` 表在 `src/db.rs` 的 `SCHEMA` 里 |
| 改评论 IP 显示 / 归属地 | `src/util.rs` 的 `mask_ip()` / `ip_of()`、`src/geo.rs` 的 `lookup()`、`src/pages.rs` 的 `thread_comments(owner)` + `templates/article.html` 的 `.cmt-ip`；归属地走 pconline（中文省市 + 运营商），备用 ip-api（运营商是英文） |
| 改 `:::charge` 的解锁规则 | `src/session.rs` 的 `charge_unlocked()` / `grant_charge()` + `src/pages.rs` 的 `charge_unlocked_in_db()` + `md::render(ctx)` 的 `MdCtx.charge` |
| 改错误页 / 413 兜底 | `src/state.rs` 的 `AppError`、`templates/error.html`、`src/web.rs` 的 `too_large()` 与 `DefaultBodyLimit` |
| 改部署 / 端口 | `src/config.rs`、`src/main.rs`、`Dockerfile`、`update.sh`（三者端口要一起看：镜像 `EXPOSE` / `ENV` 与脚本的 `-p`） |

## 7. 测试与改动检查清单

```bash
cargo build --release     # 必须过；有警告也顺手清掉
cargo test                # 16 个单元测试，全过
```

单元测试目前覆盖（`cargo test` 的真实清单）：

- `src/captcha.rs`（5 个）：NFKC + 大写归一、发码 → 取图 → 答对即删的往返、答错累计到 5 次作废、
  旧库 REAL 类型 `created_at` 兼容、过期 token 被删。
- `src/geo.rs`（7 个，其中 1 个 `#[tokio::test]`）：私有 / 公网地址判定、IP 掩码、省市后缀裁剪、
  pconline GBK 响应解码、拼装格式与旧实现一致、成功 / 失败两档 TTL、内网查询不发网络请求。
- `src/theme.rs`（4 个）：真实 `static/bg.jpg` 能产出 `:root{…}` 且 11 个变量齐全、
  文件缺失 / 损坏返回空串、纯灰图走中性兜底、HSV 换算已知值。

**`src/md.rs` 与 `src/util.rs` 目前没有单元测试**，动这两块只能靠下面的手测清单（尤其是渲染顺序与 token 回填）。

改完请自己起服务手测（**两个端口都要开**）：

- [ ] `cargo build --release` 与 `cargo test` 都过；启动日志里两个地址、`debug=off` 符合预期。
- [ ] 8848 与 57773 都能打开首页；8848 的顶栏**没有**「管理 / 上传 / 草稿箱 / 写文章」，57773 有。
- [ ] 公网侧 404：`curl -o /dev/null -w '%{http_code}\n' http://127.0.0.1:8848/write` 以及 `/drafts` `/manage`
      `/files` `/admin` `/api/site` `/api/upload/init` 都应返回 404；`/admin` 在 57773 上应 302 到 `/manage`。
- [ ] 首页：文章列表、过滤三连（**「不显示不安全」默认勾选**）、标签 chips、翻页、**每页篇数手输**（输 1 / 6 / 200 / 999 / 清空 / 非数字）都正常。
- [ ] 游客访问草稿链接 → 404；管理端能打开同一篇草稿。
- [ ] 发文 / 改文 / 存草稿 / 发布草稿 / 删除；评论 + 回复 + 删除 + 验证码（**故意输错验证码：名字和正文必须原样还在，只换一张图**；再开一个文章页，两边各填各的验证码都能过）。
- [ ] `:::charge`：游客页面里**搜不到里面的正文**（查看源码也没有）；在公网评论成功后同浏览器立刻可见；把那条评论删掉（管理端）又变回锁着。
- [ ] 扩展语法：`~luogu+P1001` / `~luoguP1001` 出题目链接（标题里也出）；题解文章填了原题链接（或标题写了题号）时文章顶部有「原题传送门」；`~[标题](任意地址)` 只出外链卡片（**不再内嵌视频 / iframe**）；`*[文件名](地址)` 点得动。
- [ ] 标题 `#` 锚点：正文里每个标题都有 hover 才显示的 `#`，点了 URL 带上 `#h-…`；两个及以上标题的文章页顶部有目录（`article.html` 里判 `outline | length > 1`）。
- [ ] 时间：新建文章显示「创建于」，文章页**没有**「修改于」；去编辑页改完点发布，才出现「修改于」。
- [ ] `/manage`：改置顶量 / 创建时间 / 修改时间 / 状态并保存，刷新后仍在；把修改时间改早于创建时间会被顶成创建时间。
- [ ] 上传大文件（>8MB）不报错、有进度条；中途关掉浏览器重传同一个文件会从断点续；文件名保持原名，同名自动加 (2)。
- [ ] 上传：图片 / 视频 / 文档各传一个（编辑页右侧拖放区 / `/files` 都试）；**在编辑区直接粘贴截图**会自动上传并插入 Markdown；`.html` / `.svg` / 改名的假图片都被拒。
- [ ] `/files`：拖拽 / 选择 / 粘贴都能传；结果卡片给得出 Markdown 与直链；列表按类型筛选、分页、删除都正常（删完磁盘上也没了）。
- [ ] 评论 IP：公网页面源码里只有 `60.**.**.67` + 归属地（搜不到完整地址）；管理端能看到完整 IP；内网地址显示「内网」。
- [ ] 正文图片不透明、按屏幕缩放，点一下能进灯箱（滚轮 / 拖动 / Esc）。
- [ ] 手机宽度下布局不炸（顶栏、3:1 分栏、编辑器、文件卡片、管理页）。
- [ ] 改了 `.rs` 后确认是**重新编译**过的二进制在跑（`cargo build --release`；别拿旧 `target/` 里的产物测）。
- [ ] 改动后确认 `git status` 里没有 `blog.db` / `.secret_key` / `__pycache__` / `uploads/` / `target/` / `*.bak-*`。

### 已知遗留（改到附近时顺手清理，别当新 bug 再报一遍）

- `comments::delete_comment` 的路由在 `web.rs` 里挂在公网 router 上（不只管理端），靠 handler 里
  `!st.admin → 404` 拦住；更干净的做法是把它挪进 `if st.admin` 块。
- `util::UNLOCK_RATE` 已经没有调用点（旧口令限流遗留）。
- `src/captcha.rs` / `src/theme.rs` / `src/geo.rs` 文件头的 `#![allow(dead_code)]` 注释还写着
  「路由层还没接上」，实际都已被路由调用，注释过期。
- `templates/admin.html` 已不再被渲染（`/admin` 现在 302 到 `/manage`）。

## 8. 收尾

所有目标做完并经过用户验证玩后，推送到 GitHub。
