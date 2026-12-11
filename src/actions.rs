//! 写操作：发文 / 改文 / 发布 / 删除、后台管理接口、站点设置、头像、预览。

use crate::state::{self, AppError, AppState};
use crate::util;
use crate::web::SessionCell;
use axum::body::Bytes;
use axum::extract::{Extension, Multipart, Path, State};
use axum::http::{header, HeaderMap};
use axum::response::{IntoResponse, Response};
use axum::Json;
use regex::Regex;
use serde_json::{json, Value};
use std::sync::OnceLock;

/// 所有写接口的入口检查：管理端本来就免口令，这里只防跨站请求。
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

fn forbidden() -> AppError {
    AppError::json(400, json!({"error": "安全校验失败，请刷新页面"}))
}

/// 读请求体：JSON 或表单，统一成 JSON 对象。
pub fn read_payload(headers: &HeaderMap, body: &Bytes) -> (Value, bool) {
    let ctype = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ctype.contains("application/json") {
        let v: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
        let v = if v.is_object() { v } else { json!({}) };
        return (v, true);
    }
    if ctype.contains("application/x-www-form-urlencoded") {
        let mut map = serde_json::Map::new();
        for (k, v) in form_urlencoded::parse(body) {
            match map.get_mut(k.as_ref()) {
                Some(Value::Array(arr)) => arr.push(Value::String(v.to_string())),
                Some(existing) => {
                    let first = existing.take();
                    *existing = Value::Array(vec![first, Value::String(v.to_string())]);
                }
                None => {
                    map.insert(k.to_string(), Value::String(v.to_string()));
                }
            }
        }
        return (Value::Object(map), false);
    }
    (json!({}), false)
}

struct ArticleData {
    title: String,
    content: String,
    summary: String,
    tags: String,
    pin: i64,
    status: String,
    flags: String,
    icon: String,
    problem: Option<String>,
    created_utc: Option<String>,
    created_bad: bool,
    as_json: bool,
}

fn to_pin(value: Option<&Value>) -> i64 {
    let raw = match value {
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::String(s)) => s.trim().to_string(),
        _ => String::new(),
    };
    let n: i64 = raw.parse().unwrap_or(0);
    n.clamp(util::PIN_MIN, util::PIN_MAX)
}

fn clean_problem_url(value: &str) -> Option<String> {
    let mut s = value.trim().to_string();
    if s.is_empty() {
        return Some(String::new());
    }
    if s.chars().count() > 500 || s.contains(' ') || s.contains('\n') {
        return None;
    }
    static SCHEME: OnceLock<Regex> = OnceLock::new();
    let scheme = SCHEME.get_or_init(|| Regex::new(r"(?i)^https?://").unwrap());
    if !scheme.is_match(&s) {
        if !s.contains('.') {
            return None;
        }
        s = format!("https://{}", s.trim_start_matches('/'));
    }
    static URL: OnceLock<Regex> = OnceLock::new();
    let url = URL.get_or_init(|| Regex::new(r"(?i)^https?://[^\s/]+\.?[^\s/]*").unwrap());
    if url.is_match(&s) {
        Some(s)
    } else {
        None
    }
}

fn article_data(payload: &Value, as_json: bool, st: &AppState) -> ArticleData {
    let gs = |k: &str| -> String {
        payload
            .get(k)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    };
    let raw_created = gs("created").trim().to_string();
    let (created_utc, created_bad) = match util::parse_created(&raw_created) {
        util::ParsedTime::Empty => (None, false),
        util::ParsedTime::Ok(s) => (Some(s), false),
        util::ParsedTime::Bad => (None, true),
    };
    let status = if gs("status").trim().to_ascii_lowercase() == "draft" {
        "draft".to_string()
    } else {
        "published".to_string()
    };
    let problem_value = payload.get("problem").cloned().unwrap_or(Value::String(String::new()));
    let problem = match problem_value {
        Value::String(s) => clean_problem_url(&s),
        Value::Null => Some(String::new()),
        _ => None,
    };
    ArticleData {
        title: gs("title").trim().to_string(),
        content: gs("content"),
        summary: gs("summary").trim().to_string(),
        tags: util::clean_tags(payload.get("tags").unwrap_or(&Value::Null)),
        pin: to_pin(payload.get("pin")),
        status,
        flags: util::clean_flags(payload.get("flags").unwrap_or(&Value::Null)),
        icon: st
            .caches
            .icons
            .clean(&st.cfg.static_dir(), &gs("icon")),
        problem,
        created_utc,
        created_bad,
        as_json,
    }
}

fn validate_article(title: &str, content: &str, status: &str) -> Option<&'static str> {
    if title.is_empty() {
        return Some("标题不能为空");
    }
    if title.chars().count() > util::MAX_TITLE {
        return Some("标题过长");
    }
    if content.chars().count() > util::MAX_CONTENT {
        return Some("正文过长");
    }
    if status != "draft" && content.trim().is_empty() {
        return Some("正文不能为空");
    }
    None
}

fn validate(data: &ArticleData) -> Option<&'static str> {
    validate_article(&data.title, &data.content, &data.status)
        .or(if data.created_bad { Some("发布时间格式不正确") } else { None })
        .or(if data.problem.is_none() { Some("原题链接不正确") } else { None })
}

fn editor_error(st: &AppState, err: &str, draft: Value) -> Response {
    st.render("editor.html", json!({ "error": err, "post": draft }))
}

// ---------------------------------------------------------------- 发文
pub async fn write_article(
    State(st): State<AppState>,
    Extension(sess): Extension<SessionCell>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, AppError> {
    if !st.admin {
        return Err(st.err(404, "你访问的页面不存在"));
    }
    let (payload, as_json) = read_payload(&headers, &body);
    if !csrf_ok(&headers, Some(&payload), &sess) {
        return Err(forbidden());
    }
    let data = article_data(&payload, as_json, &st);
    if let Some(err) = validate(&data) {
        if data.as_json {
            return Err(AppError::json(400, json!({"error": err})));
        }
        let draft = json!({
            "title": data.title,
            "content_md": data.content,
            "summary": data.summary,
            "tags": data.tags,
            "pin": data.pin,
            "flags": data.flags,
            "icon": data.icon,
            "status": data.status,
            "problem_url": data.problem.clone().unwrap_or_default(),
            "created_at": data.created_utc.clone().unwrap_or_default(),
        });
        return Ok(editor_error(&st, err, draft));
    }
    let stamp = util::now_str();
    let created = data.created_utc.clone().unwrap_or_else(|| stamp.clone());
    let id = {
        let conn = st.db.lock();
        conn.execute(
            "INSERT INTO articles(title, summary, content_md, tags, pin, \
             status, flags, icon, problem_url, created_at, updated_at) \
             VALUES(?,?,?,?,?,?,?,?,?,?,?)",
            rusqlite::params![
                data.title,
                data.summary.chars().take(300).collect::<String>(),
                data.content,
                data.tags,
                data.pin,
                data.status,
                data.flags,
                data.icon,
                data.problem.clone().unwrap_or_default(),
                created,
                created
            ],
        )
        .map_err(|e| AppError::json(500, json!({"error": format!("保存失败：{e}")})))?;
        conn.last_insert_rowid()
    };
    if data.as_json {
        return Ok(Json(json!({"ok": true, "id": id, "status": data.status})).into_response());
    }
    if data.status == "draft" {
        return Ok(state::redirect("/drafts"));
    }
    Ok(state::redirect(&format!("/a/{id}")))
}

// ---------------------------------------------------------------- 改文
pub async fn edit_article(
    State(st): State<AppState>,
    Extension(sess): Extension<SessionCell>,
    Path(aid): Path<i64>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, AppError> {
    if !st.admin {
        return Err(st.err(404, "你访问的页面不存在"));
    }
    let row = {
        let conn = st.db.lock();
        crate::pages::load_article(&conn, aid)
    };
    let row = match row {
        Some(r) => r,
        None => return Err(st.err(404, "你访问的页面不存在")),
    };
    let (payload, as_json) = read_payload(&headers, &body);
    if !csrf_ok(&headers, Some(&payload), &sess) {
        return Err(forbidden());
    }
    let data = article_data(&payload, as_json, &st);
    if let Some(err) = validate(&data) {
        if data.as_json {
            return Err(AppError::json(400, json!({"error": err})));
        }
        let mut draft = row.clone();
        draft["title"] = json!(data.title);
        draft["content_md"] = json!(data.content);
        draft["summary"] = json!(data.summary);
        draft["tags"] = json!(data.tags);
        draft["pin"] = json!(data.pin);
        draft["flags"] = json!(data.flags);
        draft["icon"] = json!(data.icon);
        draft["status"] = json!(data.status);
        if data.problem.is_some() {
            draft["problem_url"] = json!(data.problem.clone().unwrap_or_default());
        }
        if data.created_utc.is_some() {
            draft["created_at"] = json!(data.created_utc.clone().unwrap_or_default());
        }
        return Ok(editor_error(&st, err, draft));
    }
    let old_updated = row.get("updated_at").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let old_created = row.get("created_at").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let updated = if data.status == "published" {
        util::now_str()
    } else {
        old_updated
    };
    {
        let conn = st.db.lock();
        conn.execute(
            "UPDATE articles SET title=?, summary=?, content_md=?, tags=?, pin=?, \
             status=?, flags=?, icon=?, problem_url=?, created_at=?, updated_at=? \
             WHERE id=?",
            rusqlite::params![
                data.title,
                data.summary.chars().take(300).collect::<String>(),
                data.content,
                data.tags,
                data.pin,
                data.status,
                data.flags,
                data.icon,
                data.problem.clone().unwrap_or_default(),
                data.created_utc.clone().unwrap_or(old_created),
                updated,
                aid
            ],
        )
        .map_err(|e| AppError::json(500, json!({"error": format!("保存失败：{e}")})))?;
    }
    if data.as_json {
        return Ok(Json(json!({"ok": true, "id": aid, "status": data.status})).into_response());
    }
    if data.status == "draft" {
        return Ok(state::redirect("/drafts"));
    }
    Ok(state::redirect(&format!("/a/{aid}")))
}

// ---------------------------------------------------------------- 发布 / 删除
pub async fn publish_article(
    State(st): State<AppState>,
    Extension(sess): Extension<SessionCell>,
    Path(aid): Path<i64>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, AppError> {
    if !st.admin {
        return Err(st.err(404, "你访问的页面不存在"));
    }
    let (payload, _) = read_payload(&headers, &body);
    if !csrf_ok(&headers, Some(&payload), &sess) {
        return Err(forbidden());
    }
    {
        let conn = st.db.lock();
        let exists = conn
            .query_row("SELECT 1 FROM articles WHERE id=?", [aid], |_| Ok(()))
            .is_ok();
        if !exists {
            return Err(st.err(404, "你访问的页面不存在"));
        }
        let _ = conn.execute(
            "UPDATE articles SET status='published', updated_at=? WHERE id=?",
            rusqlite::params![util::now_str(), aid],
        );
    }
    Ok(state::redirect(&format!("/a/{aid}")))
}

pub async fn delete_article(
    State(st): State<AppState>,
    Extension(sess): Extension<SessionCell>,
    Path(aid): Path<i64>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, AppError> {
    if !st.admin {
        return Err(st.err(404, "你访问的页面不存在"));
    }
    let (payload, _) = read_payload(&headers, &body);
    if !csrf_ok(&headers, Some(&payload), &sess) {
        return Err(forbidden());
    }
    {
        let conn = st.db.lock();
        let exists = conn
            .query_row("SELECT 1 FROM articles WHERE id=?", [aid], |_| Ok(()))
            .is_ok();
        if !exists {
            return Err(st.err(404, "你访问的页面不存在"));
        }
        let _ = conn.execute("DELETE FROM comments WHERE article_id=?", [aid]);
        let _ = conn.execute("DELETE FROM articles WHERE id=?", [aid]);
    }
    Ok(state::redirect("/"))
}

// ---------------------------------------------------------------- 后台管理
pub async fn api_manage_article(
    State(st): State<AppState>,
    Extension(sess): Extension<SessionCell>,
    Path(aid): Path<i64>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, AppError> {
    if !st.admin {
        return Err(st.err(404, "你访问的页面不存在"));
    }
    let (payload, _) = read_payload(&headers, &body);
    if !csrf_ok(&headers, Some(&payload), &sess) {
        return Err(forbidden());
    }
    let (old_created, old_updated) = {
        let conn = st.db.lock();
        match conn.query_row(
            "SELECT created_at, updated_at FROM articles WHERE id=?",
            [aid],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        ) {
            Ok(v) => v,
            Err(_) => return Err(AppError::json(404, json!({"error": "文章不存在"}))),
        }
    };
    let gs = |k: &str| -> String {
        payload
            .get(k)
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string()
    };
    let created = match util::parse_created(&gs("created")) {
        util::ParsedTime::Bad => {
            return Err(AppError::json(400, json!({"error": "创建时间格式不正确"})))
        }
        util::ParsedTime::Ok(s) => s,
        util::ParsedTime::Empty => old_created,
    };
    let mut updated = match util::parse_created(&gs("updated")) {
        util::ParsedTime::Bad => {
            return Err(AppError::json(400, json!({"error": "修改时间格式不正确"})))
        }
        util::ParsedTime::Ok(s) => s,
        util::ParsedTime::Empty => old_updated,
    };
    if created > updated {
        updated = created.clone();
    }
    let status = if gs("status").trim().to_ascii_lowercase() == "draft" {
        "draft"
    } else {
        "published"
    };
    let pin = to_pin(payload.get("pin"));
    {
        let conn = st.db.lock();
        let _ = conn.execute(
            "UPDATE articles SET pin=?, status=?, created_at=?, updated_at=? WHERE id=?",
            rusqlite::params![pin, status, created, updated, aid],
        );
    }
    Ok(Json(json!({
        "ok": true,
        "id": aid,
        "pin": pin,
        "status": status,
        "created": util::fmt_dt(&created, true),
        "updated": util::fmt_dt(&updated, true),
        "edited": updated != created,
    }))
    .into_response())
}

// ---------------------------------------------------------------- 站点设置
pub async fn api_site(
    State(st): State<AppState>,
    Extension(sess): Extension<SessionCell>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, AppError> {
    if !st.admin {
        return Err(st.err(404, "你访问的页面不存在"));
    }
    let (payload, _) = read_payload(&headers, &body);
    if !csrf_ok(&headers, Some(&payload), &sess) {
        return Err(forbidden());
    }
    let mut upd: Vec<String> = Vec::new();
    let mut warns: Vec<String> = Vec::new();
    let n = |k: &str| payload.get(k).map(|v| v.as_str().unwrap_or("").trim().to_string());
    {
        let conn = st.db.lock();
        let mut put = |key: &str, value: &str| -> rusqlite::Result<()> {
            util::cfg_set(&conn, key, value)
        };
        if payload.get("site_title").is_some() {
            let v = n("site_title").unwrap_or_default();
            if v.is_empty() || v.chars().count() > 40 {
                return Err(AppError::json(400, json!({"error": "站点标题为空或过长"})));
            }
            put("site_title", &v).ok();
            upd.push("site_title".into());
        }
        if payload.get("site_subtitle").is_some() {
            put("site_subtitle", &n("site_subtitle").unwrap_or_default()).ok();
            upd.push("site_subtitle".into());
        }
        if payload.get("author_nickname").is_some() {
            let v = n("author_nickname").unwrap_or_default();
            if v.is_empty() {
                return Err(AppError::json(400, json!({"error": "昵称不能为空"})));
            }
            if v.chars().count() > 30 {
                return Err(AppError::json(400, json!({"error": "昵称不能为空"})));
            }
            put("author_nickname", &v).ok();
            upd.push("author_nickname".into());
        }
        if payload.get("author_bio").is_some() {
            let v = n("author_bio").unwrap_or_default();
            if v.chars().count() > util::MAX_BIO {
                return Err(AppError::json(400, json!({"error": "简介过长"})));
            }
            put("author_bio", &v).ok();
            upd.push("author_bio".into());
        }
        if payload.get("footer_text").is_some() {
            let v = n("footer_text").unwrap_or_default();
            if v.chars().count() > 200 {
                return Err(AppError::json(400, json!({"error": "页脚过长"})));
            }
            put("footer_text", &v).ok();
            upd.push("footer_text".into());
        }
        for (field, key, label) in [
            ("links", "author_links", "友链"),
            ("contacts", "author_contacts", "联系方式"),
        ] {
            if let Some(v) = payload.get(field) {
                let arr = v.as_array().cloned().unwrap_or_default();
                if arr.len() > util::MAX_LINKS {
                    return Err(AppError::json(
                        400,
                        json!({"error": format!("{label}最多 {} 条", util::MAX_LINKS)}),
                    ));
                }
                let (clean, skipped) = util::clean_links(v);
                let text = serde_json::to_string(&clean).unwrap_or_else(|_| "[]".into());
                util::cfg_set(&conn, key, &text).ok();
                upd.push(field.into());
                if skipped > 0 {
                    warns.push(format!("{skipped} 条{label}已忽略"));
                }
            }
        }
    }
    if upd.is_empty() {
        return Err(AppError::json(400, json!({"error": "没有可更新的字段"})));
    }
    if !warns.is_empty() {
        return Ok(Json(json!({"ok": true, "updated": upd, "warn": warns.join("；")})).into_response());
    }
    Ok(Json(json!({"ok": true, "updated": upd})).into_response())
}

pub async fn api_avatar(
    State(st): State<AppState>,
    Extension(sess): Extension<SessionCell>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Result<Response, AppError> {
    if !st.admin {
        return Err(st.err(404, "你访问的页面不存在"));
    }
    if !csrf_ok(&headers, None, &sess) {
        return Err(forbidden());
    }
    let mut bytes: Option<Vec<u8>> = None;
    while let Ok(Some(field)) = multipart.next_field().await {
        if field.name() == Some("file") {
            if let Ok(data) = field.bytes().await {
                bytes = Some(data.to_vec());
            }
        }
    }
    let bytes = match bytes {
        Some(b) if !b.is_empty() => b,
        _ => return Err(AppError::json(400, json!({"error": "未选择文件"}))),
    };
    if let Err(e) = util::save_avatar(&bytes, &st.cfg.avatar_path()) {
        return Err(AppError::json(400, json!({"error": e})));
    }
    let url = util::avatar_url(&st.cfg.avatar_path());
    Ok(Json(json!({"ok": true, "avatar": url})).into_response())
}

pub async fn api_preview(
    State(st): State<AppState>,
    Extension(sess): Extension<SessionCell>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, AppError> {
    if !st.admin {
        return Err(st.err(404, "你访问的页面不存在"));
    }
    let (payload, _) = read_payload(&headers, &body);
    if !csrf_ok(&headers, Some(&payload), &sess) {
        return Err(forbidden());
    }
    let md = payload.get("md").and_then(|v| v.as_str()).unwrap_or("");
    if md.chars().count() > util::MAX_CONTENT {
        return Err(AppError::json(400, json!({"error": "正文过长"})));
    }
    let mut ctx = crate::md::MdCtx::default();
    ctx.charge = true;
    let html = crate::md::render(md, &ctx);
    Ok(Json(json!({"ok": true, "html": html})).into_response())
}
