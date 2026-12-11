# AGENTS.md —— 樱羽小筑 · Petal Blog

给在这个仓库里干活的人（和 AI）看的说明：项目是什么、每个文件干什么、改代码要守哪些约定。
**每次动代码前先扫一眼「关键约定」和「改动检查清单」两节。**

---

## 1. 项目是什么

一个**个人博客**：Flask + SQLite 单体应用，无账号系统，毛玻璃 + 樱花粉主题。

- **后端**：Flask 3（`app.py` 一个文件装下所有路由），单文件 SQLite 数据库 `blog.db`。
- **前端**：原生 HTML/CSS/JS（**不用任何前端框架、没有构建步骤**），Jinja2 模板 + 少量 vanilla JS。
- **Markdown / LaTeX**：渲染语义对齐「洛谷 Markdown 格式手册」，实现在 `md_math.py`。
- **权限模型**：没有注册登录。站长在 `/admin` 自己设一个口令，解锁后写文章 / 编辑作者栏 / 管评论；
  游客只填「名字 + 图形验证码」就能评论。
- **入口**：`http://0.0.0.0:8848`（端口可用 `PORT` 改），调试模式**默认关**（`DEBUG=1` 才开）。

## 2. 快速开始

```bash
pip install -r requirements.txt    # Flask / Markdown / Pillow
python app.py                      # 监听 0.0.0.0:8848，debug 默认关（本地开发设 DEBUG=1 才有自动重载）
```

打开 <http://127.0.0.1:8848>，先访问 <http://127.0.0.1:8848/admin> 设置站长口令（≥6 位），
之后顶栏才会出现「写文章」「草稿箱」。

要开调试（本地开发用；线上**别开**，出错页会把堆栈直接给访客看）：

```bash
DEBUG=1 python app.py                        # Linux / macOS
${env:DEBUG="1"}; python app.py               # PowerShell
set DEBUG=1 && python app.py                 # cmd
```

### 环境变量一览

| 变量 | 默认 | 作用 |
| --- | --- | --- |
| `DEBUG` | **关** | 调试开关：自动重载 + 出错页显示堆栈。不设、或设成 `0` / `false` / `no` / `off`（大小写不敏感）都算关；**要开就设 `DEBUG=1`**。见 `app.py` 顶部的 `DEBUG` 常量 |
| `PORT` | `8848` | 监听端口 |
| `SECRET_KEY` | 无 | 会话签名密钥。不设则读仓库根目录的 `.secret_key`，文件不存在就自动生成一个 |
| `THEME_FROM_BG` | 关 | 设 `1` 时由 `theme.py` 从 `static/bg.jpg` 提取主体色，覆盖手写配色 |
| `TRUST_PROXY` | 关 | 设 `1` 才信任 `X-Forwarded-For` / `X-Forwarded-Proto`（**只有部署在自有反代之后才能开**，否则所有限流形同虚设） |
| `PROXY_HOPS` | `1` | 可信代理跳数，配合 `TRUST_PROXY` 使用 |

## 3. 目录结构与每个文件的职责

```
app.py               Flask 后端：全部路由 + 配置 + 图标 + 验证码 + 限流 + 安全头。
                     它是全站唯一的路由入口，改动前先读文末的模块结构注释。
md_math.py           Markdown + LaTeX 渲染管线：洛谷语法（折叠框 / 三线表 / 代码行号 /
                     题记 / cute-table / anti-ai 水印…）+ 本站扩展语法（~luogu+题号 / ~luogu题号 题目链接、
                     标题里也认（title_html() / title_text()）、
                     ~[]() 外链卡片、*[]() 文件卡片、:::charge 评论解锁）+ KaTeX 公式 +
                     标题锚点 / 目录（_heading_anchors() / outline()）+ HTML 白名单净化。
                     渲染顺序、私有代理字符表、以及「新语法必须另占一段代理字符」的
                     原因都写在文件头 docstring 里 —— 动这块前**务必先读**。
theme.py             从 static/bg.jpg 逐像素 HSV 取主色相族，生成一整套 CSS 变量
                     （THEME_FROM_BG=1 时启用；app.py 按文件 mtime 缓存结果）。
migrate.py           一次性数据迁移脚本（幂等、可重复跑、跑完可删）：老图标名对齐
                     （icon-peach → icon-taozi、失效图标 → icon-sakura）+ 清理账号系统
                     时代的残留表/配置。跑前自动留 <库名>.bak-<时间戳>。用法见文件头。
requirements.txt     依赖清单：Flask==3.0.0 / Markdown==3.10 / Pillow>=10.0。
README.md            面向使用者的说明（运行方式、功能、图标、数据与升级、安全）。
AGENTS.md            本文件：面向维护者的结构说明与约定。
blog.db              本地 SQLite 数据库（**不进版本库**，启动时自动建表）。
.secret_key          自动生成的会话密钥（**不进版本库**）。
On_server/           服务器上那份数据库及其备份（**不进版本库**），供本地对照排查。

templates/           Jinja2 模板（服务端渲染；除 editor.html 外都 extends base.html）
  base.html          全站骨架：<head>、主题预设脚本、图标 sprite、花瓣 canvas、顶栏
                     （主题三档切换 + 管理 / 上传 / 草稿箱 / 写文章）、toast 容器、公共脚本引入。
                     站点 / 作者栏的「最近文章」列表已删（需求如此，别再塞回来）。
  icons.html         内联 sprite：**只剩 5 个界面图标**（icon-sun / eye / moon / pen / close），
                     每个页面都 include，所以这些图标可以直接 <use href="#名字">。
                     文章标题用的那 27 个已经搬到 static/icons-local.svg（见下）。
  index.html         首页：过滤条（不安全 / 负能量 / 非学术 + 标签 chips）、文章卡片列表、
                     空状态、底部翻页 + 「每页 N 篇」数字输入框（**可手输，1–200，没有"全部"**）。
  article.html       文章页：标题 / 图标 / 元信息 / 正文（md 渲染）/ 评论区（多级回复、
                     验证码、站长删除按钮）/ 站长编辑入口。
  editor.html        发文 / 改文页（洛谷风格全屏编辑器，独立页面不继承 base）：
                     **没有顶部工具条**，左右双栏 + 右侧文章设置（摘要、标签、置顶量、
                     发布时间、过滤标记、图标搜索、「图片 / 文件」上传卡、存草稿）。
                     逻辑在 static/js/editor.js，分片上传在 static/js/uploader.js。
  manage.html        后台管理页 /manage（仅站长）：每篇文章一行，可直接改置顶量 /
                     创建时间 / 修改时间 / 状态，或跳去编辑。逻辑在 static/js/manage.js。
  drafts.html        草稿箱：仅站长可见，列出草稿并可继续编辑 / 发布 / 删除。
  uploads.html       上传页 /files：拖拽 / 选择 / 粘贴上传 + 已上传列表（缩略图、筛选、
                     分页、复制 Markdown / 直链、删除）。逻辑在 static/js/uploads.js。
  admin.html         管理入口 /admin：设口令 / 输口令解锁 / 改口令 / 锁定。
  author_col.html    首页右侧作者栏（3:1 分栏的 1）：头像、昵称、简介、联系方式、友链、数据统计。
  author_edit_modal.html  站长专用的「编辑作者栏 / 站点」弹窗（base.html 里按 is_owner 引入）。
  error.html         404 / 400 / 403 / 413 / 500 的统一样式错误页。

static/
  css/style.css      全站样式：CSS 变量、三档主题（浅色 / 护眼 / 暗黑）、毛玻璃面板、
                     直角与虚线分隔、首页卡片、编辑器、评论区、弹窗、翻页等。
  js/petals.js       花瓣粒子 canvas（1300 片自下而上飘动，鼠标附近被吸附绕转；
                     尊重 prefers-reduced-motion）。
  js/app.js          全站公共脚本：toast、带 CSRF 头的 fetch 封装、KaTeX 客户端渲染、
                     代码块复制、删除确认、作者栏编辑弹窗、验证码刷新、评论回复框。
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
  icons-local.svg   站内那 27 个图标（24 水果 + 樱花 / 彩虹 / 四叶草，约 33KB）。
                     19 个取自 Twemoji（CC-BY 4.0，README 里有署名，别删）；
                     火龙果/荔枝/榴莲/龙眼/山竹/石榴/西梅/柿子 8 个没有对应 emoji，同画风自绘。
                     viewBox 统一 0 0 36 36，只含 <symbol>，不放 <script> / 事件属性。
  bg.jpg             背景图（同时是 THEME_FROM_BG 取色来源）。
  avatar.png         博主头像：**固定就这一个文件**，上传即覆盖，不存路径。
  favicon.svg        站点图标 + 顶栏 logo（favicon-dark.svg 是暗色主题的蓝色版）。
  sakura.svg         空状态插画（首页无文章 / 筛选无结果；sakura-dark.svg 暗色蓝色版）。
  note.svg           草稿箱空状态插画（note-dark.svg 暗色蓝色版）。
                     三张 -dark 版由 CSS 的 .theme-light-only / .theme-dark-only 按 data-theme 切换。

uploads/             站长上传的附件（YYYY/MM/<原文件名>.<ext>，**不进版本库**）：**不再用随机名**，
                     同名自动加 (2)、(3)…；原文件名会清洗路径分隔符 / 控制字符 / Windows 保留名。
                     分片暂存在 uploads/.parts/<uid>/（启动与 init 时清过期目录）。
                     **刻意放在 static/ 之外**：静态目录会被 Flask 按扩展名猜 MIME 直接内联，
                     放外面才能统一走 /u/<路径> 这个受控出口（普通附件强制下载，支持 Range）。
```

## 4. 数据模型（`app.py` 里的 `SCHEMA`，启动时幂等建表）

- **articles**：`id` / `title` / `summary` / `content_md` / `tags`（CSV，最多 12 个、每个 ≤20 字）/
  `pin`（置顶量 -999–999，可为负数，越小越靠后）/ `status`（`published` | `draft`）/ `flags`（CSV：unsafe, negative, nonacademic）/
  `icon`（图标名，空 = 用默认 `icon-sakura`）/ `problem_url`（题解文章的原题链接，空 = 不显示传送门）/
  `views` / `created_at` / `updated_at`。新列由 `init_db()` 里的 `ALTER TABLE` 补（`CREATE TABLE IF NOT EXISTS` 不会加列）。
- **comments**：`id` / `article_id` / `parent_id`（0 = 顶层）/ `author_name` / `ip` / `content` / `created_at`。
  展示时由 `_thread_comments()` 拍平成「顶层 + 其下所有回复」两级；`ip` 由 `ip_of()` 在提交时写入，
  `ip_geo` 是「中国 山东济南联通」这种归属地（提交时查一次，查不到留空、内网记「内网」）。
  页面上的 IP 是**半隐藏**的：游客只看到 `60.**.**.67` + 归属地（`mask_ip()` / `ip_geo()`），
  **完整 IP 只有站长那份 HTML 里有**（`_thread_comments(owner=…)` 在服务端就决定，不是前端裁剪，
  也不走任何接口）；站长页面额外带 `Cache-Control: no-store, private`。
- **uploads**：`id` / `rel`（相对 `uploads/` 的路径，唯一）/ `name`（原始文件名）/ `ext` /
  `kind`（image / video / audio / file）/ `size` / `created_at`。`/files` 页面靠它列出历史附件；
  老库启动时 `SCHEMA` 会自动补这张表，目录里已有的文件由 `_sync_uploads()` 补录。
- **upload_parts**：`id` / `name` / `ext` / `size` / `total` / `received` / `created_at` / `updated_at`。
  分片上传的会话表：`id` 就是前端拿到的 uid（24 位 hex），`received` 是逗号分隔的已收片号；
  分片本体在 `uploads/.parts/<uid>/<片号>.part`，超过 `PART_TTL`（3 天）的会话由 `_gc_parts()` 清掉。
- **captchas**：`token`（主键，随机不透明串）/ `code`（答案，只在服务端）/ `tries`（已答错次数）/
  `created_at`（Unix 秒）。每渲染一次文章页发一行，图片接口按 `?t=<token>` 画；过期行在
  `captcha_issue()` 里顺手清掉，不需要单独跑迁移。
- **无新表**：`:::charge` 的解锁状态不落库，走签名 cookie `petal_unlock`（见第 5 节第 13 条）。
- **site_cfg**：键值表。站点标题 / 副标题 / 页脚 / 昵称 / 简介 / 联系方式 JSON（`author_contacts`）/ 友链 JSON（`author_links`）/
  `contacts_split`（旧 author_links 拆到联系方式的一次性标记）/ `owner_pass_hash`（站长口令哈希）。
  忘记口令：删掉 `owner_pass_hash` 这一行即可重设。

## 5. 关键约定（改代码前先看）

1. **时间统一存 UTC**，格式 `YYYY-MM-DD HH:MM:SS`；展示时用 `fmt_dt()` 转东八区，
   反向用 `parse_created()` / 模板全局 `input_dt()`。别在别处自己拼时间字符串。
   **创建 / 修改时间的语义**（需求如此，别改回去）：新建文章时 `created_at = updated_at = 现在`；
   存草稿不动 `updated_at`；在编辑页点「发布」才把 `updated_at` 刷成现在（= 修改时间）；
   文章页只在 `updated_at != created_at` 时显示「修改于 …」（`post["edited"]`）。
   **只有 `/manage` 手动改的时间能直接写进库**（`POST /api/manage/<id>` 收 `created` / `updated`），
   其余任何路径都别接受用户自报的修改时间。
2. **首页筛选 / 标签 / 翻页 / 每页篇数全在前端**（`static/js/index.js`）：服务端 `index()`
   一次把全部已发布文章给模板，之后不发任何请求。要加筛选维度就得同时改
   `index.html`（卡片上的 `data-*` 属性）和 `index.js`（`matches()` 等）。
   多选标签时：命中标签数多的文章排前面，命中数相同再比置顶量；卡片上的置顶量
   （`data-pin`，可为 0 / 负数）每篇都显示。
   「每页 N 篇」是数字输入框，范围 1–200，**没有"全部"这一档**；越界由 `clampPer()` 夹紧。
3. **草稿对游客彻底隐身**：`status='draft'` 的文章游客打开链接直接 404，且不进任何列表 / 统计。
4. **图标分三处，取值统一走函数，别手写 `<use href>`**：
   - `static/icons-local.svg`：站内 27 个（`LOCAL_ICONS`，选择器里排最前）→ `/static/icons-local.svg#名字`
   - `static/icons.svg`：380 个 iconfont `ic-*` → `/static/icons.svg#名字`
   - `templates/icons.html`：只剩 5 个界面图标，随页面内联 → `#名字`
   一律用 `post_icon()` 取名字、`post_icon_ref()` 取引用地址、`post_icon_sprites()` 内联本页用到的
   （前两处**不**随每个页面下发；27 个水果要是又内联回去，每个页面白白多背 33KB）。
5. **正文与评论渲染分开**：正文 `{{ text | md | safe }}`，评论用 `| md_comment`（严格净化：
   禁站外图片、强制 `rel`、收紧 class）。渲染结果都经过 `md_math.sanitize()` 白名单，别绕过。
6. **权限只有一个开关**：`session["owner"]`（`owner_unlocked()`）。写操作 / 接口入口一律
   先调 `_required_owner()`：页面未解锁跳 `/admin`，接口返回 403 JSON。
7. **所有 POST 都要 CSRF 令牌**：`_csrf_protect` 是全局 before_request，表单放隐藏域
   `_csrf`，fetch 放 `X-CSRF-Token` 头（`csrf_token()` 在模板里可取）。新加表单别忘了。
8. **验证码「一张表单一个 token」，答案只在服务端**：`captcha_issue()` 往 `captchas` 表里
   存答案（token / code / tries / created_at），只把不透明 token 交给页面：隐藏域
   `captcha_token` + 图片 URL `/captcha.png?t=<token>`；`captcha_ok(token, value)` 按 token 查。
   **别再把 token 塞进 session**：会话里只能存「当前那一张」，同一浏览器多开一个文章页、
   浏览器预渲染 / 后台刷新就会把手里这张顶掉 —— 屏幕上是旧图、服务端已是新答案，怎么输都
   「验证码不正确」（这个 bug 就是这么来的）。答案落库还顺带解决进程重启把待填的图作废。
   有效期 1 小时、同一 token 最多试 `CAPTCHA_MAX_TRIES`（5）次、答对即删，**答错不立刻作废**
   （手滑重打同一张图就行）。`/api/captcha` 是「换一张」：发新 token，前端必须同时更新
   隐藏域和 `<img>`，只换图不换 token 等于把人往坑里推。
9. **限流**：`rate_ok()` 进程内滑动窗口。评论同浏览器 15 秒冷却、同 IP 10 分钟 20 次
   **提交尝试**（`rate_ok("cmt", …)` 必须排在 `captcha_ok()` **前面**：验证码是「答对才通过」，
   把限流放它后面，答错的请求一条都不计数，等于没限流）；`/captcha.png` 与 `/api/captcha`
   共用「每浏览器 10 分钟 60 张」的额度（`_browser_id()`，不按 IP —— 挂在反代 / 隧道后面时
   服务端看到的来源 IP 是全站同一个内网地址，按 IP 限流等于全站共用一个额度）；
   解锁口令同 IP 10 分钟 8 次。真实 IP 由 `ip_of()` 决定，默认**不信任** `X-Forwarded-For`。
10. **CSP 收紧**（`app.py` 的 `CSP` 常量）：外链只放行 `cdn.jsdelivr.net`，`connect-src 'self'`。
    `script-src` **没有 `'unsafe-inline'`**：页首那段「先写主题再加载 CSS」的内联脚本靠
    **每请求一个 nonce** 放行（`_csp_nonce()`；模板里写 `nonce="{{ csp_nonce() }}"`）——
    **新加内联 `<script>` 忘了写 nonce 会被浏览器静默拦掉**。站外资源一律带 `integrity`
    （SRI）+ `crossorigin="anonymous"`，见 `base.html` / `editor.html` 的 KaTeX。
    `frame-src 'none'`、`media-src 'self'`：站内已不再内嵌 B 站 / YouTube / `<video>`，
    别再为嵌入播放器放开这两条。
    `style-src` 仍保留 `'unsafe-inline'`（模板里大量 `style="…"` 属性 + `theme_css()` 的
    `<style>` 块，nonce 管不到属性）。新增外部资源必须同步改 CSP，否则会被浏览器拦掉。
11. **没有构建步骤**：改 JS/CSS 就是改文件。模板里的静态引用都带 `?v={{ asset_v }}`（`_asset_v()` 取 static/css、static/js 的最新 mtime），改完普通刷新就生效；**新增静态引用也要带上**，否则浏览器会按 Last-Modified 做启发式缓存，看着像「改了没反应」。
    Python 侧默认**不会**自动重载（`DEBUG` 默认关），本机开发要么设 `DEBUG=1`，要么改完手动重启。
12. **入库的边界**：`blog.db`、`.secret_key`、`On_server/`、`uploads/`、`*.bak-*`、`__pycache__/` 都被
    `.gitignore` 忽略，**不要 add -f**。数据库结构变更：`SCHEMA` 是 `CREATE TABLE IF NOT EXISTS`，
    启动时 `init_db()` 会幂等地把新表补齐，**加表 / 加索引用它就够了**；`migrate.py` 只负责
    改数据的老数据（图标名对齐、清历史残留），改列名 / 改列类型这种才需要往它里面加一段。
13. **`:::charge` 的解锁凭证必须签名**（`_charge_sig()` / `_grant_charge()` / `charge_unlocked()`）：
    在本页评论成功后往 cookie `petal_unlock` 里塞一条 `文章id:评论id:HMAC(secret_key)`，
    最多 20 条、一年有效。cookie 是明文存在客户端的，**不签名就等于谁都能自己编一条「我评论过」**；
    渲染时还会回库确认那条评论确实还在（删掉评论 = 解锁失效）。站长永远算解锁。
14. **上传只走 `/u/<路径>` 这一个出口，目录在 `uploads/`（不在 `static/` 里）**：静态目录会被 Flask
    按扩展名猜 MIME 直接内联，一个 `.txt` 也可能被当页面渲染。现在只有图片 / 音频 / 视频内联，
    其余统一 `Content-Disposition: attachment`。`UPLOAD_KINDS` 是**扩展名白名单**
    （`.html` / `.svg` / `.js` / `.xml` 一律不收），会内联的几类还要过 `_magic_type()` 文件头校验。
    要加新类型就改 `UPLOAD_KINDS`，别放开白名单。
    上传结果会记进 `uploads` 表（`/files` 页面用），但**落盘成功才算成功**：入库失败只是列表里
    少一条，不该让整次上传失败；反过来的幽灵条目由 `_sync_uploads()`（每次打开 /files 跑一次）清掉。
15. **`md_math._TokenStore` 的每个「类」都要占一段独立的私有代理字符**：`\uE000/\uE001` 数学、
    `\uE002/\uE003` 行内代码、`\uE004/\uE005` 容器、`\uE006/\uE007` cute-table、
    `\uE008/\uE009` 视频 / 文件卡片。**加新语法时一定要挑一段没人用的**——`md_render` 里
    `_split_containers`（容器）和 `protect`（行内）是**两个各自从 0 开始计数的 `_TokenStore`**，
    共用同一段字符时第 0 个容器会和第一个行内块生成完全相同的 token，回填时后者被顶掉
    （实测过一次：带视频的文章里 `:::charge` 整块消失）。

## 6. 常见改动落在哪里

| 想做的事 | 改哪里 |
| --- | --- |
| 加 / 改接口、路由、权限、限流 | `app.py`（路由集中在「页面」「文章发布 / 编辑 / 删除」「评论」「管理入口」等分区） |
| 改 Markdown / LaTeX 语法或净化白名单 | `md_math.py`（并同步 README 的语法清单） |
| 改首页卡片、过滤条、翻页区 | `templates/index.html` + `static/js/index.js` + `static/css/style.css` |
| 改编辑器界面与交互 | `templates/editor.html` + `static/js/editor.js` |
| 改配色 / 主题档位 | `static/css/style.css` 的 CSS 变量；暗黑 / 护眼各有一整块 `html[data-theme="..."]` 变量。护眼档是**整套米黄纸底色 + 底图层换米黄纱**，不是只叠一层暖色盖层（盖层压不了亮度，白面板还是白的）；想让主色跟着背景图走则开 `THEME_FROM_BG=1` |
| 加图标 | 站内那 27 个加进 `static/icons-local.svg` + `app.py` 的 `LOCAL_ICONS`；iconfont 的丢进 `static/icons.svg`；纯界面图标放 `templates/icons.html`（三处都自动识别，按 mtime 缓存） |
| 改站点文案 / 昵称 / 链接的默认值 | `app.py` 的 `load_cfg()` 与 `templates/author_col.html` |
| 加 / 改扩展语法（视频、文件卡片、`:::charge` 之类） | `md_math.py`：行内指令加在 `_substitute_media` 那一套里，容器加在 `_render_container`；**新占一段私有代理字符**（第 5 节第 15 条），并同步 README 的语法清单 |
| 改图片缩放 / 灯箱 | `static/css/style.css` 的 `.md-body img` 与 `.img-zoom*` + `static/js/app.js` 的 `bindImageZoom()` |
| 改上传的类型限制 | `app.py` 的 `UPLOAD_KINDS` / `_magic_type()`（**没有大小上限**，别再加 MAX_UPLOAD*）；前端在 `static/js/uploader.js`（分片、进度、续传） |
| 改分片上传协议 | `app.py` 的 `/api/upload/init|chunk|complete|abort` + `CHUNK_SIZE` / `MAX_CHUNK` / `upload_parts` 表；前端 `static/js/uploader.js` |
| 改时间语义 / 后台批量改文章 | `app.py` 的 `write_article()` / `edit_article()` / `api_manage_article()` + `templates/manage.html` / `static/js/manage.js` |
| 改原题传送门 / 标题题号链接 | `app.py` 的 `_clean_problem_url()` / `_problem_id()`（`article()` 里算 `post["problem"]`）+ `templates/article.html` 的 `.art-portal`；标题渲染用 `md_math.title_html()` / `title_text()`，模板里是 `| md_title` / `| md_title_text`（列表卡片套在 `<a>` 里，只能出纯文本，否则链接嵌套） |
| 改标题锚点 / 目录 | `md_math.py` 的 `_slugify()` / `_heading_anchors()` / `outline()`（锚点 id 形如 `h-标题`，净化白名单 `_HEADING_ID`）+ `templates/article.html` 的 `.art-toc` |
| 改上传页 /files | `templates/uploads.html` + `static/js/uploads.js` + `app.py` 的 `uploads_page()` / `delete_upload()` / `_sync_uploads()`；`uploads` 表在 `SCHEMA` 里 |
| 改评论 IP 显示 / 归属地 | `app.py` 的 `mask_ip()` / `ip_geo()` / `_thread_comments(owner=…)` + `templates/article.html` 的 `.cmt-ip`；归属地走 pconline（中文省市 + 运营商），备用 ip-api（运营商是英文） |
| 改 `:::charge` 的解锁规则 | `app.py` 的 `charge_unlocked()` / `_grant_charge()` + `md_math.md_render(ctx=…)` 的 `ctx` |

## 7. 改动检查清单

项目**没有自动化测试**，改完请自己起服务手测：

- [ ] `python app.py` 起得来，控制台端口与 `debug=on/off` 打印符合预期。
- [ ] `DEBUG=1 python app.py` 才开调试（出错页显示堆栈）；默认启动不带调试。
- [ ] 首页：文章列表、过滤三连（**「不显示不安全」默认勾选**）、标签 chips、翻页、**每页篇数手输**（输 1 / 6 / 200 / 999 / 清空 / 非数字）都正常。
- [ ] 未解锁时访问 `/write`、`/drafts`，游客访问草稿链接 → 行为分别是跳 `/admin`、404。
- [ ] 发文 / 改文 / 存草稿 / 发布草稿 / 删除；评论 + 回复 + 删除 + 验证码（**故意输错验证码：名字和正文必须原样还在，只换一张图**；再开一个文章页，两边各填各的验证码都能过）。
- [ ] 扩展语法：`~luogu+P1001` / `~luoguP1001` 出题目链接（标题里也出）；题解文章填了原题链接（或标题写了题号）时文章顶部有「原题传送门」；`~[标题](任意地址)` 只出外链卡片（**不再内嵌视频 / iframe**）；`*[文件名](地址)` 点得动。
- [ ] 标题 `#` 锚点：正文里每个标题都有 hover 才显示的 `#`，点了 URL 带上 `#h-…`；两篇以上标题的文章页顶部有目录。
- [ ] 时间：新建文章显示「创建于」，文章页**没有**「修改于」；去编辑页改完点发布，才出现「修改于」。
- [ ] `/manage`（仅站长可见）：改置顶量 / 创建时间 / 修改时间 / 状态并保存，刷新后仍在；把修改时间改早于创建时间会被顶成创建时间。
- [ ] 上传大文件（>8MB）不报错、有进度条；中途关掉浏览器重传同一个文件会从断点续；文件名保持原名，同名自动加 (2)。
- [ ] `:::charge`：游客页面里**搜不到里面的正文**（查看源码也没有）；评论成功后同浏览器立刻可见；把那条评论删掉又变回锁着。
- [ ] 上传：图片 / 视频 / 文档各传一个（编辑页右侧拖放区 / `/files` 都试）；**在编辑区直接粘贴截图**会自动上传并插入 Markdown；`.html` / `.svg` / 改名的假图片都被拒。
- [ ] `/files`：拖拽 / 选择 / 粘贴都能传；结果卡片给得出 Markdown 与直链；列表按类型筛选、分页、删除都正常（删完磁盘上也没了）；游客访问跳 `/admin`。
- [ ] 评论 IP：游客页面源码里只有 `60.**.**.67` + 归属地（搜不到完整地址）；站长登录后能看到完整 IP；内网地址显示「内网」。
- [ ] 正文图片不透明、按屏幕缩放，点一下能进灯箱（滚轮 / 拖动 / Esc）。
- [ ] 手机宽度下布局不炸（顶栏、3:1 分栏、编辑器、文件卡片、管理页）。
- [ ] 改动后确认 `git status` 里没有 `blog.db` / `.secret_key` / `__pycache__` / `uploads/` / `*.bak-*`。

## 8. 收尾

所有目标做完并经过用户验证玩后，推送到Github
