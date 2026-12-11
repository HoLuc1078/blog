# -*- coding: utf-8 -*-
"""
Petal Blog · 樱羽小筑
====================
Flask + SQLite 个人博客：
  - 毛玻璃 + 樱花粉主题（风格继承参考项目 yingaobichibang）
  - 首页/文章页 3:1 主从分栏：左主内容，右作者栏（纯色实心、无圆角、吸顶固定高度）
  - 粉色花瓣粒子（canvas，19998 片自下而上，鼠标附近被吸附绕转）
  - 无需注册登录：评论填「名字 + 噪点图形验证码」即可；评论可回复评论/回复的回复
  - 站长口令：在 /admin 自设口令，输入后本机解锁，可写文章 / 编辑作者栏 / 管理评论
  - Markdown + LaTeX（$、$$、\\(..\\)、\\[..\\] 及 Markdown 内嵌公式）见 md_math.py
  - 文章标签（= 文章分类，可多个）+ 置顶量 + 内容过滤标记（不安全 / 负能量 / 非学术）
  - 首页的「不显示…」过滤、按标签筛选、翻页与每页篇数全部在前端完成（不发请求）
  - 草稿：编辑页可存草稿（status=draft），游客完全看不到，只在顶栏的「草稿箱」里管理
  - 发布页参考洛谷文章编辑器：全屏 + 右侧 sidebar-container 文章设置
  - 监听 0.0.0.0:8848；调试模式**默认开**（改代码自动重载），用 DEBUG=0 关掉
"""

import hmac
import io
import ipaddress
import json
import os
import random
import re
import secrets
import shutil
import sqlite3
import threading
import time
import unicodedata
from datetime import datetime, timedelta, timezone
import urllib.request
from urllib.parse import quote, unquote

from flask import (Flask, abort, g, jsonify, make_response, redirect,
                   render_template, request, send_from_directory, session, url_for)
from markupsafe import Markup
from werkzeug.routing import IntegerConverter
from werkzeug.security import check_password_hash, generate_password_hash

import md_math
import theme

# ----------------------------------------------------------------------
# 基础配置
# ----------------------------------------------------------------------
BASE_DIR = os.path.dirname(os.path.abspath(__file__))
DB_PATH = os.path.join(BASE_DIR, "blog.db")
SECRET_FILE = os.path.join(BASE_DIR, ".secret_key")
BG_PATH = os.path.join(BASE_DIR, "static", "bg.jpg")
AVATAR_PATH = os.path.join(BASE_DIR, "static", "avatar.png")     # 头像固定这一个文件，上传即覆盖
AVATAR_URL = "/static/avatar.png"
AVATAR_SIZE = 256

HOST = "0.0.0.0"
PORT = int(os.environ.get("PORT", "8848"))

# 调试开关：**默认开**（改代码自动重载、出错页显示完整堆栈）。要关掉就设环境变量
# DEBUG=0 / false / no / off（大小写不敏感，两侧空格无所谓）；不设这个变量，
# 或者设成别的值，都算开。线上部署务必 DEBUG=0。
DEBUG = (os.environ.get("DEBUG") or "0").strip().lower() not in ("0", "false", "no", "off")

# 反向代理：默认**不信任** X-Forwarded-For。该头可被任何人伪造，一旦采信，
# 解锁限流 / 评论限流全部失效（可无限爆破站长口令）。只有部署在自有反代
# 之后才设 TRUST_PROXY=1，并用 PROXY_HOPS 声明可信代理的跳数。
TRUST_PROXY = os.environ.get("TRUST_PROXY", "") == "1"
try:
    PROXY_HOPS = max(1, int(os.environ.get("PROXY_HOPS") or 1))
except ValueError:
    PROXY_HOPS = 1


BJ_TZ = timezone(timedelta(hours=8))

# 内容限制
MAX_TITLE = 120
MAX_CONTENT = 300_000
MAX_COMMENT = 5000
MAX_NAME = 20
MAX_BIO = 2000
MAX_LINKS = 20
PIN_MIN = -999
PIN_MAX = 999
MIN_OWNER_PASS = 6
MAX_OWNER_PASS = 72

# 图形验证码
# 一张图的有效期给足 1 小时：很多人是先读文章、隔一阵才留言，5 分钟太短，
# 页面还开着、图还在，答案却已经过期了，输对了也只会得到「验证码不正确」。
CAPTCHA_TTL = 60 * 60
CAPTCHA_MAX_TRIES = 5          # 同一个 token 最多试 5 次，之后必须换一张
CAPTCHA_LEN = 4
# 去掉易混字符：0/O、1/I/L 之外，B/8、G/6、S/5、Z/2 在噪点 + 旋转下也常被看错。
CAPTCHA_ALPHABET = "ACDEFHJKMNPRTUVWXY23456789"
COMMENT_COOLDOWN = 15          # 同一浏览器两次评论间隔（秒）
COMMENT_RATE = (20, 600)       # 同一 IP：10 分钟最多 20 次提交尝试（验证码答错也计数）
UNLOCK_RATE = (8, 600)         # 同一 IP：10 分钟最多 8 次口令尝试
CAPTCHA_RATE = (60, 600)       # 同一 IP：10 分钟最多领 60 张验证码图（PIL 逐像素画图不便宜）

# 附件：不再有单文件大小上限。前端按 CHUNK_SIZE 切片，一片一片 POST 上来，
# 服务端边收边存，最后拼接 —— 只有这样 10GB 的镜像也不会把内存吃爆。
CHUNK_SIZE = 4 * 1024 * 1024              # 切片大小（init 时告诉前端，前端必须照这个切）
MAX_CHUNK = 8 * 1024 * 1024               # 单片上限（留出 multipart 包装的余量）
MAX_NAME_LEN = 120                        # 落盘文件名（不含扩展名）长度上限
PART_TTL = 3 * 24 * 3600                   # 没拼完的分片保留多久（秒）
MAX_AVATAR = 8 * 1024 * 1024               # 头像是单张图片，仍旧 8MB
UPLOAD_ROOT = os.path.join(BASE_DIR, "uploads")   # **刻意放在 static/ 之外**：
                                          # 静态目录里的文件会被 Flask 按扩展名猜 MIME 直接内联，
                                          # 放到外面才能统一走 /u/<路径> 这个受控出口
UPLOAD_PARTS = os.path.join(UPLOAD_ROOT, ".parts")  # 分片暂存区（不在 uploads 表里）

# 文章标签（编辑页三个选框；首页可勾选"不显示…"并可按标签筛选，全部在前端完成）
FLAGS = [
    ("unsafe", "不安全"),
    ("negative", "负能量"),
    ("nonacademic", "非学术"),
]
FLAG_KEYS = [k for k, _ in FLAGS]
FLAG_LABEL = dict(FLAGS)

# 文章状态：published 正常可见；draft 草稿（游客完全不可见，只能在 /drafts 草稿箱里看到）
ST_PUBLISHED = "published"
ST_DRAFT = "draft"

# 文章标题前的 svg 图标（洛谷式的 <svg class="icon"><use href="#…"></use></svg>）
#   · static/icons-local.svg：站内这 27 个（24 个水果 + 樱花 / 彩虹 / 四叶草），
#     在图标选择器里排最前。换高清重绘后体积上去了，就从 templates/icons.html 里
#     挪了出来 —— 那 21KB 原来是要随**每个页面**下发的；现在只有真正用到的
#     那一两个 <symbol> 会被内联进文章页 / 首页（见 post_icon_sprites）。
#   · static/icons.svg：yc-lain 博客那套 iconfont（380 个 ic- 前缀）。
#   · templates/icons.html 里只剩 icon-sun / eye / moon / pen / close 这 5 个界面图标，
#     它们随每个页面内联，所以能直接 <use href="#icon-sun">。
FRUIT_ICONS = [
    "icon-caomei", "icon-boluo", "icon-huolongguo", "icon-chengzi", "icon-hamigua",
    "icon-lizhi", "icon-mangguo", "icon-liulian", "icon-lizi", "icon-lanmei",
    "icon-longyan", "icon-shanzhu", "icon-pingguo", "icon-mihoutao", "icon-niuyouguo",
    "icon-xigua", "icon-putao", "icon-xiangjiao", "icon-ningmeng", "icon-yingtao",
    "icon-taozi", "icon-shiliu", "icon-ximei", "icon-shizi",
]
LOCAL_ICONS = FRUIT_ICONS + ["icon-sakura", "icon-rainbow", "icon-clover"]
DEFAULT_ICON = "icon-sakura"        # 没选图标的文章统一显示它
ICON_SPRITE = os.path.join(BASE_DIR, "static", "icons.svg")
LOCAL_ICON_SPRITE = os.path.join(BASE_DIR, "static", "icons-local.svg")
ICON_URL = "/static/icons.svg"
LOCAL_ICON_URL = "/static/icons-local.svg"
_ICON_CACHE = {}          # 文件路径 -> (mtime, {名字: <symbol> 片段})
_SYMBOL_RE = re.compile(r'<symbol\b[^>]*\bid="([^"]+)"[^>]*>.*?</symbol>', re.S)

# ----------------------------------------------------------------------
# 数据库
# ----------------------------------------------------------------------
SCHEMA = """
CREATE TABLE IF NOT EXISTS articles (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    title       TEXT NOT NULL,
    summary     TEXT NOT NULL DEFAULT '',
    content_md  TEXT NOT NULL DEFAULT '',
    tags        TEXT NOT NULL DEFAULT '',
    pin         INTEGER NOT NULL DEFAULT 0,
    status      TEXT NOT NULL DEFAULT 'published',
    flags       TEXT NOT NULL DEFAULT '',
    icon        TEXT NOT NULL DEFAULT '',
    problem_url TEXT NOT NULL DEFAULT '',      -- 题解文章的原题链接（可选），文章页顶部出「原题传送门」
    views       INTEGER NOT NULL DEFAULT 0,
    created_at  TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at  TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE TABLE IF NOT EXISTS comments (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    article_id  INTEGER NOT NULL REFERENCES articles(id) ON DELETE CASCADE,
    parent_id   INTEGER NOT NULL DEFAULT 0,
    author_name TEXT NOT NULL DEFAULT '',
    ip          TEXT NOT NULL DEFAULT '',
    ip_geo      TEXT NOT NULL DEFAULT '',       -- 「中国 山东济南联通」，提交时查一次；空 = 查不到 / 内网
    content     TEXT NOT NULL,
    created_at  TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_articles_created ON articles(created_at DESC);
CREATE INDEX IF NOT EXISTS idx_comments_article ON comments(article_id);
CREATE TABLE IF NOT EXISTS uploads (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    rel         TEXT NOT NULL UNIQUE,            -- 相对 uploads/ 的路径：2026/09/<16位随机名>.<ext>
    name        TEXT NOT NULL DEFAULT '',       -- 上传时的原始文件名
    ext         TEXT NOT NULL DEFAULT '',
    kind        TEXT NOT NULL DEFAULT 'file',   -- image / video / audio / file
    size        INTEGER NOT NULL DEFAULT 0,
    created_at  TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_uploads_created ON uploads(created_at DESC);
CREATE TABLE IF NOT EXISTS upload_parts (
    id          TEXT PRIMARY KEY,                -- 一次分片上传的会话 id（24 位 hex）
    name        TEXT NOT NULL DEFAULT '',        -- 原始文件名（决定落盘名）
    ext         TEXT NOT NULL DEFAULT '',
    kind        TEXT NOT NULL DEFAULT '',        -- image / video / audio / file
    size        INTEGER NOT NULL DEFAULT 0,      -- 文件总字节数
    total       INTEGER NOT NULL DEFAULT 0,      -- 分片总数
    received    INTEGER NOT NULL DEFAULT 0,      -- 已收到的分片数
    created_at  TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at  TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_upload_parts_updated ON upload_parts(updated_at);
CREATE TABLE IF NOT EXISTS captchas (
    token       TEXT PRIMARY KEY,                -- 随机不透明 token（只出现在页面 / 图片 URL 里）
    code        TEXT NOT NULL,                   -- 真正的答案：永远留在服务端
    tries       INTEGER NOT NULL DEFAULT 0,      -- 这个 token 已经被答错的次数
    created_at  REAL NOT NULL                    -- Unix 时间戳（秒），方便算过期
);
CREATE INDEX IF NOT EXISTS idx_captchas_created ON captchas(created_at);
CREATE TABLE IF NOT EXISTS site_cfg (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL DEFAULT ''
);
"""


def _db():
    if "db" not in g:
        g.db = sqlite3.connect(DB_PATH)
        g.db.row_factory = sqlite3.Row
        g.db.execute("PRAGMA foreign_keys = ON")
    return g.db


def get_db():
    return _db()


app = Flask(__name__)


class _BoundedIntConverter(IntegerConverter):
    """限制 URL 里整数的位数。

    默认的 int 转换器接受任意长度的数字，/a/<40 位数字> 会让 sqlite3 抛
    OverflowError（未捕获异常）。这里把 id 限制在 9 位以内。
    """

    def __init__(self, map, *args, **kwargs):
        super().__init__(map, *args, **kwargs)
        self.regex = r"\d{1,9}"


app.url_map.converters["int"] = _BoundedIntConverter

# 会话密钥
if os.environ.get("SECRET_KEY"):
    app.secret_key = os.environ["SECRET_KEY"]
else:
    if os.path.exists(SECRET_FILE):
        with open(SECRET_FILE, "r", encoding="utf-8") as f:
            app.secret_key = f.read().strip()
    else:
        app.secret_key = secrets.token_hex(32)
        with open(SECRET_FILE, "w", encoding="utf-8") as f:
            f.write(app.secret_key)

app.config.update(
    SESSION_COOKIE_NAME="petal_session",
    SESSION_COOKIE_HTTPONLY=True,
    SESSION_COOKIE_SAMESITE="Lax",
    PERMANENT_SESSION_LIFETIME=timedelta(days=30),
    MAX_CONTENT_LENGTH=16 * 1024 * 1024,      # 只按「单片」算：文件多大都行，单片见 MAX_CHUNK
)


@app.teardown_appcontext
def _close_db(exc):
    db = g.pop("db", None)
    if db is not None:
        db.close()


def init_db():
    """建表（幂等）。老库的历史结构升级见 migrate.py。"""
    conn = sqlite3.connect(DB_PATH)
    conn.executescript(SCHEMA)
    try:                             # 早一版建过 upload_parts 的库补上 kind 列
        cols = {r[1] for r in conn.execute("PRAGMA table_info(upload_parts)")}
        if cols and "kind" not in cols:
            conn.execute("ALTER TABLE upload_parts ADD COLUMN kind TEXT NOT NULL DEFAULT ''")
    except sqlite3.Error:
        pass
    try:                             # 老库补上原题链接列（CREATE TABLE IF NOT EXISTS 不会加列）
        cols = {r[1] for r in conn.execute("PRAGMA table_info(articles)")}
        if cols and "problem_url" not in cols:
            conn.execute("ALTER TABLE articles ADD COLUMN problem_url TEXT NOT NULL DEFAULT ''")
    except sqlite3.Error:
        pass
    try:                             # 同理：老库的评论补上归属地列
        cols = {r[1] for r in conn.execute("PRAGMA table_info(comments)")}
        if cols and "ip_geo" not in cols:
            conn.execute("ALTER TABLE comments ADD COLUMN ip_geo TEXT NOT NULL DEFAULT ''")
    except sqlite3.Error:
        pass
    conn.commit()
    conn.close()
    try:
        os.makedirs(UPLOAD_PARTS, exist_ok=True)
    except OSError:
        pass
    _gc_parts()                     # 清掉几天前没拼完的残片


# ----------------------------------------------------------------------
# 小工具
# ----------------------------------------------------------------------
def now_str() -> str:
    return datetime.now(timezone.utc).strftime("%Y-%m-%d %H:%M:%S")


def fmt_dt(utc_text: str, with_time=True):
    """sqlite datetime('now')（UTC）转东八区展示。"""
    try:
        dt = datetime.strptime(utc_text, "%Y-%m-%d %H:%M:%S").replace(tzinfo=timezone.utc)
    except (TypeError, ValueError):
        return utc_text or ""
    dt = dt.astimezone(BJ_TZ)
    return dt.strftime("%Y-%m-%d %H:%M") if with_time else dt.strftime("%Y-%m-%d")


def parse_created(value):
    """界面上填的「北京时间」-> 库里存的 UTC 字符串；空返回 None，非法返回 False。"""
    v = (value or "").strip().replace("T", " ")
    if not v:
        return None
    if len(v) == 10:
        v += " 00:00"
    if len(v) == 16:
        v += ":00"
    try:
        dt = datetime.strptime(v, "%Y-%m-%d %H:%M:%S")
    except ValueError:
        return False
    if not (1970 <= dt.year <= 2100):
        return False
    return dt.replace(tzinfo=BJ_TZ).astimezone(timezone.utc).strftime("%Y-%m-%d %H:%M:%S")


@app.template_global()
def input_dt(utc_text=None):
    """库里的 UTC 时间 -> <input type="datetime-local"> 需要的北京时间；空则给当前时间。"""
    dt = None
    if utc_text:
        try:
            dt = datetime.strptime(utc_text, "%Y-%m-%d %H:%M:%S").replace(tzinfo=timezone.utc)
        except (TypeError, ValueError):
            dt = None
    if dt is None:
        dt = datetime.now(timezone.utc)
    return dt.astimezone(BJ_TZ).strftime("%Y-%m-%dT%H:%M")


def cfg_get(key, default=""):
    row = _db().execute("SELECT value FROM site_cfg WHERE key=?", (key,)).fetchone()
    return row["value"] if row else default


def cfg_set(key, value):
    _db().execute(
        "INSERT INTO site_cfg(key, value) VALUES(?, ?) "
        "ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        (key, str(value)),
    )
    _db().commit()


def _ensure_contacts_split():
    """一次性迁移：老库里 author_links 放的是个人链接（Github / 洛谷 等），
    现在拆成独立的「联系方式」，author_links 从此只放友链。
    用 contacts_split 标记保证只跑一次；不覆盖已有的 author_contacts。"""
    if cfg_get("contacts_split", "") == "1":
        return
    if cfg_get("author_contacts", None) is None:
        # 只有真的把旧内容搬过去时才清空 author_links，避免误伤已单独存在的友链
        cfg_set("author_contacts", cfg_get("author_links", "[]") or "[]")
        cfg_set("author_links", "[]")
    cfg_set("contacts_split", "1")


def load_cfg():
    """站点配置快照（含解析好的联系方式与友链）。"""
    _ensure_contacts_split()
    cfg = {
        "site_title": cfg_get("site_title", "樱羽小筑"),
        "site_subtitle": cfg_get("site_subtitle", "花见之时 · 记录代码与生活"),
        "author_nickname": cfg_get("author_nickname", "博主"),
        "author_avatar": avatar_url(),
        "author_bio": cfg_get("author_bio", ""),
        "footer_text": cfg_get("footer_text", ""),
    }
    cfg["author_links"] = _parse_links(cfg_get("author_links", "[]"))
    cfg["author_contacts"] = _parse_links(cfg_get("author_contacts", "[]"))
    return cfg


# ---- 链接归一化（少了协议头也能用） ----
def norm_url(url):
    u = (url or "").strip().replace(" ", "")
    if not u:
        return ""
    if u.startswith("//") or re.match(r"^(https?|mailto|tel):", u, re.I):
        return u
    if u.startswith("/") or u.startswith("#"):
        return u
    if re.match(r"^[\w.\-]+@[\w.\-]+\.[A-Za-z]{2,}$", u):      # 邮箱 -> mailto
        return "mailto:" + u
    if re.match(r"^[\w.\-]+\.[A-Za-z]{2,}([/?#].*)?$", u):      # 域名 -> https
        return "https://" + u
    return ""


def clean_links(links, limit=MAX_LINKS):
    """[{label,url}] -> (可用列表, 被忽略条数)"""
    clean, skipped = [], 0
    if not isinstance(links, list):
        return clean, skipped
    for l in links[:limit]:
        if not isinstance(l, dict):
            continue
        label = (l.get("label") or "").strip()[:30]
        url = norm_url(l.get("url"))
        if not label and not url:
            continue
        if not label or not url:
            skipped += 1
            continue
        clean.append({"label": label, "url": url})
    return clean, skipped


def _parse_links(raw):
    try:
        data = json.loads(raw or "[]")
    except Exception:
        return []
    return clean_links(data)[0]


def _read_sprite(path):
    """读一个 sprite 文件里的全部 <symbol>：{名字: 片段}（按 mtime 自动重载）。"""
    try:
        mtime = os.path.getmtime(path)
    except OSError:
        return {}
    cached = _ICON_CACHE.get(path)
    if cached and cached[0] == mtime:
        return cached[1]
    try:
        with open(path, "r", encoding="utf-8") as f:
            text = f.read()
    except OSError:
        return cached[1] if cached else {}
    found = {}
    for m in _SYMBOL_RE.finditer(text):
        found.setdefault(m.group(1), m.group(0))
    _ICON_CACHE[path] = (mtime, found)
    return found


def _local_sprite():
    return _read_sprite(LOCAL_ICON_SPRITE)


def _icon_sprite():
    """两套外部图标合并后的表（同名时本地那份优先）。"""
    merged = dict(_read_sprite(ICON_SPRITE))
    merged.update(_local_sprite())
    return merged


def post_icons():
    """图标选择器里的全部图标：站内那 27 个排前面，后面是 iconfont 那整套。"""
    sprite = _icon_sprite()
    return LOCAL_ICONS + [n for n in sprite if n not in LOCAL_ICONS]


def clean_icon(value):
    """只接受存在的图标名，其余（含空）→ 空串，表示用默认图标。"""
    v = (value or "").strip() if isinstance(value, str) else ""
    if not v:
        return ""
    return v if (v in LOCAL_ICONS or v in _icon_sprite()) else ""


def post_icon(post):
    """文章标题前的 svg 图标：用文章自己选的；没选（或名字已失效）就用默认图标。

    传文章 dict / sqlite3.Row，也兼容直接传 id，以及 None（取默认图标）。
    """
    icon = ""
    if isinstance(post, dict):
        icon = post.get("icon") or ""
    elif isinstance(post, sqlite3.Row):
        icon = (post["icon"] if "icon" in post.keys() else "") or ""
    if icon in LOCAL_ICONS or icon in _icon_sprite():
        return icon
    return DEFAULT_ICON


def post_icon_ref(name):
    """<use> 该指向哪里。

    站内 27 个 → static/icons-local.svg；iconfont → static/icons.svg；
    剩下（icon-sun 等界面图标）在本页内联的 sprite 里，直接 #名字。
    """
    if name in _local_sprite():
        return LOCAL_ICON_URL + "#" + name
    if name in _read_sprite(ICON_SPRITE):
        return ICON_URL + "#" + name
    return "#" + name


def post_icon_sprites(posts):
    """把这一页用到的外部图标内联成 <symbol>（同名只出现一次）。

    这样文章页 / 首页为了标题图标既不必额外拉整份 sprite（icons-local 33KB +
    iconfont 800KB），也不会把 27 个水果全塞进每个页面 —— 用到哪个内联哪个。
    界面图标（icon-sun 等）本来就在 templates/icons.html 里，不在这两套里，会跳过。
    """
    sprite = _icon_sprite()
    need, seen = [], set()
    for p in posts or []:
        name = post_icon(p)
        if name in seen or name not in sprite:
            continue
        seen.add(name)
        need.append(sprite[name])
    if not need:
        return Markup("")
    return Markup('<svg class="icon-sprite" aria-hidden="true" focusable="false" '
                  'xmlns="http://www.w3.org/2000/svg">%s</svg>' % "".join(need))


app.jinja_env.globals["post_icon"] = post_icon
app.jinja_env.globals["post_icons"] = post_icons
app.jinja_env.globals["post_icon_ref"] = post_icon_ref
app.jinja_env.globals["post_icon_sprites"] = post_icon_sprites


# ---- 文章标签（不安全 / 负能量 / 非学术）----
def clean_flags(value):
    """接受 ['unsafe', …] 或 'unsafe,negative' -> 规范化后的 CSV（顺序固定）。"""
    if isinstance(value, str):
        items = re.split(r"[,\s]+", value)
    elif isinstance(value, (list, tuple, set)):
        items = list(value)
    else:
        items = []
    got = {str(x).strip().lower() for x in items}
    return ",".join(k for k in FLAG_KEYS if k in got)


def flag_list(csv_text):
    """CSV -> [{'key':…, 'label':…}]，供模板展示。"""
    got = {x for x in (csv_text or "").split(",") if x}
    return [{"key": k, "label": FLAG_LABEL[k]} for k in FLAG_KEYS if k in got]


app.jinja_env.globals["flag_list"] = flag_list
app.jinja_env.globals["FLAGS"] = FLAGS


# ---- 文章标签（= 文章分类，可多个；首页按标签筛选在前端完成）----
MAX_TAGS = 12
MAX_TAG_LEN = 20


def clean_tags(value):
    """接受 ['a', 'b'] 或 'a,b' / 'a，b' -> 规范化后的 CSV（去空白、去重、限量）。"""
    if isinstance(value, str):
        items = re.split(r"[,，\n]+", value)
    elif isinstance(value, (list, tuple, set)):
        items = list(value)
    else:
        items = []
    out = []
    for x in items:
        t = re.sub(r"\s+", " ", str(x)).strip()
        if not t or len(t) > MAX_TAG_LEN or t in out:
            continue
        out.append(t)
        if len(out) >= MAX_TAGS:
            break
    return ",".join(out)


def tag_list(csv_text):
    """CSV -> ['a', 'b']，供模板展示 / 前端筛选用。"""
    return [x for x in (csv_text or "").split(",") if x]


def all_tags(limit=50):
    """所有已发布文章用过的标签 + 篇数（按篇数降序、名字升序）。"""
    counts = {}
    rows = _db().execute(
        "SELECT tags FROM articles WHERE status=? AND TRIM(tags)<>''",
        (ST_PUBLISHED,)).fetchall()
    for r in rows:
        for t in tag_list(r["tags"]):
            counts[t] = counts.get(t, 0) + 1
    return [{"name": t, "n": n} for t, n in
            sorted(counts.items(), key=lambda kv: (-kv[1], kv[0]))[:limit]]


def fmt_size(n):
    """字节数 -> 人看的字符串。"""
    try:
        n = float(n or 0)
    except (TypeError, ValueError):
        return "0 B"
    if n < 1024:
        return "%d B" % n
    for unit in ("KB", "MB", "GB"):
        n /= 1024.0
        if n < 1024 or unit == "GB":
            return "%.1f %s" % (n, unit)
    return "%.1f GB" % n


app.jinja_env.globals["fmt_size"] = fmt_size
app.jinja_env.globals["tag_list"] = tag_list
app.jinja_env.globals["MAX_TAGS"] = MAX_TAGS
app.jinja_env.globals["MAX_TAG_LEN"] = MAX_TAG_LEN


def is_draft(row):
    return row["status"] == ST_DRAFT


# ---- 主体色 ----
# 默认用 style.css 里手写的「淡粉 + 白」可爱配色；
# 想让主色跟着 static/bg.jpg 自动提取，设环境变量 THEME_FROM_BG=1 再启动。
THEME_FROM_BG = os.environ.get("THEME_FROM_BG", "") == "1"
_THEME_CACHE = {"key": None, "css": ""}


def theme_css():
    if not THEME_FROM_BG:
        return Markup("")
    try:
        key = int(os.path.getmtime(BG_PATH))
    except OSError:
        key = None
    if _THEME_CACHE["key"] != key or not _THEME_CACHE["css"]:
        try:
            css = theme.build_css(BG_PATH)
        except Exception:
            css = ""
        _THEME_CACHE.update(key=key, css=css)
    return Markup(_THEME_CACHE["css"])


# ---- 头像：只用一个固定文件，上传即覆盖，不存任何路径 ----
def avatar_url():
    try:
        st = os.stat(AVATAR_PATH)
    except OSError:
        return ""
    return f"{AVATAR_URL}?v={int(st.st_mtime)}"


def save_avatar(file_storage):
    """裁剪成方形并缩放后覆盖写 static/avatar.png，返回新头像 URL。"""
    data = file_storage.read(MAX_AVATAR + 1)
    if len(data) > MAX_AVATAR:
        return None, "图片不能超过 8MB"
    if not (data[:3] == b"\xff\xd8\xff" or data[:8] == b"\x89PNG\r\n\x1a\n"
            or data[:6] in (b"GIF87a", b"GIF89a")
            or (len(data) >= 12 and data[0:4] == b"RIFF" and data[8:12] == b"WEBP")):
        return None, "图片格式不支持"
    try:
        from PIL import Image
        img = Image.open(io.BytesIO(data))
        _write_avatar(img)
    except Exception:
        return None, "图片解析失败"
    return avatar_url(), None


def _write_avatar(img):
    """方形裁剪 + 缩放到 256，覆盖写 static/avatar.png（永远只有这一张）。"""
    from PIL import Image, ImageOps

    img = ImageOps.exif_transpose(img).convert("RGBA")
    w, h = img.size
    side = min(w, h)
    img = img.crop(((w - side) // 2, (h - side) // 2, (w + side) // 2, (h + side) // 2))
    img = img.resize((AVATAR_SIZE, AVATAR_SIZE), Image.LANCZOS)
    img.save(AVATAR_PATH, "PNG", optimize=True)
    return AVATAR_PATH


def ip_of(req=None):
    """真实客户端 IP。

    默认**不信任** X-Forwarded-For：该头任何人都能伪造，一旦采信就等于把
    所有限流（站长口令爆破、评论刷屏）全部作废。只有部署在自有反向代理之后、
    并显式设置 TRUST_PROXY=1 时才启用，且只取代理链末端的 PROXY_HOPS 跳
    （即由可信代理写入的那一跳），客户端自行前置的伪造值不会被采信。
    """
    r = req or request
    if TRUST_PROXY:
        hops = [p.strip() for p in (r.headers.get("X-Forwarded-For") or "").split(",")
                if p.strip()]
        if len(hops) >= PROXY_HOPS:
            return hops[-PROXY_HOPS]
    return r.remote_addr or ""



# ----------------------------------------------------------------------
# 评论 IP：对外只露 60.**.**.67 + 省市运营商，真实 IP 只有站长看得到
# ----------------------------------------------------------------------
# 说明：真实 IP **不经过任何接口**下发 —— 文章页是服务端渲染，游客那份 HTML 里
# 根本不存在完整地址；站长那份靠 session["owner"]（Flask 签名会话，改一个字节
# 签名就对不上、整份会话作废）决定。不要改成读某个 cookie / 参数来判断。

_GEO_TTL = 6 * 3600
_GEO_FAIL_TTL = 600
_GEO_CACHE = {}          # ip -> (时间, 文本)
_GEO_LOCK = threading.Lock()
_REGION_SUFFIX = ("特别行政区", "维吾尔自治区", "壮族自治区", "回族自治区",
                  "自治区", "省", "市")


def mask_ip(ip):
    """60.**.**.67 / 2001:**:**:**:**:**:**:**1 —— 首尾留着，中间打码。"""
    ip = (ip or "").strip()
    if not ip:
        return ""
    if ":" in ip:
        parts = [p for p in ip.split(":") if p]
        if len(parts) < 2:
            return "***"
        return parts[0] + ":**:**:**:**:**:**:" + parts[-1]
    parts = ip.split(".")
    if len(parts) != 4:
        return "***"
    return "%s.**.**.%s" % (parts[0], parts[3])


def _ip_private(ip):
    try:
        a = ipaddress.ip_address(ip)
    except ValueError:
        return True
    return a.is_private or a.is_loopback or a.is_reserved or a.is_link_local


def _short_region(name):
    name = (name or "").strip()
    for suf in _REGION_SUFFIX:
        if name.endswith(suf):
            return name[:-len(suf)]
    return name


def _http_json(url, timeout):
    req = urllib.request.Request(
        url, headers={"User-Agent": "Mozilla/5.0 (compatible; petal-blog)"})
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        raw = resp.read(64 * 1024)
    for enc in ("utf-8", "gbk"):
        try:
            return json.loads(raw.decode(enc))
        except (UnicodeDecodeError, ValueError):
            continue
    return None


def _geo_lookup(ip):
    """查省市运营商，查不到就返回空串（页面只显示掩码 IP）。"""
    try:
        d = _http_json("https://whois.pconline.com.cn/ipJson.jsp?json=true&ip="
                       + quote(ip), 2.5)
    except Exception:
        d = None
    if d and d.get("pro"):
        pro = _short_region(d.get("pro"))
        city = _short_region(d.get("city"))
        isp = (d.get("addr") or "").replace(" ", "")
        for piece in (d.get("pro") or "", d.get("city") or "", "中国"):
            isp = isp.replace(piece, "")
        place = pro if city in ("", pro) else pro + city
        return ("中国 " + place + isp).strip()
    try:                             # 备用源：省 / 市是中文，运营商是英文
        d = _http_json("http://ip-api.com/json/" + quote(ip)
                       + "?lang=zh-CN&fields=status,country,regionName,city,isp", 2.5)
    except Exception:
        return ""
    if not d or d.get("status") != "success":
        return ""
    pro = _short_region(d.get("regionName"))
    city = _short_region(d.get("city"))
    place = pro if city in ("", pro) else pro + city
    country = (d.get("country") or "").strip() or "中国"
    return (country + " " + place + (d.get("isp") or "")).strip()


def ip_geo(ip):
    """ip -> 「中国 山东济南联通」。进程内缓存，查不到是空串、内网是「内网」。"""
    ip = (ip or "").strip()
    if not ip:
        return ""
    if _ip_private(ip):
        return "内网"
    now = time.time()
    with _GEO_LOCK:
        hit = _GEO_CACHE.get(ip)
    if hit and now - hit[0] < (_GEO_TTL if hit[1] else _GEO_FAIL_TTL):
        return hit[1]
    text = _geo_lookup(ip) or ""
    with _GEO_LOCK:
        if len(_GEO_CACHE) > 5000:
            _GEO_CACHE.clear()
        _GEO_CACHE[ip] = (now, text)
    return text


def safe_next(value):
    """校验跳转目标，阻断开放重定向。

    只接受站内绝对路径；此外必须显式拒绝反斜杠——浏览器会把 /\\evil.com
    规范化成 //evil.com（协议相对 URL），从而跳到外站。
    """
    v = (value or "").strip()
    if not v.startswith("/") or v.startswith("//"):
        return "/"
    if "\\" in v or any(c in v for c in "\r\n\t"):
        return "/"
    return v


_RATE = {}
_RATE_LOCK = threading.Lock()
_RATE_SWEEP = [0.0]
_RATE_MAX_KEYS = 50_000      # 键里含客户端 IP，必须设上限，否则可被撑爆内存
_RATE_MAX_WINDOW = 600


def rate_ok(bucket, key, limit, window):
    """滑动窗口限流（进程内）。"""
    now = time.time()
    with _RATE_LOCK:
        if now - _RATE_SWEEP[0] > 60 or len(_RATE) > _RATE_MAX_KEYS:
            _RATE_SWEEP[0] = now
            for k in [k for k, arr in _RATE.items()
                      if not arr or now - arr[-1] > _RATE_MAX_WINDOW]:
                _RATE.pop(k, None)
        arr = [t for t in _RATE.get((bucket, key), []) if now - t < window]
        if len(arr) >= limit:
            _RATE[(bucket, key)] = arr
            return False
        arr.append(now)
        _RATE[(bucket, key)] = arr
        return True


# ----------------------------------------------------------------------
# 站长口令（无账号系统：一个口令即可解锁发文/管理）
# ----------------------------------------------------------------------
def owner_unlocked():
    return bool(session.get("owner"))


def has_owner_pass():
    return bool(cfg_get("owner_pass_hash", ""))


def set_owner_pass(pw):
    cfg_set("owner_pass_hash", generate_password_hash(pw))
    session.permanent = True
    session["owner"] = True


def check_owner_pass(pw):
    h = cfg_get("owner_pass_hash", "")
    return bool(h) and check_password_hash(h, pw or "")


@app.context_processor
def inject_globals():
    db = _db()
    stats = {
        "articles": db.execute(
            "SELECT COUNT(*) c FROM articles WHERE status=?",
            (ST_PUBLISHED,)).fetchone()["c"],
        "comments": db.execute(
            "SELECT COUNT(*) c FROM comments WHERE article_id IN "
            "(SELECT id FROM articles WHERE status=?)", (ST_PUBLISHED,)).fetchone()["c"],
        "views": db.execute(
            "SELECT COALESCE(SUM(views),0) v FROM articles WHERE status=?",
            (ST_PUBLISHED,)).fetchone()["v"],
    }
    unlocked = owner_unlocked()
    return {
        "is_owner": unlocked,
        "owner_set": has_owner_pass(),
        "site": load_cfg(),
        "stats": stats,
        "all_tags": all_tags(),
        "csrf_token": _csrf_token,
        "theme_css": theme_css,
        "asset_v": _asset_v(),
    }


_ASSET_V = {"key": None, "v": "0"}


def _asset_v():
    """静态资源版本号（css / js 的最新 mtime）。

    浏览器对没有 Cache-Control 的静态文件会按 Last-Modified 做启发式缓存，
    改完样式直接刷页面可能还是旧的那份（要 Ctrl+F5 才好）。模板里拼成
    /static/css/style.css?v=<版本>，mtime 一变 URL 就变，普通刷新即可。
    """
    dirs = [os.path.join(BASE_DIR, "static", "css"), os.path.join(BASE_DIR, "static", "js")]
    stamps = []
    for d in dirs:
        try:
            stamps.extend(os.path.getmtime(os.path.join(d, fn)) for fn in os.listdir(d))
        except OSError:
            pass
    key = tuple(stamps)
    if key != _ASSET_V["key"]:
        _ASSET_V["key"] = key
        _ASSET_V["v"] = str(int(max(stamps))) if stamps else "0"
    return _ASSET_V["v"]


def _csrf_token():
    if "_csrf" not in session:
        session["_csrf"] = secrets.token_hex(16)
    return session["_csrf"]


@app.template_filter("md")
def _md_filter(s):
    """模板里用 {{ text | md | safe }} 渲染 Markdown（注意必须加 safe）。"""
    return md_math.md_render(s or "")


@app.template_filter("md_comment")
def _md_comment_filter(s):
    """评论专用：访客可写，按严格模式净化（禁站外图片、强制 rel、收紧 class）。"""
    return md_math.md_render(s or "", strict=True)


@app.template_filter("md_title")
def _md_title_filter(s):
    """标题里的 ~luogu+题号 出链接。只给文章页 h1 用：列表卡片整个标题本身就是 <a>，不能再套链接。"""
    return Markup(md_math.title_html(s or ""))


@app.template_filter("md_title_text")
def _md_title_text_filter(s):
    """标题纯文本：列表卡片 / <title> / 搜索用（~luogu+P1001 → P1001）。"""
    return md_math.title_text(s or "")


@app.before_request
def _csrf_protect():
    if request.method != "POST":
        return
    token = request.form.get("_csrf") or request.headers.get("X-CSRF-Token") or ""
    want = session.get("_csrf", "")
    if not (want and hmac.compare_digest(token, want)):
        if request.is_json or request.path.startswith("/api/"):
            return jsonify(error="安全校验失败，请刷新页面"), 400
        abort(400, description="安全校验失败，请刷新页面")


def _wants_json():
    return (request.is_json or request.path.startswith("/api/")
            or request.headers.get("X-Requested-With") == "XMLHttpRequest")


def owner_gate():
    """未解锁时：页面跳站长入口，接口/写操作返回 403。"""
    if owner_unlocked():
        return None
    if _wants_json():
        return jsonify(error="需要站长口令", need_owner=True), 403
    nxt = request.path if request.method == "GET" else "/"
    return redirect(url_for("admin_entry", next=nxt))


def _required_owner():
    gate = owner_gate()
    if gate:
        return gate
    return None


# ----------------------------------------------------------------------
# 图形验证码（噪点 + 扭曲字符）
# ----------------------------------------------------------------------
_FONT_CACHE = {}


def _captcha_font(size):
    key = ("font", size)
    if key in _FONT_CACHE:
        return _FONT_CACHE[key]
    from PIL import ImageFont
    font = None
    for path in (r"C:\Windows\Fonts\arialbd.ttf", r"C:\Windows\Fonts\arial.ttf",
                 "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf"):
        try:
            font = ImageFont.truetype(path, size)
            break
        except Exception:
            continue
    if font is None:
        font = ImageFont.load_default()
    _FONT_CACHE[key] = font
    return font


def captcha_code():
    return "".join(random.choice(CAPTCHA_ALPHABET) for _ in range(CAPTCHA_LEN))


# 验证码答案必须留在服务端。Flask 的会话是「签名但**不加密**」的 Cookie，
# 把答案写进 session 等于把答案随响应一起发给客户端（base64 一解就出来），
# 机器人可以直接读自己的 Cookie 拿到答案，验证码形同虚设。
#
# token 也不放 session：会话里只能存「当前那一张」，同一浏览器再开一个文章页
# （或浏览器预渲染 / 后台刷新）就会把手里这张顶掉 —— 屏幕上还是旧图，答案却
# 已经换成新图的了，怎么输都「验证码不正确」。现在 token 是**每张表单一个**，
# 随表单一起提交，多开几个标签页互不影响；答案落库，进程重启也不会把正在
# 填的那张变成废票。
def _normalize_captcha(value):
    """全角转半角、去所有空白、转大写：中文输入法下的「Ｃ Ｗ Ｃ Ｔ」也认。"""
    v = unicodedata.normalize("NFKC", value or "")
    return re.sub(r"\s+", "", v).upper()


def captcha_issue():
    """发一张新验证码：答案落库，返回不透明 token（页面/图片 URL 里只出现 token）。"""
    token = secrets.token_urlsafe(18)
    now = time.time()
    db = get_db()
    db.execute("DELETE FROM captchas WHERE created_at < ?", (now - CAPTCHA_TTL,))
    db.execute("INSERT OR REPLACE INTO captchas(token, code, tries, created_at) "
               "VALUES(?,?,?,?)", (token, captcha_code(), 0, now))
    db.commit()
    return token


def captcha_code_of(token):
    """按 token 取答案（只给 /captcha.png 画图用）；不存在 / 过期返回 None。"""
    token = (token or "").strip()
    if not token:
        return None
    db = get_db()
    row = db.execute("SELECT code, created_at FROM captchas WHERE token=?",
                     (token,)).fetchone()
    if not row:
        return None
    if time.time() - row["created_at"] > CAPTCHA_TTL:
        db.execute("DELETE FROM captchas WHERE token=?", (token,))
        db.commit()
        return None
    return row["code"]


def captcha_png(text, w=160, h=52):
    """生成带噪点的验证码图片（bytes）。

    字符以前是随机转 ±28°、按 (w-18)/4 排布再叠噪点，最后一个字经常顶到
    右边缘被裁掉（C 看成 O、3 看成 8 都是这么来的）。现在：字号更大、
    转角收在 ±15°、每个字的落点都夹在画布内，噪点照旧但不再压字。
    """
    from PIL import Image, ImageDraw, ImageFilter

    bg = (random.randint(248, 254), random.randint(244, 251), random.randint(248, 254))
    img = Image.new("RGB", (w, h), bg)
    d = ImageDraw.Draw(img)

    # 背景噪点
    for _ in range(w * h // 26):
        x, y = random.randint(0, w - 1), random.randint(0, h - 1)
        v = random.randint(160, 228)
        d.point((x, y), fill=(v, random.randint(130, 205), random.randint(160, 225)))

    # 干扰线 / 干扰弧（比正文颜色浅一档，别把笔画盖掉）
    for _ in range(random.randint(3, 5)):
        d.line(
            [(random.randint(0, w), random.randint(0, h)),
             (random.randint(0, w), random.randint(0, h))],
            fill=(random.randint(150, 215), random.randint(150, 210), random.randint(165, 225)),
            width=1,
        )
    for _ in range(2):
        x, y = random.randint(0, w), random.randint(0, h)
        d.arc([x - 24, y - 15, x + 24, y + 15], random.randint(0, 180),
              random.randint(180, 360), fill=(random.randint(170, 225),) * 3, width=1)

    # 单个字符：随机颜色、轻微位移 / 旋转（不重叠、不裁边）
    font = _captcha_font(random.choice((28, 30, 32)))
    step = (w - 12) / CAPTCHA_LEN
    for i, ch in enumerate(text):
        color = (random.randint(25, 100), random.randint(25, 100), random.randint(55, 140))
        layer = Image.new("RGBA", (44, 46), (0, 0, 0, 0))
        ImageDraw.Draw(layer).text((8, 2), ch, font=font, fill=color + (255,))
        layer = layer.rotate(random.uniform(-15, 15), expand=True, resample=Image.BICUBIC)
        px = int(6 + i * step + random.uniform(-1.5, 1.5))
        px = max(2, min(w - layer.width - 2, px))
        py = int((h - layer.height) / 2 + random.uniform(-2, 2))
        py = max(1, min(h - layer.height - 1, py))
        img.paste(layer, (px, py), layer)

    # 前景噪点
    d = ImageDraw.Draw(img)
    for _ in range(70):
        x, y = random.randint(0, w - 1), random.randint(0, h - 1)
        d.point((x, y), fill=(random.randint(70, 165),) * 3)

    img = img.filter(ImageFilter.SMOOTH)
    buf = io.BytesIO()
    img.save(buf, "PNG", optimize=True)
    return buf.getvalue()


def _browser_id():
    """给浏览器发一个随机 id（存签名会话）：限流按浏览器算，而不是按来源 IP。

    本站挂在反向代理 / Cloudflare 隧道后面，所有访客在服务端看到的 IP 都是
    同一个内网地址；按 IP 限流等于全站共用一个额度，别人多刷几次验证码图，
    这边就 429 了（图都刷不出来，自然也没法评论）。
    """
    sid = session.get("sid")
    if not sid:
        sid = secrets.token_hex(8)
        session["sid"] = sid
    return sid


@app.route("/captcha.png")
def captcha_image():
    # 唯一一个谁都调得动、又要跑 PIL 逐像素画图的接口，必须限流，而且放在最前面。
    # 图按 URL 里的 token 取，不写会话：同一浏览器开几个标签页各是各的，互不顶。
    if not rate_ok("captcha", _browser_id(), *CAPTCHA_RATE):
        resp = make_response("验证码请求过于频繁，请稍后再试", 429)
        resp.headers["Content-Type"] = "text/plain; charset=utf-8"
        resp.headers["Retry-After"] = "60"
        return resp
    code = captcha_code_of(request.args.get("t"))
    if not code:
        resp = make_response("验证码已过期，请刷新页面重新获取", 410)
        resp.headers["Content-Type"] = "text/plain; charset=utf-8"
        resp.headers["Cache-Control"] = "no-store"
        return resp
    resp = make_response(captcha_png(code))
    resp.headers["Content-Type"] = "image/png"
    resp.headers["Cache-Control"] = "no-store, no-cache, must-revalidate, max-age=0"
    resp.headers["Pragma"] = "no-cache"
    return resp


@app.route("/api/captcha")
def api_captcha():
    """「换一张」：发新 token，前端同时更新隐藏域和 <img>。

    注意不能只换图不换 token —— 那正是「图是新的、答案对不上」的经典错法。
    """
    if not rate_ok("captcha", _browser_id(), *CAPTCHA_RATE):
        return jsonify(ok=False, error="换验证码太频繁，稍等一会儿再试"), 429
    token = captcha_issue()
    resp = jsonify(ok=True, token=token,
                   url=url_for("captcha_image", t=token))
    resp.headers["Cache-Control"] = "no-store"      # 别让 CDN / 浏览器缓存这个接口
    return resp


def captcha_ok(token, value):
    """比对验证码：答案只在服务端（captchas 表），token 由表单带上来。

    答错**不立刻作废**：手滑打错一个字母时，照着同一张图重打就行，不用换图；
    但同一个 token 最多试 CAPTCHA_MAX_TRIES 次，防暴力猜。
    """
    token = (token or "").strip()
    if not token:
        return False
    db = get_db()
    row = db.execute("SELECT code, tries, created_at FROM captchas WHERE token=?",
                     (token,)).fetchone()
    if not row:
        return False
    now = time.time()
    if now - row["created_at"] > CAPTCHA_TTL or row["tries"] >= CAPTCHA_MAX_TRIES:
        db.execute("DELETE FROM captchas WHERE token=?", (token,))
        db.commit()
        return False
    # 先 encode 再比：compare_digest 遇到非 ASCII 的 str 会直接抛 TypeError
    if hmac.compare_digest(_normalize_captcha(value).encode("utf-8"),
                           row["code"].encode("utf-8")):
        db.execute("DELETE FROM captchas WHERE token=?", (token,))   # 答对即用掉
        db.commit()
        return True
    tries = row["tries"] + 1
    if tries >= CAPTCHA_MAX_TRIES:                                   # 试满就作废
        db.execute("DELETE FROM captchas WHERE token=?", (token,))
    else:
        db.execute("UPDATE captchas SET tries=? WHERE token=?", (tries, token))
    db.commit()
    return False


# ----------------------------------------------------------------------
# :::charge 评论解锁（本站扩展）
# ----------------------------------------------------------------------
# 在本页评论过的人，cookie 里记一条 (文章 id, 评论 id, 签名)，之后就看得到 :::charge 里的正文。
# cookie 是明文存在客户端的，**必须签名** —— 不然谁都能自己编一条「我评论过」的凭证，
# 把付费 / 隐藏内容白嫖走。签名密钥用 app.secret_key（和会话同源，但不共享其内容）。
CHARGE_COOKIE = "petal_unlock"
CHARGE_MAX = 20                  # 最多同时记 20 篇文章，再多挤掉最旧的
CHARGE_AGE = 400 * 24 * 3600     # 一年


def _charge_sig(aid, cid):
    key = app.secret_key
    if isinstance(key, str):
        key = key.encode("utf-8")
    return hmac.new(key, ("charge:%s:%s" % (aid, cid)).encode("utf-8"),
                    "sha256").hexdigest()[:16]


def _charge_entries():
    """解锁 cookie -> [(文章 id, 评论 id), …]；签名对不上的整条丢掉。"""
    raw = request.cookies.get(CHARGE_COOKIE) or ""
    out = []
    for part in raw.split(",")[-CHARGE_MAX:]:
        bits = part.split(":")
        if len(bits) != 3 or not bits[0].isdigit() or not bits[1].isdigit():
            continue
        if hmac.compare_digest(bits[2], _charge_sig(bits[0], bits[1])):
            out.append((int(bits[0]), int(bits[1])))
    return out


def charge_unlocked(aid):
    """这位访客能不能看本篇 :::charge 的内容。

    站长永远算解锁；游客必须在本页评论过，**而且那条评论还在**（被删了就不算数）。
    """
    if owner_unlocked():
        return True
    db = _db()
    for art_id, cid in _charge_entries():
        if art_id != aid:
            continue
        if db.execute("SELECT 1 FROM comments WHERE id=? AND article_id=?",
                      (cid, aid)).fetchone():
            return True
    return False


def charge_ctx(aid):
    """传给 md_math.md_render 的渲染上下文。"""
    return {"charge": charge_unlocked(aid)}


def _grant_charge(resp, aid, cid):
    """评论成功后：把「这篇文章已解锁」写进 cookie（每篇只留最新一条）。"""
    entries = [(a, c) for a, c in _charge_entries() if a != aid]
    entries.append((aid, cid))
    resp.set_cookie(
        CHARGE_COOKIE,
        ",".join("%d:%d:%s" % (a, c, _charge_sig(a, c)) for a, c in entries[-CHARGE_MAX:]),
        max_age=CHARGE_AGE, samesite="Lax", httponly=True,
        secure=request_is_https(),
    )
    return resp


# ----------------------------------------------------------------------
# 页面
# ----------------------------------------------------------------------
@app.route("/")
def index():
    """首页：一次把「已发布」的文章全给前端，筛选 / 标签 / 翻页 / 每页篇数都在前端做（不再发请求）。

    草稿（status='draft'）对游客完全不可见，站长也只能在 /drafts 草稿箱里看到。
    """
    cur_tag = (request.args.get("tag") or "").strip()[:MAX_TAG_LEN]
    db = get_db()
    rows = db.execute(
        "SELECT a.*, (SELECT COUNT(*) FROM comments c WHERE c.article_id=a.id) cmt "
        "FROM articles a WHERE a.status=? "
        "ORDER BY a.pin DESC, a.created_at DESC, a.id DESC",
        (ST_PUBLISHED,),
    ).fetchall()
    posts = [{
        "id": r["id"],
        "title": r["title"],
        "summary": r["summary"] or md_math.plain_excerpt(r["content_md"], 150),
        "created": fmt_dt(r["created_at"]),
        "views": r["views"],
        "tags": tag_list(r["tags"]),
        "pin": r["pin"],
        "cmt": r["cmt"],
        "flags": flag_list(r["flags"]),
        "icon": r["icon"],
        "flag_keys": [x for x in (r["flags"] or "").split(",") if x],
    } for r in rows]
    draft_n = db.execute("SELECT COUNT(*) c FROM articles WHERE status=?",
                         (ST_DRAFT,)).fetchone()["c"] if owner_unlocked() else 0
    return render_template("index.html", posts=posts, total=len(posts),
                           cur_tag=cur_tag, draft_n=draft_n)


@app.route("/a/<int:aid>")
def article(aid):
    try:
        cmt_parent = int(request.args.get("cp", 0) or 0)
    except (TypeError, ValueError):
        cmt_parent = 0
    return _article_page(aid, cerr=request.args.get("cerr", ""),
                         cmt_parent=cmt_parent)


def _article_page(aid, cerr="", cmt_parent=0, prefill_name=None,
                  prefill_content="", count_view=True):
    """渲染文章页。

    评论没提交成功时也走这里，把用户刚写的名字 / 正文原样回填进表单
    （prefill_name=None 表示正常浏览，用 cookie 里记住的名字）。
    每渲染一次发一张新验证码：token 跟表单走，多开标签页互不顶掉。
    """
    db = get_db()
    row = db.execute("SELECT * FROM articles WHERE id=?", (aid,)).fetchone()
    if not row:
        abort(404)
    draft = is_draft(row)
    if draft and not owner_unlocked():
        abort(404)                       # 草稿：游客连链接都打不开
    post = dict(row)
    post["created"] = fmt_dt(row["created_at"])
    post["updated"] = fmt_dt(row["updated_at"])
    # 只有「发布过之后又被改过」才叫修改：存草稿、改草稿都不动 updated_at
    post["edited"] = row["updated_at"] != row["created_at"]
    post["tags"] = tag_list(row["tags"])
    post["flags"] = flag_list(row["flags"])
    post["draft"] = draft
    # 原题传送门：填了链接就用它；没填但标题里写了 ~luoguP1001，自动指向洛谷题目页
    pid = _problem_id(row["problem_url"]) or _problem_id(row["title"])
    post["problem"] = (row["problem_url"] or "").strip() or (
        f"https://www.luogu.com.cn/problem/{pid}" if pid else "")
    post["problem_label"] = pid
    post["views"] = row["views"]
    if not draft and count_view:         # 草稿不计阅读量；评论失败回渲也不重复计
        db.execute("UPDATE articles SET views=views+1 WHERE id=?", (aid,))
        db.commit()
        post["views"] = row["views"] + 1
    body_html = md_math.md_render(row["content_md"], ctx=charge_ctx(aid))
    outline = md_math.outline(body_html)   # #标题 快速跳转：目录在文章页右侧
    crows = db.execute(
        "SELECT id, parent_id, author_name, ip, ip_geo, content, created_at FROM comments "
        "WHERE article_id=? ORDER BY created_at ASC, id ASC", (aid,)
    ).fetchall()
    dirty = False                       # 老评论缺归属地：顺手补一次（同 IP 走缓存）
    for r in crows:
        if not r["ip_geo"] and r["ip"] and not _ip_private(r["ip"]):
            geo = ip_geo(r["ip"])
            if geo:
                db.execute("UPDATE comments SET ip_geo=? WHERE id=?", (geo, r["id"]))
                dirty = True
    if dirty:
        db.commit()
    comments = _thread_comments(crows, owner=owner_unlocked())
    is_owner = owner_unlocked()
    resp = make_response(render_template(
        "article.html", post=post, body_html=body_html, outline=outline, comments=comments,
        can_edit=is_owner, cerr=cerr, cmt_parent=cmt_parent,
        captcha_token=captcha_issue(),
        cmt_total=sum(1 + len(c["replies"]) for c in comments),
        cmt_name=(unquote(request.cookies.get("petal_name", ""))
                  if prefill_name is None else prefill_name),
        cmt_content=prefill_content or "",
    ))
    if is_owner:                 # 站长那份 HTML 里有完整 IP：别让浏览器 / 中间层留下副本
        resp.headers["Cache-Control"] = "no-store, private"
    return resp


def _thread_comments(rows, owner=False):
    """把评论整理成「顶层 + 其下回复」两级：回复的回复也挂在同一条线程里，标出回复对象。

    owner 只影响 IP 怎么显示：站长看完整地址，其他人看 60.**.**.67 + 归属地。
    完整 IP 只出现在站长那份 HTML 里（服务端渲染时就定好），不走任何接口。
    """
    nodes = {}
    threads = []
    for r in rows:
        node = {
            "id": r["id"], "name": r["author_name"] or "访客",
            "ip": r["ip"] or "",
            # 站长看完整地址，其他人只看 60.**.**.67；归属地两边都显示
            "ip_show": (r["ip"] or "") if owner else mask_ip(r["ip"] or ""),
            "ip_geo": ((r["ip_geo"] if "ip_geo" in r.keys() else "")
                       or ip_geo(r["ip"] or "")),
            "content": r["content"],
            "created": fmt_dt(r["created_at"]),
            "replies": [], "reply_to": "",
        }
        nodes[r["id"]] = node
        parent = nodes.get(r["parent_id"])
        if parent is None:               # 顶层（或被删掉的父评论留下的孤儿）
            threads.append(node)
        else:
            node["reply_to"] = parent["name"]
            root = parent.get("root") or parent
            node["root"] = root
            root["replies"].append(node)
    return threads


# ----------------------------------------------------------------------
# 文章发布 / 编辑 / 删除（站长口令解锁后可用）
# ----------------------------------------------------------------------
def _article_payload():
    src = (request.get_json(silent=True) or {}) if request.is_json else request.form
    raw_created = (src.get("created") or "").strip()
    parsed = parse_created(raw_created)
    status = (src.get("status") or "").strip().lower()
    return {
        "title": (src.get("title") or "").strip(),
        "content": src.get("content") or "",
        "summary": (src.get("summary") or "").strip(),
        "tags": clean_tags(src.get("tags")),
        "pin": _to_pin(src.get("pin")),
        "status": ST_DRAFT if status == ST_DRAFT else ST_PUBLISHED,
        "flags": clean_flags(src.get("flags")),
        "icon": clean_icon(src.get("icon")),
        "problem": _clean_problem_url(src.get("problem")),
        "created_input": raw_created,
        "created_utc": parsed if isinstance(parsed, str) else None,
        "created_bad": parsed is False,
        "as_json": request.is_json,
    }


_PROBLEM_URL_RE = re.compile(r"(?i)^https?://[^\s/]+\.?[^\s/]*")


def _clean_problem_url(value):
    """题解文章的「原题链接」（可选）：空 → ''，不合法 → None，合法 → 原样存（补全 http 前缀）。"""
    s = (value or "").strip()
    if not s:
        return ""
    if len(s) > 500 or " " in s or "\n" in s:
        return None
    if not re.match(r"(?i)^https?://", s):
        if "." not in s:
            return None
        s = "https://" + s.lstrip("/")
    return s if _PROBLEM_URL_RE.match(s) else None


_PROBLEM_IN_URL = re.compile(r"luogu\.com\.cn/problem/([A-Za-z0-9_]+)")


def _problem_id(*texts):
    """从标题或链接里认出题号（~luoguP1001 / .../problem/P1001），认不出返回 ''。"""
    for t in texts:
        t = t or ""
        m = md_math._LUOGU_REF.search(t) or _PROBLEM_IN_URL.search(t)
        if m:
            return md_math._luogu_id(m.group(1))
    return ""


def _to_pin(value):
    try:
        n = int(str(value or "0").strip() or 0)
    except (TypeError, ValueError):
        return 0
    return max(PIN_MIN, min(PIN_MAX, n))   # 置顶量可正可负：负数把文章压到后面


def _validate_article(title, content, status=ST_PUBLISHED):
    if not title or len(title) > MAX_TITLE:
        return "标题不能为空" if not title else "标题过长"
    if len(content) > MAX_CONTENT:
        return "正文过长"
    if status != ST_DRAFT and not content.strip():
        return "正文不能为空"          # 草稿允许只写个标题先存着
    return None


def _created_error(data):
    if data.get("created_bad"):
        return "发布时间格式不正确"
    return None


def _problem_error(data):
    if data.get("problem") is None:
        return "原题链接不正确"
    return None


@app.route("/write", methods=["GET", "POST"])
def write_article():
    gate = _required_owner()
    if gate:
        return gate
    if request.method == "POST":
        data = _article_payload()
        err = (_validate_article(data["title"], data["content"], data["status"])
               or _created_error(data) or _problem_error(data))
        if err:
            if data["as_json"]:
                return jsonify(error=err), 400
            draft = {"title": data["title"], "content_md": data["content"],
                     "summary": data["summary"], "tags": data["tags"],
                     "pin": data["pin"], "flags": data["flags"],
                     "icon": data["icon"], "status": data["status"],
                     "problem_url": data["problem"] or "",
                     "created_at": data["created_utc"] or ""}
            return render_template("editor.html", error=err, post=draft)
        db = get_db()
        stamp = now_str()
        # 新文章的「修改时间」等于创建时间：没改过就没有修改日志
        created = data["created_utc"] or stamp
        cur = db.execute(
            "INSERT INTO articles(title, summary, content_md, tags, pin, "
            "status, flags, icon, problem_url, created_at, updated_at) "
            "VALUES(?,?,?,?,?,?,?,?,?,?,?)",
            (data["title"], data["summary"][:300], data["content"],
             data["tags"], data["pin"], data["status"], data["flags"], data["icon"],
             data["problem"], created, created),
        )
        db.commit()
        if data["as_json"]:
            return jsonify(ok=True, id=cur.lastrowid, status=data["status"])
        if data["status"] == ST_DRAFT:
            return redirect(url_for("drafts"))
        return redirect(url_for("article", aid=cur.lastrowid))
    return render_template("editor.html", post=None)


@app.route("/a/<int:aid>/edit", methods=["GET", "POST"])
def edit_article(aid):
    gate = _required_owner()
    if gate:
        return gate
    db = get_db()
    row = db.execute("SELECT * FROM articles WHERE id=?", (aid,)).fetchone()
    if not row:
        abort(404)
    if request.method == "POST":
        data = _article_payload()
        err = (_validate_article(data["title"], data["content"], data["status"])
               or _created_error(data) or _problem_error(data))
        if err:
            if data["as_json"]:
                return jsonify(error=err), 400
            draft = dict(row)
            draft.update(title=data["title"], content_md=data["content"],
                         summary=data["summary"], tags=data["tags"],
                         pin=data["pin"], flags=data["flags"], icon=data["icon"],
                         status=data["status"],
                         problem_url=data["problem"] if data["problem"] is not None
                         else row["problem_url"],
                         created_at=data["created_utc"] or row["created_at"])
            return render_template("editor.html", error=err, post=draft)
        # 只有「发布」才刷新修改时间；存草稿不动它（草稿本来就不该出现在修改日志里）
        updated = now_str() if data["status"] == ST_PUBLISHED else row["updated_at"]
        db.execute(
            "UPDATE articles SET title=?, summary=?, content_md=?, tags=?, pin=?, "
            "status=?, flags=?, icon=?, problem_url=?, created_at=?, updated_at=? "
            "WHERE id=?",
            (data["title"], data["summary"][:300], data["content"], data["tags"],
             data["pin"], data["status"], data["flags"], data["icon"],
             data["problem"], data["created_utc"] or row["created_at"], updated, aid),
        )
        db.commit()
        if data["as_json"]:
            return jsonify(ok=True, id=aid, status=data["status"])
        if data["status"] == ST_DRAFT:
            return redirect(url_for("drafts"))
        return redirect(url_for("article", aid=aid))
    return render_template("editor.html", post=dict(row))


@app.route("/a/<int:aid>/publish", methods=["POST"])
def publish_article(aid):
    """草稿箱里一键发布。"""
    gate = _required_owner()
    if gate:
        return gate
    db = get_db()
    if not db.execute("SELECT id FROM articles WHERE id=?", (aid,)).fetchone():
        abort(404)
    db.execute("UPDATE articles SET status=?, updated_at=? WHERE id=?",
               (ST_PUBLISHED, now_str(), aid))
    db.commit()
    return redirect(url_for("article", aid=aid))


@app.route("/drafts")
def drafts():
    """草稿箱：只有站长能进（顶栏那个粉色文本链接）。"""
    if not owner_unlocked():
        return redirect(url_for("admin_entry", next="/drafts"))
    rows = get_db().execute(
        "SELECT * FROM articles WHERE status=? ORDER BY created_at DESC, id DESC",
        (ST_DRAFT,)).fetchall()
    return render_template("drafts.html", drafts=[{
        "id": r["id"], "title": r["title"], "tags": tag_list(r["tags"]),
        "created": fmt_dt(r["created_at"]),
        "flags": flag_list(r["flags"]), "icon": r["icon"],
    } for r in rows])


@app.route("/a/<int:aid>/delete", methods=["POST"])
def delete_article(aid):
    gate = _required_owner()
    if gate:
        return gate
    db = get_db()
    if not db.execute("SELECT id FROM articles WHERE id=?", (aid,)).fetchone():
        abort(404)
    db.execute("DELETE FROM comments WHERE article_id=?", (aid,))
    db.execute("DELETE FROM articles WHERE id=?", (aid,))
    db.commit()
    return redirect(url_for("index"))


# ----------------------------------------------------------------------
# 后台管理页 /manage（仅站长）：置顶量 / 创建时间 / 修改时间 / 状态，一键进编辑页
# ----------------------------------------------------------------------
@app.route("/manage")
def manage_page():
    """所有文章（含草稿）的一行式管理表：改完点保存即生效。

    这里改的 created_at / updated_at 是「手写进库」的，编辑器发布时 updated_at
    仍会被覆盖成当前时间 —— 只有这个页面写进去的修改时间能留下来（需求如此）。
    """
    if not owner_unlocked():
        return redirect(url_for("admin_entry", next="/manage"))
    rows = get_db().execute(
        "SELECT a.*, (SELECT COUNT(*) FROM comments c WHERE c.article_id=a.id) cmt "
        "FROM articles a ORDER BY a.pin DESC, a.created_at DESC, a.id DESC").fetchall()
    posts = [{
        "id": r["id"], "title": r["title"], "status": r["status"],
        "draft": r["status"] != ST_PUBLISHED, "pin": r["pin"],
        "created": fmt_dt(r["created_at"]), "updated": fmt_dt(r["updated_at"]),
        "created_raw": r["created_at"], "updated_raw": r["updated_at"],
        "views": r["views"], "cmt": r["cmt"], "tags": tag_list(r["tags"]),
        "edited": r["updated_at"] != r["created_at"], "icon": r["icon"],
    } for r in rows]
    return render_template("manage.html", posts=posts, total=len(posts))


@app.route("/api/manage/<int:aid>", methods=["POST"])
def api_manage_article(aid):
    """保存一条文章的置顶量 / 创建时间 / 修改时间 / 状态（仅站长）。"""
    gate = _required_owner()
    if gate:
        return gate
    db = get_db()
    row = db.execute("SELECT * FROM articles WHERE id=?", (aid,)).fetchone()
    if not row:
        return jsonify(error="文章不存在"), 404
    data = request.get_json(silent=True) or {}
    created = parse_created(data.get("created"))
    updated = parse_created(data.get("updated"))
    if created is False:
        return jsonify(error="创建时间格式不正确"), 400
    if updated is False:
        return jsonify(error="修改时间格式不正确"), 400
    created = created or row["created_at"]
    updated = updated or row["updated_at"]
    if created > updated:
        updated = created            # 修改不可能早于创建，别让手滑把自己绕进去
    status = ST_DRAFT if str(data.get("status") or "").lower() == ST_DRAFT else ST_PUBLISHED
    pin = _to_pin(data.get("pin"))
    db.execute("UPDATE articles SET pin=?, status=?, created_at=?, updated_at=? "
               "WHERE id=?", (pin, status, created, updated, aid))
    db.commit()
    return jsonify(ok=True, id=aid, pin=pin, status=status,
                   created=fmt_dt(created), updated=fmt_dt(updated),
                   edited=updated != created)


# ----------------------------------------------------------------------
# 评论：填名字 + 图形验证码，无需登录
# ----------------------------------------------------------------------
_COMMENT_ERR = {
    "name": "名字不合法：不能为空、最多 20 字，也不能带 < > 或换行",
    "content": "评论内容为空，或者太长了（最多 5000 字）",
    "rate": "提交太频繁了，过几分钟再来",
    "captcha": "验证码不正确，已经给你换了一张（评论内容还在）",
    "slow": "发言太快，15 秒后再试",
}


def _comment_failed(aid, err, parent_id, name, content):
    """评论没提交成功：名字和正文原样退回，别让人白打一遍。

    - fetch（页面正常走的路径）：回 JSON，前端只换验证码，输入框一个字不动；
    - 原生表单（没 JS）：直接重渲染文章页，把内容回填进 textarea。
      不再「跳一下页面、内容全没了」。
    """
    if _wants_json():
        token = captcha_issue()
        return jsonify(ok=False, error=err,
                       message=_COMMENT_ERR.get(err, "提交失败，请稍后再试"),
                       captcha={"token": token,
                                "url": url_for("captcha_image", t=token)}), 400
    return _article_page(aid, cerr=err, cmt_parent=parent_id,
                         prefill_name=name, prefill_content=content,
                         count_view=False)


@app.route("/a/<int:aid>/comment", methods=["POST"])
def add_comment(aid):
    db = get_db()
    row = db.execute("SELECT id, status FROM articles WHERE id=?", (aid,)).fetchone()
    if not row:
        abort(404)
    if (row["status"] or ST_PUBLISHED) == ST_DRAFT and not owner_unlocked():
        abort(404)          # 草稿连链接都打不开，自然也不该被挂评论
    name = (request.form.get("name") or "").strip()
    content = (request.form.get("content") or "").strip()
    captcha = request.form.get("captcha") or ""
    captcha_token = request.form.get("captcha_token") or ""
    client_ip = ip_of()                 # 限流和入库用同一个值
    try:
        parent_id = int(request.form.get("parent_id") or 0)
    except (TypeError, ValueError):
        parent_id = 0
    if parent_id:                       # 只允许回复本文章里存在的评论
        ok = db.execute("SELECT id FROM comments WHERE id=? AND article_id=?",
                        (parent_id, aid)).fetchone()
        if not ok:
            parent_id = 0

    err = ""
    if not name or len(name) > MAX_NAME or re.search(r"[<>\r\n\t]", name):
        err = "name"
    elif not content or len(content) > MAX_COMMENT:
        err = "content"
    # 限流必须排在验证码前面。captcha_ok() 是「答对才通过」，把它放前面等于
    # 完全不限制尝试次数：答错的请求一条都不计数，刷验证码 / 爆破都是免费通道。
    elif not rate_ok("cmt", client_ip, *COMMENT_RATE):
        err = "rate"
    elif not captcha_ok(captcha_token, captcha):
        err = "captcha"
    else:
        last = session.get("last_cmt", 0)
        if time.time() - float(last) < COMMENT_COOLDOWN:
            err = "slow"
    if err:
        return _comment_failed(aid, err, parent_id, name, content)
    cur = db.execute(
        "INSERT INTO comments(article_id, parent_id, author_name, ip, ip_geo, content) "
        "VALUES(?,?,?,?,?,?)",
        (aid, parent_id, name, client_ip, ip_geo(client_ip), content),
    )
    db.commit()
    session["last_cmt"] = time.time()
    cid = cur.lastrowid
    if _wants_json():
        resp = jsonify(ok=True, id=cid,
                       redirect=url_for("article", aid=aid) + "#comments")
    else:
        resp = redirect(url_for("article", aid=aid) + "#comments")
    resp.set_cookie("petal_name", quote(name), max_age=30 * 24 * 3600,
                    samesite="Lax", httponly=False)
    # 评论成功 = 本页 :::charge 解锁（把 (文章, 评论) 签名后记进 cookie）
    return _grant_charge(resp, aid, cid)


@app.route("/a/<int:aid>/comment/<int:cid>/delete", methods=["POST"])
def delete_comment(aid, cid):
    gate = _required_owner()
    if gate:
        return gate
    db = get_db()
    if db.execute("SELECT id FROM comments WHERE id=? AND article_id=?",
                  (cid, aid)).fetchone():
        # 连带删掉它下面的所有回复（回复的回复也一起）
        db.execute("""
        WITH RECURSIVE sub(id) AS (
            SELECT ? UNION ALL
            SELECT c.id FROM comments c JOIN sub ON c.parent_id = sub.id
        )
        DELETE FROM comments WHERE id IN (SELECT id FROM sub)
        """, (cid,))
        db.commit()
    return redirect(url_for("article", aid=aid) + "#comments")


# ----------------------------------------------------------------------
# 管理入口 /admin（不在页面上露出口子，直接访问这个地址）：设置 / 输入 / 更换口令
# ----------------------------------------------------------------------
@app.route("/admin", methods=["GET", "POST"])
def admin_entry():
    nxt = safe_next(request.args.get("next") or request.form.get("next") or "/")
    error = None

    if request.method == "POST":
        action = (request.form.get("action") or "").strip()
        ip = ip_of()
        if action == "lock":
            session.pop("owner", None)
            return redirect(url_for("admin_entry", next=nxt))
        if action == "setup":
            if has_owner_pass() and not owner_unlocked():
                error = "口令已设置"
            else:
                p1 = request.form.get("pass") or ""
                p2 = request.form.get("pass2") or ""
                if len(p1) < MIN_OWNER_PASS:
                    error = f"口令至少 {MIN_OWNER_PASS} 位"
                elif len(p1) > MAX_OWNER_PASS:
                    error = f"口令最多 {MAX_OWNER_PASS} 位"
                elif p1 != p2:
                    error = "两次输入的口令不一致"
                else:
                    set_owner_pass(p1)
                    return redirect(nxt)
        elif action == "unlock":
            if not rate_ok("unlock", ip, *UNLOCK_RATE):
                error = "尝试次数过多"
            elif check_owner_pass(request.form.get("pass")):
                session.permanent = True
                session["owner"] = True
                return redirect(nxt)
            else:
                error = "口令不正确"
        elif action == "change":
            p_new = request.form.get("pass") or ""
            p_new2 = request.form.get("pass2") or ""
            cur = request.form.get("current") or ""
            if not owner_unlocked() and not check_owner_pass(cur):
                error = "当前口令不正确"
            elif len(p_new) < MIN_OWNER_PASS:
                error = f"新口令至少 {MIN_OWNER_PASS} 位"
            elif len(p_new) > MAX_OWNER_PASS:
                error = f"新口令最多 {MAX_OWNER_PASS} 位"
            elif p_new != p_new2:
                error = "两次输入的新口令不一致"
            else:
                set_owner_pass(p_new)
                return redirect(nxt)
        else:
            error = "未知操作"

    return render_template("admin.html", error=error, next_url=nxt,
                           unlocked=owner_unlocked(), has_pass=has_owner_pass())


# ----------------------------------------------------------------------
# 博主资料 / 站点设置（站长）
# ----------------------------------------------------------------------
@app.route("/api/site", methods=["POST"])
def api_site():
    gate = _required_owner()
    if gate:
        return gate
    payload = request.get_json(silent=True) or {}
    upd = []

    def put(key, value, limit=None):
        v = (value or "").strip()
        if limit and len(v) > limit:
            return False
        cfg_set(key, v)
        upd.append(key)
        return True

    if "site_title" in payload:
        if not payload.get("site_title", "").strip() or len(str(payload.get("site_title", ""))) > 40:
            return jsonify(error="站点标题为空或过长"), 400
        put("site_title", payload.get("site_title"))
    if "site_subtitle" in payload:
        put("site_subtitle", payload.get("site_subtitle"), 80)
    if "author_nickname" in payload:
        if not payload.get("author_nickname", "").strip():
            return jsonify(error="昵称不能为空"), 400
        put("author_nickname", payload.get("author_nickname"), 30)
    if "author_bio" in payload:
        put("author_bio", payload.get("author_bio"), MAX_BIO)
    if "footer_text" in payload:
        put("footer_text", payload.get("footer_text"), 200)
    warns = []
    if "links" in payload:
        links = payload.get("links")
        if not isinstance(links, list) or len(links) > MAX_LINKS:
            return jsonify(error=f"友链最多 {MAX_LINKS} 条"), 400
        clean, skipped = clean_links(links)
        cfg_set("author_links", json.dumps(clean, ensure_ascii=False))
        upd.append("links")
        if skipped:
            warns.append(f"{skipped} 条友链已忽略")
    if "contacts" in payload:
        contacts = payload.get("contacts")
        if not isinstance(contacts, list) or len(contacts) > MAX_LINKS:
            return jsonify(error=f"联系方式最多 {MAX_LINKS} 条"), 400
        clean, skipped = clean_links(contacts)
        cfg_set("author_contacts", json.dumps(clean, ensure_ascii=False))
        upd.append("contacts")
        if skipped:
            warns.append(f"{skipped} 条联系方式已忽略")
    if not upd:
        return jsonify(error="没有可更新的字段"), 400
    if warns:
        return jsonify(ok=True, updated=upd, warn="；".join(warns))
    return jsonify(ok=True, updated=upd)


@app.route("/api/avatar", methods=["POST"])
def api_avatar():
    gate = _required_owner()
    if gate:
        return gate
    f = request.files.get("file")
    if not f or not f.filename:
        return jsonify(error="未选择文件"), 400
    url, err = save_avatar(f)
    if err:
        return jsonify(error=err), 400
    return jsonify(ok=True, avatar=url)


@app.route("/api/preview", methods=["POST"])
def api_preview():
    gate = _required_owner()
    if gate:
        return gate
    payload = request.get_json(silent=True) or {}
    md = payload.get("md") or ""
    if len(md) > MAX_CONTENT:
        return jsonify(error="正文过长"), 400
    # 预览只有站长进得来：:::charge 一律按解锁渲染，写的时候就看得见自己藏了什么
    return jsonify(ok=True, html=md_math.md_render(md, ctx={"charge": True}))


# ----------------------------------------------------------------------
# 附件上传（仅站长）
# ----------------------------------------------------------------------
# 扩展名 -> (类别, MIME)。**只认白名单**：.html / .svg / .js / .xml 这类能被浏览器
# 当同源页面或脚本跑起来的一律不收，否则等于给自己开一个存储型 XSS 的上传口。
UPLOAD_KINDS = {
    "png": ("image", "image/png"),
    "jpg": ("image", "image/jpeg"), "jpeg": ("image", "image/jpeg"),
    "gif": ("image", "image/gif"), "webp": ("image", "image/webp"),
    "bmp": ("image", "image/bmp"), "avif": ("image", "image/avif"),
    "mp4": ("video", "video/mp4"), "m4v": ("video", "video/x-m4v"),
    "mov": ("video", "video/quicktime"), "webm": ("video", "video/webm"),
    "ogv": ("video", "video/ogg"),
    "mp3": ("audio", "audio/mpeg"), "m4a": ("audio", "audio/mp4"),
    "ogg": ("audio", "audio/ogg"), "wav": ("audio", "audio/wav"),
    "pdf": ("file", "application/pdf"),
    "zip": ("file", "application/zip"), "7z": ("file", "application/x-7z-compressed"),
    "rar": ("file", "application/vnd.rar"), "tar": ("file", "application/x-tar"),
    "gz": ("file", "application/gzip"),
    "doc": ("file", "application/octet-stream"),
    "docx": ("file", "application/octet-stream"),
    "xls": ("file", "application/octet-stream"),
    "xlsx": ("file", "application/octet-stream"),
    "ppt": ("file", "application/octet-stream"),
    "pptx": ("file", "application/octet-stream"),
    "txt": ("file", "text/plain"),
    "md": ("file", "text/plain"),
    "csv": ("file", "text/csv"),
    "json": ("file", "application/json"),
    "log": ("file", "text/plain"),
    "py": ("file", "text/plain"),
    "c": ("file", "text/plain"),
    "h": ("file", "text/plain"),
    "cpp": ("file", "text/plain"),
    "hpp": ("file", "text/plain"),
    "java": ("file", "text/plain"),
    "pas": ("file", "text/plain"),
    "tex": ("file", "text/plain"),
}
# 存盘路径 = 年/月/原文件名：文件名可以带中文和空格（不再用随机名），
# 但段内不许出现 / \ 与控制字符，也不许出现 ..，路径穿越从形态上就被堵死。
_UPLOAD_REL_RE = re.compile(r"^\d{4}/\d{2}/[^/\\\x00-\x1f\x7f]{1,180}$")
_UPLOAD_UID_RE = re.compile(r"^[0-9a-f]{24}$")
# 落盘前要剔除的字符：Windows 不允许的 + 控制字符
_NAME_BAD = re.compile(r'[\x00-\x1f\x7f<>:"/\\|?*]+')
_WIN_RESERVED = {"con", "prn", "aux", "nul",
                 *(f"com{i}" for i in range(1, 10)),
                 *(f"lpt{i}" for i in range(1, 10))}
# 扩展名别名：同一个真实类型可能有多个后缀
_MAGIC_ALIAS = {"jpeg": "jpg", "m4v": "mp4", "mov": "mp4", "ogv": "ogg",
                "m4a": "mp4", "docx": "zip", "xlsx": "zip", "pptx": "zip",
                "7z": "7z", "tar": "tar"}


def _magic_type(head):
    """按文件头认出真实类型；认不出来返回空串。

    扩展名是上传方说了算的，不能只信它 —— 尤其是图片 / 视频 / 音频这几类会**内联**回给
    浏览器的，必须确认内容真的是那个东西。
    """
    if head[:8] == b"\x89PNG\r\n\x1a\n":
        return "png"
    if head[:3] == b"\xff\xd8\xff":
        return "jpg"
    if head[:6] in (b"GIF87a", b"GIF89a"):
        return "gif"
    if head[:2] == b"BM":
        return "bmp"
    if len(head) >= 12 and head[:4] == b"RIFF" and head[8:12] == b"WEBP":
        return "webp"
    if len(head) >= 12 and head[:4] == b"RIFF" and head[8:12] == b"WAVE":
        return "wav"
    if len(head) >= 12 and head[4:8] == b"ftyp":
        return "avif" if head[8:12] in (b"avif", b"avis") else "mp4"
    if head[:4] == b"\x1aE\xdf\xa3":
        return "webm"
    if head[:4] == b"OggS":
        return "ogg"
    if head[:3] == b"ID3" or head[:2] in (b"\xff\xfb", b"\xff\xf3", b"\xff\xf2"):
        return "mp3"
    if head[:4] == b"%PDF":
        return "pdf"
    if head[:4] == b"PK\x03\x04":
        return "zip"
    if head[:6] == b"7z\xbc\xaf\x27\x1c":
        return "7z"
    if head[:4] == b"Rar!":
        return "rar"
    if head[:2] == b"\x1f\x8b":
        return "gz"
    return ""


def _upload_ext(filename):
    """取一个合法的小写扩展名；没有 / 不合法返回空串。"""
    name = (filename or "").replace("\\", "/").rsplit("/", 1)[-1]
    if "." not in name:
        return ""
    ext = name.rsplit(".", 1)[-1].strip().lower()
    return ext if re.fullmatch(r"[a-z0-9]{1,5}", ext) else ""


def _safe_stem(name):
    """原始文件名 -> 能落盘的 stem（不含扩展名）。

    不再用随机名：磁盘上就是「洛谷题解.md」这个样子，下载下来也对得上。
    """
    base = (name or "").replace("\\", "/").rsplit("/", 1)[-1]
    if "." in base:
        base = base.rsplit(".", 1)[0]
    base = _NAME_BAD.sub("", base)
    base = re.sub(r"\s+", " ", base).strip(" .")
    base = base[:MAX_NAME_LEN].strip(" .")
    if not base:
        base = "文件"
    if base.split(".")[0].strip().lower() in _WIN_RESERVED:
        base = "_" + base
    return base


def _unique_name(target_dir, stem, ext):
    """同名不覆盖：abc.png / abc (2).png / abc (3).png …"""
    tail = "." + ext if ext else ""
    for i in range(1, 1000):
        fname = stem + tail if i == 1 else "%s (%d)%s" % (stem, i, tail)
        if not os.path.exists(os.path.join(target_dir, fname)):
            return fname
    return "%s-%s%s" % (stem, secrets.token_hex(4), tail)


def _part_dir(uid):
    return os.path.join(UPLOAD_PARTS, uid)


def _part_files(uid):
    """已经收到的分片下标（升序）——以磁盘为准，断点续传才靠得住。"""
    out = []
    try:
        for fn in os.listdir(_part_dir(uid)):
            if fn.endswith(".part") and fn[:-5].isdigit():
                out.append(int(fn[:-5]))
    except OSError:
        pass
    return sorted(out)


def _drop_session(uid):
    shutil.rmtree(_part_dir(uid), ignore_errors=True)
    try:
        db = get_db()
        db.execute("DELETE FROM upload_parts WHERE id=?", (uid,))
        db.commit()
    except sqlite3.Error:
        pass


def _gc_parts():
    """清掉几天前没拼完的残片（启动时跑一次，不占着磁盘不放）。"""
    cutoff = time.time() - PART_TTL
    try:
        names = os.listdir(UPLOAD_PARTS)
    except OSError:
        return
    for name in names:
        d = os.path.join(UPLOAD_PARTS, name)
        try:
            if os.path.isdir(d) and os.path.getmtime(d) < cutoff:
                shutil.rmtree(d, ignore_errors=True)
        except OSError:
            pass
    try:
        conn = sqlite3.connect(DB_PATH)
        old = (datetime.now(timezone.utc) - timedelta(seconds=PART_TTL)
               ).strftime("%Y-%m-%d %H:%M:%S")
        conn.execute("DELETE FROM upload_parts WHERE updated_at < ?", (old,))
        conn.commit()
        conn.close()
    except sqlite3.Error:
        pass


def _upload_basename(filename, keep_ext):
    """展示名：去掉路径分隔符与控制字符，限量 120 字。"""
    name = (filename or "").replace("\\", "/").rsplit("/", 1)[-1]
    name = re.sub(r"[\r\n\t]+", " ", name).strip()[:120]
    if not keep_ext and "." in name:
        name = name.rsplit(".", 1)[0]
    return name or "文件"


# ----------------------------------------------------------------------
# 分片上传：init -> chunk * N -> complete
#
# 没有「文件大小上限」这件事，唯一的原因是它真的不需要：一片 4MB，服务端收一片存一片，
# 内存占用与文件大小无关。断点续传 = 前端把 uid 和已传分片存 localStorage，下次 init
# 带上 uid，服务端把磁盘上已经有的分片号回给前端，只补缺的那些。
# ----------------------------------------------------------------------
@app.route("/api/upload/init", methods=["POST"])
def api_upload_init():
    """开一个上传会话（同 uid 同文件同大小 = 续传）。"""
    gate = _required_owner()
    if gate:
        return gate
    data = request.get_json(silent=True) or {}
    raw_name = (data.get("name") or "").strip()
    name = _upload_basename(raw_name, True)
    ext = _upload_ext(raw_name)
    kind = UPLOAD_KINDS.get(ext, ("", ""))[0]
    if not kind:
        return jsonify(error="「%s」的类型不支持上传" % name), 400
    try:
        size = int(data.get("size"))
    except (TypeError, ValueError):
        return jsonify(error="文件大小不对"), 400
    if size <= 0:
        return jsonify(error="「%s」是空文件" % name), 400
    total = max(1, (size + CHUNK_SIZE - 1) // CHUNK_SIZE)
    uid = (data.get("uid") or "").strip().lower()
    keep = bool(_UPLOAD_UID_RE.match(uid))
    if keep:
        row = get_db().execute("SELECT * FROM upload_parts WHERE id=?", (uid,)).fetchone()
        # 换了文件 / 换了大小就不能接着拼，否则拼出来的是两个文件的和
        if not row or row["size"] != size or row["name"] != name or row["total"] != total:
            keep = False
    if not keep:
        uid = secrets.token_hex(12)
    try:
        os.makedirs(_part_dir(uid), exist_ok=True)
    except OSError:
        return jsonify(error="服务器无法创建上传目录"), 500
    got = _part_files(uid)
    db = get_db()
    db.execute(
        "INSERT INTO upload_parts(id, name, ext, kind, size, total, received, created_at, updated_at) "
        "VALUES(?,?,?,?,?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET "
        "kind=excluded.kind, received=excluded.received, updated_at=excluded.updated_at",
        (uid, name, ext, kind, size, total, len(got), now_str(), now_str()))
    db.commit()
    return jsonify(ok=True, uid=uid, chunk_size=CHUNK_SIZE, total=total, size=size,
                   received=got, name=name, kind=kind)


@app.route("/api/upload/chunk", methods=["POST"])
def api_upload_chunk():
    """收一片：原样字节流 POST，?uid=…&index=…（从 0 开始）。"""
    gate = _required_owner()
    if gate:
        return gate
    uid = (request.args.get("uid") or "").strip().lower()
    row = None
    if _UPLOAD_UID_RE.match(uid):
        row = get_db().execute("SELECT * FROM upload_parts WHERE id=?", (uid,)).fetchone()
    if not row:
        return jsonify(error="上传会话不存在或已过期"), 400
    try:
        index = int(request.args.get("index"))
    except (TypeError, ValueError):
        return jsonify(error="分片序号不对"), 400
    total, size = row["total"], row["size"]
    if index < 0 or index >= total:
        return jsonify(error="分片序号越界"), 400
    data = request.get_data(cache=False)
    if len(data) > MAX_CHUNK:
        return jsonify(error="分片过大"), 400
    want = size - CHUNK_SIZE * (total - 1) if index == total - 1 else CHUNK_SIZE
    if len(data) != want:
        return jsonify(error="分片 %d 应为 %d 字节，实际 %d" % (index + 1, want, len(data))), 400
    path = os.path.join(_part_dir(uid), "%d.part" % index)
    try:
        os.makedirs(_part_dir(uid), exist_ok=True)
        with open(path + ".tmp", "wb") as fh:
            fh.write(data)
        os.replace(path + ".tmp", path)
    except OSError:
        return jsonify(error="服务器写入失败"), 500
    got = _part_files(uid)
    db = get_db()
    db.execute("UPDATE upload_parts SET received=?, updated_at=? WHERE id=?",
               (len(got), now_str(), uid))
    db.commit()
    return jsonify(ok=True, index=index, received=got, total=total)


@app.route("/api/upload/complete", methods=["POST"])
def api_upload_complete():
    """拼成正式文件，回一条上传记录（含 Markdown / 直链）。"""
    gate = _required_owner()
    if gate:
        return gate
    uid = (str((request.get_json(silent=True) or {}).get("uid") or "")).strip().lower()
    row = None
    if _UPLOAD_UID_RE.match(uid):
        row = get_db().execute("SELECT * FROM upload_parts WHERE id=?", (uid,)).fetchone()
    if not row:
        return jsonify(error="上传会话不存在或已过期"), 400
    total, size, ext, kind = row["total"], row["size"], row["ext"], row["kind"]
    got = set(_part_files(uid))
    missing = [i for i in range(total) if i not in got]
    if missing:
        return jsonify(error="还有 %d 片没传完" % len(missing),
                       missing=missing[:200], total=total), 400
    rel_dir = datetime.now(BJ_TZ).strftime("%Y/%m")
    target_dir = os.path.join(UPLOAD_ROOT, *rel_dir.split("/"))
    try:
        os.makedirs(target_dir, exist_ok=True)
    except OSError:
        return jsonify(error="服务器无法创建上传目录"), 500
    fname = _unique_name(target_dir, _safe_stem(row["name"]), ext)
    full = os.path.join(target_dir, fname)
    tmp = full + ".part"
    head = b""
    try:
        with open(tmp, "wb") as out:
            for i in range(total):
                with open(os.path.join(_part_dir(uid), "%d.part" % i), "rb") as fh:
                    if i == 0:
                        head = fh.read(64)
                        fh.seek(0)
                    shutil.copyfileobj(fh, out, 1024 * 1024)
        written = os.path.getsize(tmp)
        if written != size:
            os.remove(tmp)
            return jsonify(error="拼接后大小不符（%d ≠ %d），请重新上传" % (written, size)), 400
        if kind != "file":       # 会内联回浏览器的几类：内容必须和扩展名对得上
            real = _magic_type(head)
            if not real or _MAGIC_ALIAS.get(ext, ext) != real:
                os.remove(tmp)
                return jsonify(error="「%s」的内容与扩展名不符" % row["name"]), 400
        os.replace(tmp, full)    # 原子改名：断电也不会留下半个正式文件
    except OSError:
        return jsonify(error="服务器写入失败"), 500
    rel = "%s/%s" % (rel_dir, fname)
    rowid = 0
    try:                         # 落盘成功即可用；入库失败不该让整次上传失败
        cur = get_db().execute(
            "INSERT INTO uploads(rel, name, ext, kind, size, created_at) "
            "VALUES(?,?,?,?,?,?)",
            (rel, row["name"], ext, kind, size, now_str()))
        get_db().commit()
        rowid = cur.lastrowid
    except sqlite3.Error:
        rowid = 0
    _drop_session(uid)
    return jsonify(ok=True, file=_upload_entry(rel, row["name"], ext, kind, size, rowid))


@app.route("/api/upload/abort", methods=["POST"])
def api_upload_abort():
    """放弃这次上传，把分片清掉。"""
    gate = _required_owner()
    if gate:
        return gate
    uid = (str((request.get_json(silent=True) or {}).get("uid") or "")).strip().lower()
    if _UPLOAD_UID_RE.match(uid):
        _drop_session(uid)
    return jsonify(ok=True)


def _upload_markdown(kind, label, url):
    """按类型给出对应的嵌入写法（和 md_math 认的三条指令一致）。"""
    if kind == "image":
        return "![%s](%s)" % (label, url)
    # 视频 / 音频不再内嵌播放器，统一走 *[]() 文件卡片（需求：取消视频嵌入）
    return "*[%s](%s)" % (label, url)


def _upload_entry(rel, name, ext, kind, size, uid=0, created=None):
    """给前端 / 模板用的一条上传记录。"""
    url = "/u/" + quote(rel, safe="/")
    label = name.rsplit(".", 1)[0] if (kind != "file" and "." in name) else name
    try:
        base = request.url_root.rstrip("/")
    except RuntimeError:                     # 不在请求里（理论上不会）
        base = ""
    return {
        "id": uid, "rel": rel, "url": url, "abs_url": base + url,
        "name": name, "label": label, "ext": ext, "kind": kind, "size": size,
        "markdown": _upload_markdown(kind, label, url),
        "created": fmt_dt(created) if created else "",
        "is_image": kind == "image",
    }


@app.route("/u/<path:rel>")
def upload_file(rel):
    """附件的唯一出口：路径形态写死，普通附件一律 attachment 强制下载。

    上传目录刻意不在 static/ 下 —— Flask 的静态路由会按扩展名猜 MIME 直接内联，
    那样一个 .txt 也可能被当成页面渲染。这里只有图片 / 音频 / 视频内联，其余全下载。
    """
    if not _UPLOAD_REL_RE.match(rel or ""):
        abort(404)
    ext = rel.rsplit(".", 1)[-1].lower()
    kind, mime = UPLOAD_KINDS.get(ext, ("file", "application/octet-stream"))
    try:
        resp = send_from_directory(UPLOAD_ROOT, rel, mimetype=mime, conditional=True)
    except Exception:
        abort(404)
    resp.headers["X-Content-Type-Options"] = "nosniff"
    resp.headers["Content-Disposition"] = (
        "inline" if kind != "file" else "attachment; filename*=UTF-8''" + quote(rel.rsplit("/", 1)[-1]))
    resp.headers["Accept-Ranges"] = "bytes"     # 断点续传 / 拖进度条都靠它
    resp.headers["Cache-Control"] = "public, max-age=31536000, immutable"
    return resp


# ----------------------------------------------------------------------
# 上传页 /files（仅站长）：传文件拿 Markdown / 直链，也能翻以前传过的
# ----------------------------------------------------------------------
UPLOAD_PAGE_SIZE = 60
UPLOAD_KIND_LABEL = [("image", "图片"), ("video", "视频"), ("audio", "音频"), ("file", "文件")]


def _sync_uploads():
    """让 uploads/ 目录与 uploads 表对上。

    老版本上传的文件没有入库记录，这里按目录补进去；反过来，表里有、磁盘上已经没有的
    行也删掉（手工清理过目录之后列表才不会是幽灵条目）。
    """
    db = get_db()
    known = {r["rel"] for r in db.execute("SELECT rel FROM uploads")}
    added = 0
    for dirpath, dirs, filenames in os.walk(UPLOAD_ROOT):
        dirs[:] = [d for d in dirs if not d.startswith(".")]   # 跳过 .parts 分片暂存区
        for fn in filenames:
            full = os.path.join(dirpath, fn)
            rel = os.path.relpath(full, UPLOAD_ROOT).replace(os.sep, "/")
            if rel in known or not _UPLOAD_REL_RE.match(rel):
                continue
            ext = rel.rsplit(".", 1)[-1].lower()
            kind = UPLOAD_KINDS.get(ext, ("file", ""))[0]
            try:
                st = os.stat(full)
            except OSError:
                continue
            db.execute(
                "INSERT OR IGNORE INTO uploads(rel, name, ext, kind, size, created_at) "
                "VALUES(?,?,?,?,?,?)",
                (rel, fn, ext, kind, st.st_size,
                 datetime.fromtimestamp(st.st_mtime, timezone.utc)
                 .strftime("%Y-%m-%d %H:%M:%S")))
            added += 1
    removed = 0
    for r in list(db.execute("SELECT id, rel FROM uploads")):
        p = os.path.join(UPLOAD_ROOT, *r["rel"].split("/"))
        if not os.path.isfile(p):
            db.execute("DELETE FROM uploads WHERE id=?", (r["id"],))
            removed += 1
    if added or removed:
        db.commit()


@app.route("/files")
def uploads_page():
    """上传页：传完直接给 Markdown 与直链，下面列的是以前传过的东西。"""
    if not owner_unlocked():
        return redirect(url_for("admin_entry", next="/files"))
    _sync_uploads()
    db = get_db()
    kind = (request.args.get("kind") or "").strip()
    if kind not in dict(UPLOAD_KIND_LABEL):
        kind = ""
    where, args = (" WHERE kind=?", [kind]) if kind else ("", [])
    total = db.execute("SELECT COUNT(*) c FROM uploads" + where, args).fetchone()["c"]
    total_all = db.execute("SELECT COUNT(*) c FROM uploads").fetchone()["c"]
    used = db.execute("SELECT COALESCE(SUM(size),0) s FROM uploads").fetchone()["s"]
    try:
        page = max(1, int(request.args.get("page") or 1))
    except (TypeError, ValueError):
        page = 1
    pages = max(1, (total + UPLOAD_PAGE_SIZE - 1) // UPLOAD_PAGE_SIZE)
    page = min(page, pages)
    rows = db.execute(
        "SELECT * FROM uploads" + where +
        " ORDER BY created_at DESC, id DESC LIMIT ? OFFSET ?",
        args + [UPLOAD_PAGE_SIZE, (page - 1) * UPLOAD_PAGE_SIZE]).fetchall()
    items = [_upload_entry(r["rel"], r["name"], r["ext"], r["kind"], r["size"],
                           r["id"], r["created_at"]) for r in rows]
    counts = {r["kind"]: r["n"] for r in
              db.execute("SELECT kind, COUNT(*) n FROM uploads GROUP BY kind")}
    return render_template("uploads.html", items=items, cur_kind=kind, page=page,
                           pages=pages, total=total, total_all=total_all, used=used,
                           counts=counts, kinds=UPLOAD_KIND_LABEL)


@app.route("/files/<int:uid>/delete", methods=["POST"])
def delete_upload(uid):
    gate = _required_owner()
    if gate:
        return gate
    db = get_db()
    row = db.execute("SELECT rel FROM uploads WHERE id=?", (uid,)).fetchone()
    if row:
        db.execute("DELETE FROM uploads WHERE id=?", (uid,))
        db.commit()
        path = os.path.join(UPLOAD_ROOT, *row["rel"].split("/"))
        # 再保险一次：只删 uploads/ 目录里的东西
        if os.path.abspath(path).startswith(os.path.abspath(UPLOAD_ROOT) + os.sep):
            try:
                os.remove(path)
            except OSError:
                pass
    return redirect(safe_next(request.form.get("next") or "/files"))


# ----------------------------------------------------------------------
# 静态 / 错误
# ----------------------------------------------------------------------
@app.route("/favicon.ico")
def favicon():
    return send_from_directory(os.path.join(BASE_DIR, "static"), "favicon.svg",
                               mimetype="image/svg+xml")


@app.errorhandler(404)
def not_found(e):
    return render_template("error.html", code=404, msg="你访问的页面不存在"), 404


@app.errorhandler(403)
def forbidden(e):
    return render_template("error.html", code=403,
                           msg="站长口令未解锁"), 403


@app.errorhandler(400)
def bad_request(e):
    desc = getattr(e, "description", None)
    if isinstance(desc, str):
        return render_template("error.html", code=400, msg=desc), 400
    return render_template("error.html", code=400, msg="请求无效"), 400


@app.errorhandler(413)
def too_large(e):
    return render_template("error.html", code=413, msg="上传内容过大"), 413


@app.errorhandler(500)
def server_error(e):
    return render_template("error.html", code=500, msg="服务器错误"), 500


# ----------------------------------------------------------------------
# 安全响应头
# ----------------------------------------------------------------------
def _csp_nonce():
    """每个请求一个 nonce，让 script-src 不必再挂 'unsafe-inline'。

    页首那段「先把主题写进 <html>、再加载 CSS」的内联脚本必须留在 HTML 里（外链会闪
    主题），所以用 nonce 单独放行它。同一个请求内 nonce 只生成一次（存在 g 上），
    after_request 写头时取到的就是模板里用的那一个。
    """
    nonce = getattr(g, "csp_nonce", None)
    if not nonce:
        nonce = secrets.token_urlsafe(16)
        g.csp_nonce = nonce
    return nonce


app.jinja_env.globals["csp_nonce"] = _csp_nonce

CSP = (
    "default-src 'self'; "
    "script-src 'self' 'nonce-{nonce}' https://cdn.jsdelivr.net; "
    "style-src 'self' 'unsafe-inline' https://cdn.jsdelivr.net; "
    "img-src 'self' data: https: http:; "   # 正文里的站外图片要能直接显示；
                                             # 评论走严格净化，站外图是点击后才加载
    "media-src 'self'; "                     # 站内不内嵌视频了，媒体只从本站出
    "frame-src 'none'; "                     # ~[]() 只给外链卡片，不再有 iframe
    "font-src 'self' data: https://cdn.jsdelivr.net; "
    "connect-src 'self'; "
    "object-src 'none'; base-uri 'none'; form-action 'self'; "
    "frame-ancestors 'none'"
)


def request_is_https():
    if request.is_secure:
        return True
    if TRUST_PROXY:
        proto = (request.headers.get("X-Forwarded-Proto") or "").split(",")[0]
        return proto.strip().lower() == "https"
    return False


@app.before_request
def _cookie_secure_policy():
    """只有真的走 HTTPS 才给会话 Cookie 打 Secure。

    否则本机 http://127.0.0.1 登录会直接失效（浏览器不会回传 Secure Cookie）。
    """
    app.config["SESSION_COOKIE_SECURE"] = request_is_https()


@app.after_request
def _security_headers(resp):
    resp.headers.setdefault("X-Content-Type-Options", "nosniff")
    resp.headers.setdefault("X-Frame-Options", "DENY")          # 防点击劫持
    resp.headers.setdefault("Referrer-Policy", "strict-origin-when-cross-origin")
    resp.headers.setdefault("Content-Security-Policy",
                           CSP.format(nonce=_csp_nonce()))
    if request_is_https():
        resp.headers.setdefault("Strict-Transport-Security", "max-age=31536000")
    return resp


# ----------------------------------------------------------------------
if __name__ == "__main__":
    init_db()
    print(f"Petal Blog: http://{HOST}:{PORT}  (debug={'on' if DEBUG else 'off'})",
          flush=True)
    with app.app_context():
        if not has_owner_pass():
            print(f"[提示] 还没设置站长口令：打开 http://127.0.0.1:{PORT}/admin 设置后即可写文章",
                  flush=True)
    app.run(host=HOST, port=PORT, debug=DEBUG, threaded=True)
