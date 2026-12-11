//! 分片上传、附件出口 /u、上传记录同步与 /files 页面。

use crate::config::Config;
use crate::db::Db;
use crate::state::{self, AppError, AppState};
use crate::util;
use crate::web::SessionCell;
use axum::body::{Body, Bytes};
use axum::extract::{Extension, Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use regex::Regex;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path as FsPath, PathBuf};
use std::sync::OnceLock;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

/// 上传页的类型标签（顺序即页面上的顺序）。
pub const KIND_LABELS: &[(&str, &str)] = &[
    ("image", "图片"),
    ("video", "视频"),
    ("audio", "音频"),
    ("file", "文件"),
];

fn rel_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\d{4}/\d{2}/[^/\\\x00-\x1f\x7f]{1,180}$").unwrap())
}

fn uid_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[0-9a-f]{24}$").unwrap())
}

/// 取一个合法的小写扩展名；没有 / 不合法返回空串。
fn upload_ext(filename: &str) -> String {
    let name = filename.replace('\\', "/");
    let name = name.rsplit('/').next().unwrap_or("");
    let ext = match name.rsplit_once('.') {
        Some((_, e)) => e.trim().to_ascii_lowercase(),
        None => return String::new(),
    };
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"^[a-z0-9]{1,5}$").unwrap());
    if re.is_match(&ext) {
        ext
    } else {
        String::new()
    }
}

/// 展示名：去掉路径分隔符与控制字符，限量 120 字。
fn upload_basename(filename: &str, keep_ext: bool) -> String {
    let name = filename.replace('\\', "/");
    let name = name.rsplit('/').next().unwrap_or("");
    static CTRL: OnceLock<Regex> = OnceLock::new();
    let ctrl = CTRL.get_or_init(|| Regex::new(r"[\r\n\t]+").unwrap());
    let mut name = ctrl.replace_all(name, " ").trim().to_string();
    name = name.chars().take(120).collect();
    if !keep_ext {
        if let Some((head, _)) = name.rsplit_once('.') {
            name = head.to_string();
        }
    }
    if name.is_empty() {
        "文件".to_string()
    } else {
        name
    }
}

fn name_bad_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"[\x00-\x1f\x7f<>:"/\\|?*]+"#).unwrap())
}

fn ws_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\s+").unwrap())
}

/// 原始文件名 -> 能落盘的 stem（不含扩展名）。
fn safe_stem(name: &str) -> String {
    let base = name.replace('\\', "/");
    let base = base.rsplit('/').next().unwrap_or("");
    let mut base = match base.rsplit_once('.') {
        Some((h, _)) => h.to_string(),
        None => base.to_string(),
    };
    base = name_bad_re().replace_all(&base, "").to_string();
    base = ws_re().replace_all(&base, " ").to_string();
    base = base.trim_matches(|c| c == ' ' || c == '.').to_string();
    base = base.chars().take(120).collect::<String>();
    base = base.trim_matches(|c| c == ' ' || c == '.').to_string();
    if base.is_empty() {
        base = "文件".to_string();
    }
    let head = base.split('.').next().unwrap_or("").trim().to_ascii_lowercase();
    let digit = head.as_bytes().get(3).copied().unwrap_or(0);
    let reserved = head == "con"
        || head == "prn"
        || head == "aux"
        || head == "nul"
        || ((head.starts_with("com") || head.starts_with("lpt"))
            && head.len() == 4
            && digit.is_ascii_digit()
            && digit != b'0');
    if reserved {
        base = format!("_{base}");
    }
    base
}

/// 同名不覆盖：abc.png / abc (2).png / abc (3).png …
fn unique_name(dir: &FsPath, stem: &str, ext: &str) -> String {
    let tail = if ext.is_empty() {
        String::new()
    } else {
        format!(".{ext}")
    };
    for i in 1..1000 {
        let fname = if i == 1 {
            format!("{stem}{tail}")
        } else {
            format!("{stem} ({i}){tail}")
        };
        if !dir.join(&fname).exists() {
            return fname;
        }
    }
    format!("{stem}-{}{tail}", util::random_hex(4))
}

/// 按文件头认出真实类型；认不出来返回空串。
fn magic_type(head: &[u8]) -> &'static str {
    let h = |a: usize, b: usize| -> &[u8] {
        if head.len() >= b {
            &head[a..b]
        } else {
            &[]
        }
    };
    if h(0, 8) == b"\x89PNG\r\n\x1a\n" {
        return "png";
    }
    if h(0, 3) == b"\xff\xd8\xff" {
        return "jpg";
    }
    if h(0, 6) == b"GIF87a" || h(0, 6) == b"GIF89a" {
        return "gif";
    }
    if h(0, 2) == b"BM" {
        return "bmp";
    }
    if h(0, 4) == b"RIFF" && h(8, 12) == b"WEBP" {
        return "webp";
    }
    if h(0, 4) == b"RIFF" && h(8, 12) == b"WAVE" {
        return "wav";
    }
    if h(4, 8) == b"ftyp" {
        return if h(8, 12) == b"avif" || h(8, 12) == b"avis" {
            "avif"
        } else {
            "mp4"
        };
    }
    if h(0, 4) == b"\x1aE\xdf\xa3" {
        return "webm";
    }
    if h(0, 4) == b"OggS" {
        return "ogg";
    }
    if h(0, 3) == b"ID3" || h(0, 2) == b"\xff\xfb" || h(0, 2) == b"\xff\xf3" || h(0, 2) == b"\xff\xf2"
    {
        return "mp3";
    }
    if h(0, 4) == b"%PDF" {
        return "pdf";
    }
    if h(0, 4) == b"PK\x03\x04" {
        return "zip";
    }
    if h(0, 6) == b"7z\xbc\xaf\x27\x1c" {
        return "7z";
    }
    if h(0, 4) == b"Rar!" {
        return "rar";
    }
    if h(0, 2) == b"\x1f\x8b" {
        return "gz";
    }
    ""
}

fn magic_alias(ext: &str) -> &str {
    match ext {
        "jpeg" => "jpg",
        "m4v" | "mov" | "m4a" => "mp4",
        "ogv" => "ogg",
        "docx" | "xlsx" | "pptx" => "zip",
        other => other,
    }
}

fn part_dir(cfg: &Config, uid: &str) -> PathBuf {
    cfg.upload_parts().join(uid)
}

/// 已经收到的分片下标（升序）——以磁盘为准，断点续传才靠得住。
fn part_files(cfg: &Config, uid: &str) -> Vec<i64> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(part_dir(cfg, uid)) {
        for ent in rd.flatten() {
            let name = ent.file_name().to_string_lossy().to_string();
            if let Some(stem) = name.strip_suffix(".part") {
                if let Ok(n) = stem.parse::<i64>() {
                    out.push(n);
                }
            }
        }
    }
    out.sort();
    out
}

fn drop_session(cfg: &Config, db: &Db, uid: &str) {
    let _ = std::fs::remove_dir_all(part_dir(cfg, uid));
    let conn = db.lock();
    let _ = conn.execute("DELETE FROM upload_parts WHERE id=?", [uid]);
}

/// 清掉几天前没拼完的残片（启动时跑一次，不占着磁盘不放）。
pub fn gc_parts(cfg: &Config, db: &Db) {
    let cutoff = std::time::SystemTime::now() - std::time::Duration::from_secs(util::PART_TTL as u64);
    if let Ok(rd) = std::fs::read_dir(cfg.upload_parts()) {
        for ent in rd.flatten() {
            let path = ent.path();
            if !path.is_dir() {
                continue;
            }
            if let Ok(meta) = ent.metadata() {
                if let Ok(mtime) = meta.modified() {
                    if mtime < cutoff {
                        let _ = std::fs::remove_dir_all(&path);
                    }
                }
            }
        }
    }
    let old = chrono::Utc::now() - chrono::Duration::seconds(util::PART_TTL);
    let old = old.format("%Y-%m-%d %H:%M:%S").to_string();
    let conn = db.lock();
    let _ = conn.execute("DELETE FROM upload_parts WHERE updated_at < ?", [old]);
}

fn markdown_for(kind: &str, label: &str, url: &str) -> String {
    if kind == "image" {
        format!("![{label}]({url})")
    } else {
        format!("*[{label}]({url})")
    }
}

fn pct_encode_path(rel: &str) -> String {
    use percent_encoding::{utf8_percent_encode, AsciiSet, CONTROLS};
    const SET: &AsciiSet = &CONTROLS
        .add(b' ')
        .add(b'"')
        .add(b'#')
        .add(b'<')
        .add(b'>')
        .add(b'?')
        .add(b'%');
    utf8_percent_encode(rel, SET).to_string()
}

fn pct_encode_component(s: &str) -> String {
    use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
    utf8_percent_encode(s, NON_ALPHANUMERIC).to_string()
}

fn kind_mime(ext: &str) -> (&'static str, &'static str) {
    match util::upload_kind(ext) {
        Some(v) => v,
        None => ("file", "application/octet-stream"),
    }
}

/// 一条上传记录（前端 / 模板共用）。
fn upload_entry(
    base: &str,
    rel: &str,
    name: &str,
    ext: &str,
    kind: &str,
    size: i64,
    id: i64,
    created: &str,
) -> Value {
    let url = format!("/u/{}", pct_encode_path(rel));
    let label = if kind != "file" && name.contains('.') {
        name.rsplit_once('.')
            .map(|(h, _)| h.to_string())
            .unwrap_or_else(|| name.to_string())
    } else {
        name.to_string()
    };
    let created_text = if created.is_empty() {
        String::new()
    } else {
        util::fmt_dt(created, true)
    };
    json!({
        "id": id,
        "rel": rel,
        "url": url,
        "abs_url": format!("{base}{url}"),
        "name": name,
        "label": label,
        "ext": ext,
        "kind": kind,
        "size": size,
        "markdown": markdown_for(kind, &label, &url),
        "created": created_text,
        "is_image": kind == "image",
    })
}

fn base_url(headers: &HeaderMap, trust_proxy: bool) -> String {
    let scheme = if state::is_https(headers, trust_proxy) {
        "https"
    } else {
        "http"
    };
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("localhost");
    format!("{scheme}://{host}")
}

fn csrf_ok(headers: &HeaderMap, payload: Option<&Value>, sess: &SessionCell) -> bool {
    let token = headers
        .get("x-csrf-token")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string())
        .or_else(|| {
            payload
                .and_then(|p| p.get("_csrf"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
        });
    match token {
        Some(t) => t == sess.lock().data.csrf,
        None => false,
    }
}

fn csrf_fail() -> AppError {
    AppError::json(400, json!({"error": "安全校验失败，请刷新页面"}))
}

// ---------------------------------------------------------------- init
pub async fn init(
    State(st): State<AppState>,
    Extension(sess): Extension<SessionCell>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, AppError> {
    if !st.admin {
        return Err(st.err(404, "你访问的页面不存在"));
    }
    let (data, _) = crate::actions::read_payload(&headers, &body);
    if !csrf_ok(&headers, Some(&data), &sess) {
        return Err(csrf_fail());
    }
    let raw_name = data
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let name = upload_basename(&raw_name, true);
    let ext = upload_ext(&raw_name);
    if util::upload_kind(&ext).is_none() {
        return Err(AppError::json(
            400,
            json!({"error": format!("「{name}」的类型不支持上传")}),
        ));
    }
    let (kind, _mime) = kind_mime(&ext);
    let size_text = data
        .get("size")
        .map(|v| match v {
            Value::Number(n) => n.to_string(),
            Value::String(s) => s.trim().to_string(),
            _ => String::new(),
        })
        .unwrap_or_default();
    let size: i64 = match size_text.parse() {
        Ok(n) => n,
        Err(_) => return Err(AppError::json(400, json!({"error": "文件大小不对"}))),
    };
    if size <= 0 {
        return Err(AppError::json(
            400,
            json!({"error": format!("「{name}」是空文件")}),
        ));
    }
    let total = std::cmp::max(
        1,
        (size + util::CHUNK_SIZE as i64 - 1) / util::CHUNK_SIZE as i64,
    );
    let raw_uid = data
        .get("uid")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let mut keep = uid_re().is_match(&raw_uid);
    if keep {
        let conn = st.db.lock();
        let same = conn
            .query_row(
                "SELECT size, name, total FROM upload_parts WHERE id=?",
                [&raw_uid],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                },
            )
            .ok();
        keep = match same {
            Some((s, n, t)) => s == size && n == name && t == total,
            None => false,
        };
    }
    let uid = if keep && !raw_uid.is_empty() {
        raw_uid
    } else {
        util::random_hex(12)
    };
    if std::fs::create_dir_all(part_dir(&st.cfg, &uid)).is_err() {
        return Err(AppError::json(
            500,
            json!({"error": "服务器无法创建上传目录"}),
        ));
    }
    let got = part_files(&st.cfg, &uid);
    let stamp = util::now_str();
    {
        let conn = st.db.lock();
        let _ = conn.execute(
            "INSERT INTO upload_parts(id, name, ext, kind, size, total, received, created_at, updated_at) \
             VALUES(?,?,?,?,?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET \
             kind=excluded.kind, received=excluded.received, updated_at=excluded.updated_at",
            rusqlite::params![uid, name, ext, kind, size, total, got.len() as i64, stamp, stamp],
        );
    }
    Ok(Json(json!({
        "ok": true,
        "uid": uid,
        "chunk_size": util::CHUNK_SIZE,
        "total": total,
        "size": size,
        "received": got,
        "name": name,
        "kind": kind,
    }))
    .into_response())
}

// ---------------------------------------------------------------- chunk
pub async fn chunk(
    State(st): State<AppState>,
    Extension(sess): Extension<SessionCell>,
    Query(q): Query<HashMap<String, String>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, AppError> {
    if !st.admin {
        return Err(st.err(404, "你访问的页面不存在"));
    }
    // 分片是原始字节流，CSRF 只能走头
    if !csrf_ok(&headers, None, &sess) {
        return Err(csrf_fail());
    }
    let uid = q
        .get("uid")
        .map(|s| s.as_str())
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let row = if uid_re().is_match(&uid) {
        let conn = st.db.lock();
        conn.query_row(
            "SELECT total, size FROM upload_parts WHERE id=?",
            [&uid],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
        )
        .ok()
    } else {
        None
    };
    let (total, size) = match row {
        Some(v) => v,
        None => {
            return Err(AppError::json(
                400,
                json!({"error": "上传会话不存在或已过期"}),
            ))
        }
    };
    let index: i64 = match q.get("index").map(|v| v.trim().parse::<i64>()) {
        Some(Ok(n)) => n,
        _ => return Err(AppError::json(400, json!({"error": "分片序号不对"}))),
    };
    if index < 0 || index >= total {
        return Err(AppError::json(400, json!({"error": "分片序号越界"})));
    }
    if body.len() as u64 > util::MAX_CHUNK {
        return Err(AppError::json(400, json!({"error": "分片过大"})));
    }
    let want = if index == total - 1 {
        size - util::CHUNK_SIZE as i64 * (total - 1)
    } else {
        util::CHUNK_SIZE as i64
    };
    if body.len() as i64 != want {
        return Err(AppError::json(
            400,
            json!({"error": format!("分片 {} 应为 {} 字节，实际 {}", index + 1, want, body.len())}),
        ));
    }
    let dir = part_dir(&st.cfg, &uid);
    if std::fs::create_dir_all(&dir).is_err() {
        return Err(AppError::json(500, json!({"error": "服务器写入失败"})));
    }
    let path = dir.join(format!("{index}.part"));
    let tmp = dir.join(format!("{index}.part.tmp"));
    if tokio::fs::write(&tmp, &body).await.is_err() || tokio::fs::rename(&tmp, &path).await.is_err() {
        return Err(AppError::json(500, json!({"error": "服务器写入失败"})));
    }
    let got = part_files(&st.cfg, &uid);
    {
        let conn = st.db.lock();
        let _ = conn.execute(
            "UPDATE upload_parts SET received=?, updated_at=? WHERE id=?",
            rusqlite::params![got.len() as i64, util::now_str(), uid],
        );
    }
    Ok(Json(json!({"ok": true, "index": index, "received": got, "total": total})).into_response())
}

// ---------------------------------------------------------------- complete
pub async fn complete(
    State(st): State<AppState>,
    Extension(sess): Extension<SessionCell>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, AppError> {
    if !st.admin {
        return Err(st.err(404, "你访问的页面不存在"));
    }
    let (data, _) = crate::actions::read_payload(&headers, &body);
    if !csrf_ok(&headers, Some(&data), &sess) {
        return Err(csrf_fail());
    }
    let uid = data
        .get("uid")
        .map(|v| v.as_str().unwrap_or("").trim().to_ascii_lowercase())
        .unwrap_or_default();
    let row = if uid_re().is_match(&uid) {
        let conn = st.db.lock();
        conn.query_row(
            "SELECT total, size, ext, kind, name FROM upload_parts WHERE id=?",
            [&uid],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            },
        )
        .ok()
    } else {
        None
    };
    let (total, size, ext, kind, name) = match row {
        Some(v) => v,
        None => {
            return Err(AppError::json(
                400,
                json!({"error": "上传会话不存在或已过期"}),
            ))
        }
    };
    let got: HashSet<i64> = part_files(&st.cfg, &uid).into_iter().collect();
    let missing: Vec<i64> = (0..total).filter(|i| !got.contains(i)).collect();
    if !missing.is_empty() {
        return Err(AppError::json(
            400,
            json!({
                "error": format!("还有 {} 片没传完", missing.len()),
                "missing": missing.iter().take(200).collect::<Vec<_>>(),
                "total": total,
            }),
        ));
    }
    // 目录按北京时间分年月
    let now_bj = chrono::Utc::now() + chrono::Duration::hours(8);
    let rel_dir = now_bj.format("%Y/%m").to_string();
    let target_dir = st
        .cfg
        .upload_root()
        .join(rel_dir.replace('/', std::path::MAIN_SEPARATOR_STR));
    if std::fs::create_dir_all(&target_dir).is_err() {
        return Err(AppError::json(
            500,
            json!({"error": "服务器无法创建上传目录"}),
        ));
    }
    let fname = unique_name(&target_dir, &safe_stem(&name), &ext);
    let full = target_dir.join(&fname);
    let tmp = target_dir.join(format!("{fname}.part"));
    let dir = part_dir(&st.cfg, &uid);
    let mut head = vec![0u8; 64];
    let mut head_len = 0usize;
    let write = async {
        let mut out = tokio::fs::File::create(&tmp).await?;
        for i in 0..total {
            let mut f = tokio::fs::File::open(dir.join(format!("{i}.part"))).await?;
            if i == 0 {
                head_len = f.read(&mut head).await?;
                f.seek(std::io::SeekFrom::Start(0)).await?;
            }
            tokio::io::copy(&mut f, &mut out).await?;
        }
        out.sync_all().await?;
        Ok::<(), std::io::Error>(())
    }
    .await;
    if write.is_err() {
        let _ = std::fs::remove_file(&tmp);
        return Err(AppError::json(500, json!({"error": "服务器写入失败"})));
    }
    let written = match std::fs::metadata(&tmp) {
        Ok(m) => m.len() as i64,
        Err(_) => 0,
    };
    if written != size {
        let _ = std::fs::remove_file(&tmp);
        return Err(AppError::json(
            400,
            json!({"error": format!("拼接后大小不符（{} ≠ {}），请重新上传", written, size)}),
        ));
    }
    if kind != "file" {
        // 会内联回浏览器的几类：内容必须和扩展名对得上
        let real = magic_type(&head[..head_len]);
        if real.is_empty() || magic_alias(&ext) != real {
            let _ = std::fs::remove_file(&tmp);
            return Err(AppError::json(
                400,
                json!({"error": format!("「{}」的内容与扩展名不符", name)}),
            ));
        }
    }
    // 原子改名：断电也不会留下半个正式文件
    if std::fs::rename(&tmp, &full).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return Err(AppError::json(500, json!({"error": "服务器写入失败"})));
    }
    let rel = format!("{rel_dir}/{fname}");
    let stamp = util::now_str();
    // 落盘成功即可用；入库失败不该让整次上传失败
    let rowid: i64 = {
        let conn = st.db.lock();
        conn.execute(
            "INSERT INTO uploads(rel, name, ext, kind, size, created_at) VALUES(?,?,?,?,?,?)",
            rusqlite::params![rel, name, ext, kind, size, stamp],
        )
        .map(|_| conn.last_insert_rowid())
        .unwrap_or(0)
    };
    drop_session(&st.cfg, &st.db, &uid);
    let base = base_url(&headers, st.cfg.trust_proxy);
    Ok(Json(json!({
        "ok": true,
        "file": upload_entry(&base, &rel, &name, &ext, &kind, size, rowid, &stamp),
    }))
    .into_response())
}

pub async fn abort(
    State(st): State<AppState>,
    Extension(sess): Extension<SessionCell>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, AppError> {
    if !st.admin {
        return Err(st.err(404, "你访问的页面不存在"));
    }
    let (data, _) = crate::actions::read_payload(&headers, &body);
    if !csrf_ok(&headers, Some(&data), &sess) {
        return Err(csrf_fail());
    }
    let uid = data
        .get("uid")
        .map(|v| v.as_str().unwrap_or("").trim().to_ascii_lowercase())
        .unwrap_or_default();
    if uid_re().is_match(&uid) {
        drop_session(&st.cfg, &st.db, &uid);
    }
    Ok(Json(json!({"ok": true})).into_response())
}

// ---------------------------------------------------------------- /u/<path>
pub async fn serve(
    State(st): State<AppState>,
    Path(rel): Path<String>,
    req: axum::extract::Request,
) -> Response {
    if !rel_re().is_match(&rel) {
        return st.err(404, "你访问的页面不存在").into_response();
    }
    let path = st
        .cfg
        .upload_root()
        .join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
    let meta = match tokio::fs::metadata(&path).await {
        Ok(m) if m.is_file() => m,
        _ => return st.err(404, "你访问的页面不存在").into_response(),
    };
    let ext = rel.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    let (kind, mime) = kind_mime(&ext);
    let len = meta.len();
    let range = req
        .headers()
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    let mut status = StatusCode::OK;
    let mut start = 0u64;
    let mut end = len.saturating_sub(1);
    let mut content_range: Option<String> = None;
    if let Some(r) = range {
        match parse_range(&r, len) {
            Some((s, e)) => {
                status = StatusCode::PARTIAL_CONTENT;
                start = s;
                end = e;
                content_range = Some(format!("bytes {s}-{e}/{len}"));
            }
            None => {
                let mut resp = Response::new(Body::empty());
                *resp.status_mut() = StatusCode::RANGE_NOT_SATISFIABLE;
                let _ = resp.headers_mut().insert(
                    header::CONTENT_RANGE,
                    header::HeaderValue::from_str(&format!("bytes */{len}")).unwrap(),
                );
                return resp;
            }
        }
    }
    let body = if len == 0 {
        Body::empty()
    } else {
        match tokio::fs::File::open(&path).await {
            Ok(mut f) => {
                let want = end - start + 1;
                if f.seek(std::io::SeekFrom::Start(start)).await.is_err() {
                    return st.err(500, "服务器错误").into_response();
                }
                Body::from_stream(ReaderStream::new(f.take(want)))
            }
            Err(_) => return st.err(404, "你访问的页面不存在").into_response(),
        }
    };
    let mut resp = Response::new(body);
    *resp.status_mut() = status;
    let h = resp.headers_mut();
    if let Ok(v) = header::HeaderValue::from_str(mime) {
        h.insert(header::CONTENT_TYPE, v);
    }
    let clen = if status == StatusCode::PARTIAL_CONTENT {
        end - start + 1
    } else {
        len
    };
    h.insert(header::CONTENT_LENGTH, header::HeaderValue::from(clen));
    if let Some(cr) = content_range {
        if let Ok(v) = header::HeaderValue::from_str(&cr) {
            h.insert(header::CONTENT_RANGE, v);
        }
    }
    h.insert(
        header::ACCEPT_RANGES,
        header::HeaderValue::from_static("bytes"),
    );
    h.insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("public, max-age=31536000, immutable"),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        header::HeaderValue::from_static("nosniff"),
    );
    let fname = rel.rsplit('/').next().unwrap_or("");
    let disp = if kind != "file" {
        "inline".to_string()
    } else {
        format!("attachment; filename*=UTF-8''{}", pct_encode_component(fname))
    };
    if let Ok(v) = header::HeaderValue::from_str(&disp) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    resp
}

fn parse_range(value: &str, len: u64) -> Option<(u64, u64)> {
    let rest = value.trim().strip_prefix("bytes=")?;
    let part = rest.split(',').next()?.trim();
    let (a, b) = part.split_once('-')?;
    if a.is_empty() {
        let suffix: u64 = b.trim().parse().ok()?;
        if suffix == 0 || len == 0 {
            return None;
        }
        let start = len.saturating_sub(suffix);
        return Some((start, len - 1));
    }
    let start: u64 = a.trim().parse().ok()?;
    if start >= len {
        return None;
    }
    let end: u64 = if b.trim().is_empty() {
        len - 1
    } else {
        b.trim().parse().ok()?
    };
    if start > end {
        return None;
    }
    Some((start, end.min(len - 1)))
}

// ---------------------------------------------------------------- 目录 <-> 表
/// 让 uploads/ 目录与 uploads 表对上：补录老文件，删掉幽灵条目。
pub fn sync_uploads(cfg: &Config, db: &Db) {
    let mut known: HashSet<String> = HashSet::new();
    {
        let conn = db.lock();
        let mut got: Vec<String> = Vec::new();
        if let Ok(mut stmt) = conn.prepare("SELECT rel FROM uploads") {
            if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) {
                got = rows.flatten().collect();
            }
        }
        known.extend(got);
    }
    let root = cfg.upload_root();
    let mut stack = vec![root.clone()];
    while let Some(dir) = stack.pop() {
        let rd = match std::fs::read_dir(&dir) {
            Ok(r) => r,
            Err(_) => continue,
        };
        for ent in rd.flatten() {
            let path = ent.path();
            let fname = ent.file_name().to_string_lossy().to_string();
            let ft = match ent.file_type() {
                Ok(t) => t,
                Err(_) => continue,
            };
            if ft.is_dir() {
                if !fname.starts_with('.') {
                    stack.push(path);
                }
                continue;
            }
            if !ft.is_file() {
                continue;
            }
            let rel = match path.strip_prefix(&root) {
                Ok(p) => p.to_string_lossy().replace('\\', "/"),
                Err(_) => continue,
            };
            if known.contains(&rel) || !rel_re().is_match(&rel) {
                continue;
            }
            let ext = rel.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
            let (kind, _) = kind_mime(&ext);
            let meta = match ent.metadata() {
                Ok(m) => m,
                Err(_) => continue,
            };
            let created = meta
                .modified()
                .ok()
                .map(|t| {
                    let dt: chrono::DateTime<chrono::Utc> = t.into();
                    dt.format("%Y-%m-%d %H:%M:%S").to_string()
                })
                .unwrap_or_else(util::now_str);
            let conn = db.lock();
            let _ = conn.execute(
                "INSERT OR IGNORE INTO uploads(rel, name, ext, kind, size, created_at) \
                 VALUES(?,?,?,?,?,?)",
                rusqlite::params![rel, fname, ext, kind, meta.len() as i64, created],
            );
        }
    }
    let rows: Vec<(i64, String)> = {
        let conn = db.lock();
        let mut got: Vec<(i64, String)> = Vec::new();
        if let Ok(mut stmt) = conn.prepare("SELECT id, rel FROM uploads") {
            if let Ok(it) = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))) {
                got = it.flatten().collect();
            }
        }
        got
    };
    for (id, rel) in rows {
        let p = root.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
        if !p.is_file() {
            let conn = db.lock();
            let _ = conn.execute("DELETE FROM uploads WHERE id=?", [id]);
        }
    }
}

// ---------------------------------------------------------------- /files
pub async fn files_page(
    State(st): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
    headers: HeaderMap,
    uri: axum::http::Uri,
) -> Result<Response, AppError> {
    if !st.admin {
        return Ok(state::redirect("/admin"));
    }
    // Flask 的 request.full_path 是「路径 + '?' + 原始查询串」，没有查询串时也带那个问号
    // （"/files" → "/files?"）。删除表单的 next 字段就用它，这里照抄，别自己拼 page/kind。
    let req_full_path = match uri.query() {
        Some(qs) => format!("{}?{}", uri.path(), qs),
        None => format!("{}?", uri.path()),
    };
    sync_uploads(&st.cfg, &st.db);
    let mut kind = q.get("kind").cloned().unwrap_or_default().trim().to_string();
    if !KIND_LABELS.iter().any(|(k, _)| *k == kind) {
        kind = String::new();
    }
    let page_raw: i64 = q
        .get("page")
        .and_then(|v| v.trim().parse::<i64>().ok())
        .unwrap_or(1);
    let base = base_url(&headers, st.cfg.trust_proxy);
    let (items, total, total_all, used, counts, pages, page) = {
        let conn = st.db.lock();
        let total: i64 = if kind.is_empty() {
            conn.query_row("SELECT COUNT(*) FROM uploads", [], |r| r.get(0))
        } else {
            conn.query_row("SELECT COUNT(*) FROM uploads WHERE kind=?", [&kind], |r| r.get(0))
        }
        .unwrap_or(0);
        let total_all: i64 = conn
            .query_row("SELECT COUNT(*) FROM uploads", [], |r| r.get(0))
            .unwrap_or(0);
        let used: i64 = conn
            .query_row("SELECT COALESCE(SUM(size),0) FROM uploads", [], |r| r.get(0))
            .unwrap_or(0);
        let pages = std::cmp::max(
            1,
            (total + util::UPLOAD_PAGE_SIZE - 1) / util::UPLOAD_PAGE_SIZE,
        );
        let page = std::cmp::min(std::cmp::max(1, page_raw), pages);
        let offset = (page - 1) * util::UPLOAD_PAGE_SIZE;
        let mut items: Vec<Value> = Vec::new();
        let sql = if kind.is_empty() {
            "SELECT id, rel, name, ext, kind, size, created_at FROM uploads \
             ORDER BY created_at DESC, id DESC LIMIT ? OFFSET ?"
                .to_string()
        } else {
            "SELECT id, rel, name, ext, kind, size, created_at FROM uploads WHERE kind=? \
             ORDER BY created_at DESC, id DESC LIMIT ? OFFSET ?"
                .to_string()
        };
        let map_row = |r: &rusqlite::Row<'_>| -> rusqlite::Result<(
            i64,
            String,
            String,
            String,
            String,
            i64,
            String,
        )> {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        };
        let collected: Vec<(i64, String, String, String, String, i64, String)> = if kind.is_empty() {
            conn.prepare(&sql)
                .and_then(|mut s| {
                    s.query_map(rusqlite::params![util::UPLOAD_PAGE_SIZE, offset], map_row)
                        .map(|it| it.flatten().collect())
                })
                .unwrap_or_default()
        } else {
            conn.prepare(&sql)
                .and_then(|mut s| {
                    s.query_map(
                        rusqlite::params![kind, util::UPLOAD_PAGE_SIZE, offset],
                        map_row,
                    )
                    .map(|it| it.flatten().collect())
                })
                .unwrap_or_default()
        };
        for (id, rel, name, ext, k, size, created) in collected {
            items.push(upload_entry(
                &base, &rel, &name, &ext, &k, size, id, &created,
            ));
        }
        let mut counts = serde_json::Map::new();
        if let Ok(mut s) = conn.prepare("SELECT kind, COUNT(*) FROM uploads GROUP BY kind") {
            if let Ok(rows) = s.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))) {
                for (k, n) in rows.flatten() {
                    counts.insert(k, json!(n));
                }
            }
        }
        (
            items,
            total,
            total_all,
            used,
            Value::Object(counts),
            pages,
            page,
        )
    };
    Ok(st.render(
        "uploads.html",
        json!({
            "items": items,
            "cur_kind": kind,
            "page": page,
            "pages": pages,
            "total": total,
            "total_all": total_all,
            "used": used,
            "counts": counts,
            "kinds": KIND_LABELS.iter().map(|(k, l)| json!([k, l])).collect::<Vec<_>>(),
            "request": {"full_path": req_full_path},
        }),
    ))
}

// ---------------------------------------------------------------- 删除
pub async fn delete_upload(
    State(st): State<AppState>,
    Extension(sess): Extension<SessionCell>,
    Path(uid): Path<i64>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, AppError> {
    if !st.admin {
        return Err(st.err(404, "你访问的页面不存在"));
    }
    let (data, _) = crate::actions::read_payload(&headers, &body);
    if !csrf_ok(&headers, Some(&data), &sess) {
        return Err(csrf_fail());
    }
    {
        let conn = st.db.lock();
        let rel: Option<String> = conn
            .query_row("SELECT rel FROM uploads WHERE id=?", [uid], |r| r.get(0))
            .ok();
        if let Some(rel) = rel {
            let _ = conn.execute("DELETE FROM uploads WHERE id=?", [uid]);
            let root = st.cfg.upload_root();
            let path = root.join(rel.replace('/', std::path::MAIN_SEPARATOR_STR));
            // 再保险一次：只删 uploads/ 目录里的东西
            if path.starts_with(&root) {
                let _ = std::fs::remove_file(&path);
            }
        }
    }
    let next = data
        .get("next")
        .and_then(|v| v.as_str())
        .unwrap_or("/files")
        .to_string();
    Ok(state::redirect_safe(&next))
}
