//! 与 Flask 版同名同行为的工具函数：时间、站点配置、链接归一化、图标 sprite、
//! 标签/过滤标记、IP 掩码、限流、头像。

use axum::http::HeaderMap;
use chrono::{Datelike, TimeZone};
use parking_lot::Mutex;
use regex::Regex;
use rusqlite::Connection;
use serde::Serialize;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

// ---------------------------------------------------------------- 常量
pub const MAX_TITLE: usize = 120;
pub const MAX_CONTENT: usize = 300_000;
pub const MAX_COMMENT: usize = 5000;
pub const MAX_NAME: usize = 20;
pub const MAX_BIO: usize = 2000;
pub const MAX_LINKS: usize = 20;
pub const PIN_MIN: i64 = -999;
pub const PIN_MAX: i64 = 999;
pub const COMMENT_COOLDOWN: i64 = 15;
pub const COMMENT_RATE: (usize, i64) = (20, 600);
pub const CAPTCHA_RATE: (usize, i64) = (60, 600);
pub const CHUNK_SIZE: u64 = 4 * 1024 * 1024;
pub const MAX_CHUNK: u64 = 8 * 1024 * 1024;
pub const PART_TTL: i64 = 3 * 24 * 3600;
pub const MAX_AVATAR: usize = 8 * 1024 * 1024;
pub const AVATAR_SIZE: u32 = 256;
pub const MAX_TAGS: usize = 12;
pub const MAX_TAG_LEN: usize = 20;
pub const UPLOAD_PAGE_SIZE: i64 = 60;

pub const UPLOAD_KINDS: &[(&str, &str, &str)] = &[
    // 扩展名, kind, mime
    ("png", "image", "image/png"),
    ("jpg", "image", "image/jpeg"),
    ("jpeg", "image", "image/jpeg"),
    ("gif", "image", "image/gif"),
    ("webp", "image", "image/webp"),
    ("bmp", "image", "image/bmp"),
    ("avif", "image", "image/avif"),
    ("mp4", "video", "video/mp4"),
    ("m4v", "video", "video/mp4"),
    ("mov", "video", "video/quicktime"),
    ("webm", "video", "video/webm"),
    ("ogv", "video", "video/ogg"),
    ("mp3", "audio", "audio/mpeg"),
    ("m4a", "audio", "audio/mp4"),
    ("ogg", "audio", "audio/ogg"),
    ("wav", "audio", "audio/wav"),
    ("pdf", "file", "application/pdf"),
    ("zip", "file", "application/zip"),
    ("7z", "file", "application/x-7z-compressed"),
    ("rar", "file", "application/vnd.rar"),
    ("tar", "file", "application/x-tar"),
    ("gz", "file", "application/gzip"),
    ("doc", "file", "application/msword"),
    ("docx", "file", "application/vnd.openxmlformats-officedocument.wordprocessingml.document"),
    ("xls", "file", "application/vnd.ms-excel"),
    ("xlsx", "file", "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"),
    ("ppt", "file", "application/vnd.ms-powerpoint"),
    ("pptx", "file", "application/vnd.openxmlformats-officedocument.presentationml.presentation"),
    ("txt", "file", "text/plain; charset=utf-8"),
    ("md", "file", "text/markdown; charset=utf-8"),
    ("csv", "file", "text/csv; charset=utf-8"),
    ("json", "file", "application/json; charset=utf-8"),
    ("log", "file", "text/plain; charset=utf-8"),
    ("py", "file", "text/plain; charset=utf-8"),
    ("c", "file", "text/plain; charset=utf-8"),
    ("h", "file", "text/plain; charset=utf-8"),
    ("cpp", "file", "text/plain; charset=utf-8"),
    ("hpp", "file", "text/plain; charset=utf-8"),
    ("java", "file", "text/plain; charset=utf-8"),
    ("pas", "file", "text/plain; charset=utf-8"),
    ("tex", "file", "text/plain; charset=utf-8"),
];

/// 扩展名白名单查询：小写扩展名 -> (kind, mime)
pub fn upload_kind(ext: &str) -> Option<(&'static str, &'static str)> {
    let e = ext.trim_start_matches('.').to_ascii_lowercase();
    UPLOAD_KINDS
        .iter()
        .find(|(x, _, _)| *x == e)
        .map(|(_, k, m)| (*k, *m))
}

pub const FLAGS: &[(&str, &str)] = &[
    ("unsafe", "不安全"),
    ("negative", "负能量"),
    ("nonacademic", "非学术"),
];

/// 站内 24 个水果（static/icons-local.svg 里的 symbol id，顺序决定选择器里的排列）。
pub const FRUIT_ICONS: &[&str] = &[
    "icon-caomei",
    "icon-boluo",
    "icon-huolongguo",
    "icon-chengzi",
    "icon-hamigua",
    "icon-lizhi",
    "icon-mangguo",
    "icon-liulian",
    "icon-lizi",
    "icon-lanmei",
    "icon-longyan",
    "icon-shanzhu",
    "icon-pingguo",
    "icon-mihoutao",
    "icon-niuyouguo",
    "icon-xigua",
    "icon-putao",
    "icon-xiangjiao",
    "icon-ningmeng",
    "icon-yingtao",
    "icon-taozi",
    "icon-shiliu",
    "icon-ximei",
    "icon-shizi",
];
/// 站内 27 个：24 水果 + 樱花 / 彩虹 / 四叶草。
pub const LOCAL_ICONS: &[&str] = &[
    "icon-caomei",
    "icon-boluo",
    "icon-huolongguo",
    "icon-chengzi",
    "icon-hamigua",
    "icon-lizhi",
    "icon-mangguo",
    "icon-liulian",
    "icon-lizi",
    "icon-lanmei",
    "icon-longyan",
    "icon-shanzhu",
    "icon-pingguo",
    "icon-mihoutao",
    "icon-niuyouguo",
    "icon-xigua",
    "icon-putao",
    "icon-xiangjiao",
    "icon-ningmeng",
    "icon-yingtao",
    "icon-taozi",
    "icon-shiliu",
    "icon-ximei",
    "icon-shizi",
    "icon-sakura",
    "icon-rainbow",
    "icon-clover",
];
pub const DEFAULT_ICON: &str = "icon-sakura";
pub const LOCAL_ICON_URL: &str = "/static/icons-local.svg";
pub const ICON_URL: &str = "/static/icons.svg";

// ---------------------------------------------------------------- 随机串
pub fn random_hex(n: usize) -> String {
    use rand::RngCore;
    let mut buf = vec![0u8; n];
    rand::thread_rng().fill_bytes(&mut buf);
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

// ---------------------------------------------------------------- 时间
pub fn now_str() -> String {
    chrono::Utc::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

fn bj_offset() -> chrono::FixedOffset {
    chrono::FixedOffset::east_opt(8 * 3600).unwrap()
}

/// sqlite datetime('now')（UTC）转东八区展示。
pub fn fmt_dt(utc_text: &str, with_time: bool) -> String {
    match chrono::NaiveDateTime::parse_from_str(utc_text, "%Y-%m-%d %H:%M:%S") {
        Ok(dt) => {
            let bj = dt.and_local_timezone(chrono::Utc).unwrap().with_timezone(&bj_offset());
            if with_time {
                bj.format("%Y-%m-%d %H:%M").to_string()
            } else {
                bj.format("%Y-%m-%d").to_string()
            }
        }
        Err(_) => utc_text.to_string(),
    }
}

pub enum ParsedTime {
    Empty,
    Ok(String),
    Bad,
}

/// 界面上填的「北京时间」-> 库里存的 UTC 字符串；空返回 Empty，非法返回 Bad。
pub fn parse_created(value: &str) -> ParsedTime {
    let v = value.trim().replace('T', " ");
    if v.is_empty() {
        return ParsedTime::Empty;
    }
    let v = match v.len() {
        10 => format!("{v} 00:00:00"),
        16 => format!("{v}:00"),
        _ => v,
    };
    let dt = match chrono::NaiveDateTime::parse_from_str(&v, "%Y-%m-%d %H:%M:%S") {
        Ok(d) => d,
        Err(_) => return ParsedTime::Bad,
    };
    if !(1970..=2100).contains(&dt.year()) {
        return ParsedTime::Bad;
    }
    let utc = bj_offset()
        .from_local_datetime(&dt)
        .single()
        .map(|d| d.with_timezone(&chrono::Utc))
        .unwrap_or_else(|| chrono::Utc::now());
    ParsedTime::Ok(utc.format("%Y-%m-%d %H:%M:%S").to_string())
}

/// 库里的 UTC 时间 -> <input type="datetime-local"> 需要的北京时间；空则给当前时间。
pub fn input_dt(utc_text: Option<&str>) -> String {
    let dt = utc_text
        .and_then(|t| chrono::NaiveDateTime::parse_from_str(t, "%Y-%m-%d %H:%M:%S").ok())
        .map(|d| d.and_local_timezone(chrono::Utc).unwrap())
        .unwrap_or_else(chrono::Utc::now);
    dt.with_timezone(&bj_offset()).format("%Y-%m-%dT%H:%M").to_string()
}

// ---------------------------------------------------------------- 站点配置
#[derive(Serialize, Clone)]
pub struct Link {
    pub label: String,
    pub url: String,
}

#[derive(Serialize, Clone)]
pub struct Site {
    pub site_title: String,
    pub site_subtitle: String,
    pub author_nickname: String,
    pub author_avatar: String,
    pub author_bio: String,
    pub footer_text: String,
    pub author_links: Vec<Link>,
    pub author_contacts: Vec<Link>,
}

pub fn cfg_get(conn: &Connection, key: &str, default: &str) -> String {
    conn.query_row("SELECT value FROM site_cfg WHERE key=?", [key], |r| {
        r.get::<_, String>(0)
    })
    .unwrap_or_else(|_| default.to_string())
}

pub fn cfg_set(conn: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO site_cfg(key, value) VALUES(?, ?) \
         ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        [key, value],
    )?;
    Ok(())
}

fn ensure_contacts_split(conn: &Connection) {
    if cfg_get(conn, "contacts_split", "") == "1" {
        return;
    }
    let has = conn
        .query_row("SELECT 1 FROM site_cfg WHERE key='author_contacts'", [], |_| Ok(()))
        .is_ok();
    if !has {
        let old = cfg_get(conn, "author_links", "[]");
        let _ = cfg_set(conn, "author_contacts", if old.is_empty() { "[]" } else { &old });
        let _ = cfg_set(conn, "author_links", "[]");
    }
    let _ = cfg_set(conn, "contacts_split", "1");
}

pub fn load_cfg(conn: &Connection, avatar: String) -> Site {
    ensure_contacts_split(conn);
    Site {
        site_title: cfg_get(conn, "site_title", "樱羽小筑"),
        site_subtitle: cfg_get(conn, "site_subtitle", "花见之时 · 记录代码与生活"),
        author_nickname: cfg_get(conn, "author_nickname", "博主"),
        author_avatar: avatar,
        author_bio: cfg_get(conn, "author_bio", ""),
        footer_text: cfg_get(conn, "footer_text", ""),
        author_links: parse_links(&cfg_get(conn, "author_links", "[]")),
        author_contacts: parse_links(&cfg_get(conn, "author_contacts", "[]")),
    }
}

pub fn parse_links(raw: &str) -> Vec<Link> {
    let v: serde_json::Value = serde_json::from_str(raw).unwrap_or(serde_json::Value::Null);
    clean_links(&v).0
}

/// 少了协议头也能用。
pub fn norm_url(url: &str) -> String {
    let u: String = url.trim().chars().filter(|c| !c.is_whitespace()).collect();
    if u.is_empty() {
        return String::new();
    }
    if u.starts_with("//") {
        return u;
    }
    let low = u.to_ascii_lowercase();
    if low.starts_with("http://") || low.starts_with("https://") || low.starts_with("mailto:") || low.starts_with("tel:") {
        return u;
    }
    if u.starts_with('/') || u.starts_with('#') {
        return u;
    }
    let email = Regex::new(r"^[\w.\-]+@[\w.\-]+\.[A-Za-z]{2,}$").unwrap();
    if email.is_match(&u) {
        return format!("mailto:{u}");
    }
    let domain = Regex::new(r"^[\w.\-]+\.[A-Za-z]{2,}([/?#].*)?$").unwrap();
    if domain.is_match(&u) {
        return format!("https://{u}");
    }
    String::new()
}

/// [{label,url}] -> (可用列表, 被忽略条数)
pub fn clean_links(links: &serde_json::Value) -> (Vec<Link>, usize) {
    let mut clean = Vec::new();
    let mut skipped = 0usize;
    let arr = match links.as_array() {
        Some(a) => a,
        None => return (clean, skipped),
    };
    for l in arr.iter().take(MAX_LINKS) {
        let label = l.get("label").and_then(|v| v.as_str()).unwrap_or("").trim();
        let url = l.get("url").and_then(|v| v.as_str()).unwrap_or("").trim();
        let url = norm_url(url);
        if label.is_empty() || url.is_empty() {
            skipped += 1;
            continue;
        }
        let label: String = label.chars().take(30).collect();
        clean.push(Link { label, url });
    }
    (clean, skipped)
}

// ---------------------------------------------------------------- 图标 sprite
static SYMBOL_RE: OnceLock<Regex> = OnceLock::new();

fn symbol_re() -> &'static Regex {
    SYMBOL_RE.get_or_init(|| {
        Regex::new(r#"(?s)<symbol\b[^>]*\bid="([^"]+)"[^>]*>.*?</symbol>"#).unwrap()
    })
}

/// 一个 sprite 文件里的全部 <symbol>：保持文件里的先后顺序（Python 版靠 dict 保序，
/// 图标选择器的排列就是文件顺序，排序会错位）。
#[derive(Clone, Default)]
pub struct Sprite {
    pub order: Vec<String>,
    pub map: HashMap<String, String>,
}

/// sprite 文件里全部 <symbol>（按 mtime 自动重载）。
pub struct IconCache {
    inner: Mutex<HashMap<PathBuf, (u128, Sprite)>>,
}

impl IconCache {
    pub fn new() -> Self {
        IconCache { inner: Mutex::new(HashMap::new()) }
    }

    fn read(&self, path: &Path) -> Sprite {
        let mtime = std::fs::metadata(path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        if let Some((t, m)) = self.inner.lock().get(path) {
            if *t == mtime {
                return m.clone();
            }
        }
        let text = std::fs::read_to_string(path).unwrap_or_default();
        let mut found = Sprite::default();
        for cap in symbol_re().captures_iter(&text) {
            let name = cap[1].to_string();
            if found.map.contains_key(&name) {
                continue;
            }
            found.order.push(name.clone());
            found.map.insert(name, cap[0].to_string());
        }
        self.inner
            .lock()
            .insert(path.to_path_buf(), (mtime, found.clone()));
        found
    }

    pub fn local(&self, static_dir: &Path) -> Sprite {
        self.read(&static_dir.join("icons-local.svg"))
    }

    pub fn iconfont(&self, static_dir: &Path) -> Sprite {
        self.read(&static_dir.join("icons.svg"))
    }

    /// 两套外部图标合并后的表（同名时本地那份优先，但位置沿用先出现的那次）。
    pub fn merged(&self, static_dir: &Path) -> Sprite {
        let mut m = self.iconfont(static_dir);
        let local = self.local(static_dir);
        for name in &local.order {
            let frag = match local.map.get(name) {
                Some(f) => f.clone(),
                None => continue,
            };
            if m.map.contains_key(name) {
                m.map.insert(name.clone(), frag);
            } else {
                m.order.push(name.clone());
                m.map.insert(name.clone(), frag);
            }
        }
        m
    }

    /// 图标选择器里的全部图标：站内那 27 个排前面，后面是 iconfont 那整套。
    pub fn all_names(&self, static_dir: &Path) -> Vec<String> {
        let sprite = self.merged(static_dir);
        let mut out: Vec<String> = LOCAL_ICONS.iter().map(|s| s.to_string()).collect();
        for name in sprite.order {
            if !LOCAL_ICONS.contains(&name.as_str()) {
                out.push(name);
            }
        }
        out
    }

    /// 只接受存在的图标名，其余（含空）→ 空串，表示用默认图标。
    pub fn clean(&self, static_dir: &Path, value: &str) -> String {
        let v = value.trim();
        if v.is_empty() {
            return String::new();
        }
        if LOCAL_ICONS.contains(&v) || self.merged(static_dir).map.contains_key(v) {
            v.to_string()
        } else {
            String::new()
        }
    }

    /// 文章标题前的 svg 图标：用文章自己选的；没选（或名字已失效）就用默认图标。
    pub fn post_icon(&self, static_dir: &Path, icon: &str) -> String {
        if LOCAL_ICONS.contains(&icon) || self.merged(static_dir).map.contains_key(icon) {
            icon.to_string()
        } else {
            DEFAULT_ICON.to_string()
        }
    }

    /// <use> 该指向哪里。
    pub fn post_icon_ref(&self, static_dir: &Path, name: &str) -> String {
        if self.local(static_dir).map.contains_key(name) {
            format!("{LOCAL_ICON_URL}#{name}")
        } else if self.iconfont(static_dir).map.contains_key(name) {
            format!("{ICON_URL}#{name}")
        } else {
            format!("#{name}")
        }
    }

    /// 把这一页用到的外部图标内联成 <symbol>（同名只出现一次）。
    pub fn sprites(&self, static_dir: &Path, icons: &[String]) -> String {
        let sprite = self.merged(static_dir);
        let mut need: Vec<&str> = Vec::new();
        let mut seen: Vec<String> = Vec::new();
        for icon in icons {
            let name = self.post_icon(static_dir, icon);
            if seen.contains(&name) {
                continue;
            }
            if let Some(frag) = sprite.map.get(&name) {
                seen.push(name);
                need.push(frag.as_str());
            }
        }
        if need.is_empty() {
            return String::new();
        }
        let joined: String = need.concat();
        format!(
            r#"<svg class="icon-sprite" aria-hidden="true" focusable="false" xmlns="http://www.w3.org/2000/svg">{joined}</svg>"#
        )
    }
}

// ---------------------------------------------------------------- 标签 / 过滤标记
pub fn clean_flags(value: &serde_json::Value) -> String {
    let mut got: Vec<String> = Vec::new();
    match value {
        serde_json::Value::String(s) => {
            for part in Regex::new(r"[,\s]+").unwrap().split(s) {
                got.push(part.trim().to_ascii_lowercase());
            }
        }
        serde_json::Value::Array(a) => {
            for v in a {
                got.push(v.as_str().unwrap_or("").trim().to_ascii_lowercase());
            }
        }
        _ => {}
    }
    FLAGS
        .iter()
        .map(|(k, _)| *k)
        .filter(|k| got.iter().any(|g| g == k))
        .collect::<Vec<_>>()
        .join(",")
}

#[derive(Serialize, Clone)]
pub struct Flag {
    pub key: String,
    pub label: String,
}

pub fn flag_list(csv_text: &str) -> Vec<Flag> {
    let got: Vec<&str> = csv_text.split(',').filter(|s| !s.is_empty()).collect();
    FLAGS
        .iter()
        .filter(|(k, _)| got.contains(k))
        .map(|(k, l)| Flag { key: (*k).into(), label: (*l).into() })
        .collect()
}

pub fn clean_tags(value: &serde_json::Value) -> String {
    let raw: Vec<String> = match value {
        serde_json::Value::String(s) => Regex::new(r"[,，\n]+").unwrap().split(s).map(|x| x.to_string()).collect(),
        serde_json::Value::Array(a) => a
            .iter()
            .map(|v| v.as_str().unwrap_or("").to_string())
            .collect(),
        _ => vec![],
    };
    let mut out: Vec<String> = Vec::new();
    for t in raw {
        let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
        let t: String = t.chars().take(MAX_TAG_LEN).collect();
        let t = t.trim().to_string();
        if t.is_empty() || out.contains(&t) {
            continue;
        }
        out.push(t);
        if out.len() >= MAX_TAGS {
            break;
        }
    }
    out.join(",")
}

#[derive(Serialize)]
pub struct TagCount {
    pub name: String,
    pub n: i64,
}

pub fn all_tags(conn: &Connection) -> Vec<TagCount> {
    let mut stmt = conn
        .prepare("SELECT tags FROM articles WHERE status='published'")
        .expect("prepare tags");
    let rows: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(0))
        .map(|it| it.filter_map(|r| r.ok()).collect())
        .unwrap_or_default();
    let mut counts: HashMap<String, i64> = HashMap::new();
    for csv in rows {
        for t in csv.split(',') {
            let t = t.trim();
            if !t.is_empty() {
                *counts.entry(t.to_string()).or_insert(0) += 1;
            }
        }
    }
    let mut list: Vec<TagCount> = counts
        .into_iter()
        .map(|(name, n)| TagCount { name, n })
        .collect();
    list.sort_by(|a, b| b.n.cmp(&a.n).then_with(|| a.name.cmp(&b.name)));
    list.truncate(50);
    list
}

// ---------------------------------------------------------------- 杂项
pub fn fmt_size(size: i64) -> String {
    let s = size.max(0) as f64;
    if size < 1024 {
        return format!("{} B", size.max(0));
    }
    for (unit, div) in [("GB", 1024.0 * 1024.0 * 1024.0), ("MB", 1024.0 * 1024.0), ("KB", 1024.0)] {
        if s >= div {
            return format!("{:.1} {}", s / div, unit);
        }
    }
    format!("{size} B")
}

pub fn is_draft(status: &str) -> bool {
    status == "draft"
}

pub fn mask_ip(ip: &str) -> String {
    let ip = ip.trim();
    if ip.is_empty() {
        return String::new();
    }
    if ip.contains(':') {
        let parts: Vec<&str> = ip.split(':').filter(|p| !p.is_empty()).collect();
        if parts.len() < 2 {
            return "***".into();
        }
        return format!("{}:**:**:**:**:**:**:{}", parts[0], parts[parts.len() - 1]);
    }
    let parts: Vec<&str> = ip.split('.').collect();
    if parts.len() != 4 {
        return "***".into();
    }
    format!("{}.**.**.{}", parts[0], parts[3])
}

/// 真实客户端 IP。默认不信任 X-Forwarded-For（任何人都能伪造）。
pub fn ip_of(headers: &HeaderMap, peer: Option<SocketAddr>, trust_proxy: bool, hops: usize) -> String {
    if trust_proxy {
        if let Some(xff) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
            let list: Vec<&str> = xff.split(',').map(|p| p.trim()).filter(|p| !p.is_empty()).collect();
            if list.len() >= hops {
                return list[list.len() - hops].to_string();
            }
        }
    }
    peer.map(|p| p.ip().to_string()).unwrap_or_default()
}

/// 校验跳转目标，阻断开放重定向。
pub fn safe_next(value: &str) -> String {
    let v = value.trim();
    if !v.starts_with('/') || v.starts_with("//") {
        return "/".into();
    }
    if v.contains('\\') || v.contains('\r') || v.contains('\n') || v.contains('\t') {
        return "/".into();
    }
    v.to_string()
}

#[derive(Serialize)]
pub struct Stats {
    pub articles: i64,
    pub comments: i64,
    pub views: i64,
}

// ---------------------------------------------------------------- 限流
/// 进程内滑动窗口：key -> 最近的请求时间戳。
pub struct RateLimiter {
    inner: Mutex<HashMap<String, Vec<i64>>>,
}

impl RateLimiter {
    pub fn new() -> Self {
        RateLimiter { inner: Mutex::new(HashMap::new()) }
    }

    pub fn ok(&self, key: &str, limit: usize, window: i64) -> bool {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let mut map = self.inner.lock();
        if map.len() > 20_000 {
            map.clear();
        }
        let hits = map.entry(key.to_string()).or_default();
        hits.retain(|t| now - *t < window);
        if hits.len() >= limit {
            return false;
        }
        hits.push(now);
        true
    }
}

// ---------------------------------------------------------------- 头像
pub fn avatar_url(avatar_path: &Path) -> String {
    match std::fs::metadata(avatar_path).and_then(|m| m.modified()) {
        Ok(t) => {
            let secs = t.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            format!("/static/avatar.png?v={secs}")
        }
        Err(_) => String::new(),
    }
}

/// 校验并写入头像：方形居中裁剪 + 256px 存 PNG。返回错误文案（成功为空）。
pub fn save_avatar(bytes: &[u8], dest: &Path) -> Result<(), String> {
    if bytes.is_empty() {
        return Err("未选择文件".into());
    }
    if bytes.len() > MAX_AVATAR {
        return Err("头像太大了（最多 8MB）".into());
    }
    let magic_ok = bytes.starts_with(&[0xFF, 0xD8, 0xFF])
        || bytes.starts_with(&[0x89, b'P', b'N', b'G'])
        || bytes.starts_with(b"GIF8")
        || (bytes.len() > 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP");
    if !magic_ok {
        return Err("只支持 JPG / PNG / GIF / WebP 图片".into());
    }
    let img = image::load_from_memory(bytes).map_err(|_| "图片解析失败".to_string())?;
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 {
        return Err("图片解析失败".into());
    }
    let side = w.min(h);
    let x = (w - side) / 2;
    let y = (h - side) / 2;
    let square = img.crop_imm(x, y, side, side);
    let small = square.resize(AVATAR_SIZE, AVATAR_SIZE, image::imageops::FilterType::Lanczos3);
    let mut out = Vec::new();
    small
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .map_err(|_| "图片解析失败".to_string())?;
    if let Some(parent) = dest.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::write(dest, out).map_err(|e| format!("保存失败：{e}"))?;
    Ok(())
}

/// static/css 与 static/js 的最新 mtime，用于 ?v= 破缓存。
pub fn asset_v(static_dir: &Path) -> String {
    fn newest(dir: &Path, cur: &mut u64) {
        if let Ok(rd) = std::fs::read_dir(dir) {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    newest(&p, cur);
                } else if let Ok(t) = e.metadata().and_then(|m| m.modified()) {
                    let secs = t.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                    *cur = (*cur).max(secs);
                }
            }
        }
    }
    let mut v = 0u64;
    newest(&static_dir.join("css"), &mut v);
    newest(&static_dir.join("js"), &mut v);
    v.to_string()
}
