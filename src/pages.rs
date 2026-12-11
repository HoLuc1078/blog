//! 页面渲染：首页、文章页、草稿箱、管理页、编辑器。

use crate::md::MdCtx;
use crate::session;
use crate::state::{self, AppError, AppState};
use crate::util;
use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use regex::Regex;
use rusqlite::Connection;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::OnceLock;

// ---------------------------------------------------------------- 数据结构
#[derive(Serialize, Clone)]
pub struct IndexPost {
    pub id: i64,
    pub title: String,
    pub summary: String,
    pub created: String,
    pub views: i64,
    pub tags: Vec<String>,
    pub pin: i64,
    pub cmt: i64,
    pub flags: Vec<util::Flag>,
    pub flag_keys: Vec<String>,
    pub icon: String,
}

#[derive(Serialize, Clone)]
pub struct ManagePost {
    pub id: i64,
    pub title: String,
    pub status: String,
    pub draft: bool,
    pub pin: i64,
    pub created: String,
    pub updated: String,
    pub created_raw: String,
    pub updated_raw: String,
    pub views: i64,
    pub cmt: i64,
    pub tags: Vec<String>,
    pub edited: bool,
    pub icon: String,
}

#[derive(Serialize, Clone)]
pub struct DraftPost {
    pub id: i64,
    pub title: String,
    pub tags: Vec<String>,
    pub created: String,
    pub flags: Vec<util::Flag>,
    pub icon: String,
}

#[derive(Serialize, Clone, Debug)]
pub struct Reply {
    pub id: i64,
    pub name: String,
    pub ip_show: String,
    pub ip_geo: String,
    pub content: String,
    pub created: String,
    pub reply_to: String,
}

#[derive(Serialize, Clone, Debug)]
pub struct Thread {
    pub id: i64,
    pub name: String,
    pub ip_show: String,
    pub ip_geo: String,
    pub content: String,
    pub created: String,
    pub replies: Vec<Reply>,
}

/// 评论原样行（未做两级整理）。
#[derive(Clone)]
pub struct CmtRow {
    pub id: i64,
    pub parent_id: i64,
    pub author_name: String,
    pub ip: String,
    pub ip_geo: String,
    pub content: String,
    pub created_at: String,
}

pub fn tag_list(csv: &str) -> Vec<String> {
    csv.split(',')
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .collect()
}

pub fn read_cmt_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<CmtRow> {
    Ok(CmtRow {
        id: r.get(0)?,
        parent_id: r.get(1)?,
        author_name: r.get(2)?,
        ip: r.get(3)?,
        ip_geo: r.get(4)?,
        content: r.get(5)?,
        created_at: r.get(6)?,
    })
}

/// 评论归属地：库里有就用库里的；没有时内网地址显示「内网」（对齐 app.py 的 ip_geo()）。
fn geo_show(ip: &str, geo: &str) -> String {
    if !geo.is_empty() {
        return geo.to_string();
    }
    if !ip.is_empty() && crate::geo::is_private(ip) {
        return "内网".to_string();
    }
    String::new()
}

/// 把评论整理成「顶层 + 其下回复」两级：回复的回复也挂在同一条线程里，标出回复对象。
pub fn thread_comments(rows: &[CmtRow], owner: bool) -> Vec<Thread> {
    let mut threads: Vec<Thread> = Vec::new();
    let mut index: HashMap<i64, usize> = HashMap::new();
    let mut names: HashMap<i64, String> = HashMap::new();
    for r in rows {
        let name = if r.author_name.is_empty() {
            "访客".to_string()
        } else {
            r.author_name.clone()
        };
        let ip_show = if owner {
            r.ip.clone()
        } else {
            util::mask_ip(&r.ip)
        };
        let created = util::fmt_dt(&r.created_at, true);
        if r.parent_id != 0 {
            if let Some(ti) = index.get(&r.parent_id).cloned() {
                let reply_to = names.get(&r.parent_id).cloned().unwrap_or_default();
                threads[ti].replies.push(Reply {
                    id: r.id,
                    name: name.clone(),
                    ip_show,
                    ip_geo: geo_show(&r.ip, &r.ip_geo),
                    content: r.content.clone(),
                    created,
                    reply_to,
                });
                names.insert(r.id, name);
                index.insert(r.id, ti);
                continue;
            }
        }
        let ti = threads.len();
        threads.push(Thread {
            id: r.id,
            name: name.clone(),
            ip_show,
            ip_geo: geo_show(&r.ip, &r.ip_geo),
            content: r.content.clone(),
            created,
            replies: Vec::new(),
        });
        names.insert(r.id, name);
        index.insert(r.id, ti);
    }
    threads
}

fn sql_to_json(v: rusqlite::types::Value) -> Value {
    use rusqlite::types::Value as V;
    match v {
        V::Null => Value::Null,
        V::Integer(i) => json!(i),
        V::Real(f) => json!(f),
        V::Text(s) => json!(s),
        V::Blob(b) => Value::String(String::from_utf8_lossy(&b).to_string()),
    }
}

/// 整行 -> JSON 对象（编辑器模板直接吃原始列）。
pub fn load_article(conn: &Connection, aid: i64) -> Option<Value> {
    conn.query_row("SELECT * FROM articles WHERE id=?", [aid], |r| {
        let mut obj = serde_json::Map::new();
        let stmt = r.as_ref();
        for i in 0..stmt.column_count() {
            let name = stmt.column_name(i).unwrap_or("").to_string();
            let v: rusqlite::types::Value = r.get(i)?;
            obj.insert(name, sql_to_json(v));
        }
        Ok(Value::Object(obj))
    })
    .ok()
}

fn s(v: &Value, key: &str) -> String {
    v.get(key).and_then(|x| x.as_str()).unwrap_or_default().to_string()
}

fn i(v: &Value, key: &str) -> i64 {
    v.get(key).and_then(|x| x.as_i64()).unwrap_or(0)
}

// ---------------------------------------------------------------- 首页
pub async fn index(
    State(st): State<AppState>,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Response, AppError> {
    let cur_tag: String = q
        .get("tag")
        .map(|t| t.trim().chars().take(util::MAX_TAG_LEN).collect())
        .unwrap_or_default();
    let mut posts: Vec<IndexPost> = Vec::new();
    let tags;
    {
        let conn = st.db.lock();
        let mut stmt = conn
            .prepare(
                "SELECT a.id, a.title, a.summary, a.content_md, a.tags, a.pin, a.flags, a.icon, \
                 a.views, a.created_at, \
                 (SELECT COUNT(*) FROM comments c WHERE c.article_id=a.id) cmt \
                 FROM articles a WHERE a.status='published' \
                 ORDER BY a.pin DESC, a.created_at DESC, a.id DESC",
            )
            .map_err(|e| st.err(500, &format!("服务器错误：{e}")))?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, String>(7)?,
                    r.get::<_, i64>(8)?,
                    r.get::<_, String>(9)?,
                    r.get::<_, i64>(10)?,
                ))
            })
            .map_err(|e| st.err(500, &format!("服务器错误：{e}")))?;
        for row in rows.flatten() {
            let (id, title, summary, content, tags_csv, pin, flags_csv, icon, views, created, cmt) = row;
            let summary = if summary.trim().is_empty() {
                crate::md::plain_excerpt(&content, 150)
            } else {
                summary
            };
            posts.push(IndexPost {
                id,
                title,
                summary,
                created: util::fmt_dt(&created, true),
                views,
                tags: tag_list(&tags_csv),
                pin,
                cmt,
                flags: util::flag_list(&flags_csv),
                flag_keys: flags_csv
                    .split(',')
                    .filter(|x| !x.is_empty())
                    .map(|x| x.to_string())
                    .collect(),
                icon,
            });
        }
        tags = util::all_tags(&conn);
    }
    let total = posts.len();
    // draft_n 只有首页传（对齐 app.py:1310 —— 它不在 inject_globals 里，
    // base.html 在没有这个变量的页面就什么都不显示）。
    let draft_n = if st.admin {
        st.db
            .lock()
            .query_row("SELECT COUNT(*) FROM articles WHERE status='draft'", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap_or(0)
    } else {
        0
    };
    Ok(st.render(
        "index.html",
        json!({ "posts": posts, "total": total, "cur_tag": cur_tag,
                "all_tags": tags, "draft_n": draft_n }),
    ))
}

// ---------------------------------------------------------------- 文章页
pub async fn article(
    State(st): State<AppState>,
    Path(aid): Path<i64>,
    Query(q): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let cmt_parent = q
        .get("cp")
        .and_then(|v| v.trim().parse::<i64>().ok())
        .unwrap_or(0);
    let cerr = q.get("cerr").cloned().unwrap_or_default();
    article_page(&st, &headers, aid, &cerr, cmt_parent, None, "", true).await
}

/// 渲染文章页。评论没提交成功时也走这里，把用户刚写的名字 / 正文原样回填。
pub async fn article_page(
    st: &AppState,
    headers: &HeaderMap,
    aid: i64,
    cerr: &str,
    cmt_parent: i64,
    prefill_name: Option<&str>,
    prefill_content: &str,
    count_view: bool,
) -> Result<Response, AppError> {
    let owner = st.admin;
    let post;
    let body_html: String;
    let mut need_geo: Vec<String> = Vec::new();
    let captcha_token: String;
    {
        let conn = st.db.lock();
        let row = match load_article(&conn, aid) {
            Some(r) => r,
            None => return Err(st.err(404, "你访问的页面不存在")),
        };
        let draft = util::is_draft(&s(&row, "status"));
        if draft && !owner {
            return Err(st.err(404, "你访问的页面不存在"));
        }
        let created_at = s(&row, "created_at");
        let updated_at = s(&row, "updated_at");
        let title = s(&row, "title");
        let problem_url = s(&row, "problem_url");
        let pid = problem_id(&problem_url);
        let pid = if pid.is_empty() { problem_id(&title) } else { pid };
        let views = i(&row, "views");
        let content = s(&row, "content_md");
        // 文章页的摘要框只显示作者手写的 summary；空就是空（首页卡片才用 plain_excerpt 兜底）
        let summary = s(&row, "summary");
        let problem = if !problem_url.trim().is_empty() {
            problem_url.trim().to_string()
        } else if !pid.is_empty() {
            format!("https://www.luogu.com.cn/problem/{pid}")
        } else {
            String::new()
        };
        let mut post_obj = json!({
            "id": aid,
            "title": title,
            "summary": summary,
            "content_md": content,
            "tags": tag_list(&s(&row, "tags")),
            "pin": i(&row, "pin"),
            "status": s(&row, "status"),
            "flags": util::flag_list(&s(&row, "flags")),
            "icon": s(&row, "icon"),
            "problem_url": problem_url,
            "problem": problem,
            "problem_label": pid,
            "views": views,
            "created_at": created_at,
            "updated_at": updated_at,
            "created": util::fmt_dt(&created_at, true),
            "updated": util::fmt_dt(&updated_at, true),
            "edited": updated_at != created_at,
            "draft": draft,
        });
        if !draft && count_view {
            let _ = conn.execute("UPDATE articles SET views=views+1 WHERE id=?", [aid]);
            post_obj["views"] = json!(views + 1);
        }
        let mut mctx = MdCtx::default();
        mctx.charge = owner || charge_unlocked_in_db(&conn, headers, &st.cfg.secret, aid);
        body_html = crate::md::render(&content, &mctx);
        let mut stmt = conn
            .prepare(
                "SELECT id, parent_id, author_name, ip, ip_geo, content, created_at \
                 FROM comments WHERE article_id=? ORDER BY created_at ASC, id ASC",
            )
            .map_err(|e| st.err(500, &format!("服务器错误：{e}")))?;
        let cmt_rows: Vec<CmtRow> = stmt
            .query_map([aid], read_cmt_row)
            .map_err(|e| st.err(500, &format!("服务器错误：{e}")))?
            .filter_map(|r| r.ok())
            .collect();
        for r in &cmt_rows {
            if r.ip_geo.is_empty() && !r.ip.is_empty() && !crate::geo::is_private(&r.ip) {
                need_geo.push(r.ip.clone());
            }
        }
        captcha_token = crate::captcha::issue(&conn).unwrap_or_default();
        post = post_obj;
    }
    // 归属地查询要走网络，别在持锁时 await
    for ip in need_geo.drain(..) {
        if let Some(text) = crate::geo::lookup(&ip).await {
            if !text.is_empty() {
                let conn = st.db.lock();
                let _ = conn.execute(
                    "UPDATE comments SET ip_geo=? WHERE ip=? AND (ip_geo IS NULL OR ip_geo='')",
                    rusqlite::params![text, ip],
                );
            }
        }
    }
    let comments;
    let cmt_total;
    {
        let conn = st.db.lock();
        let mut stmt = conn
            .prepare(
                "SELECT id, parent_id, author_name, ip, ip_geo, content, created_at \
                 FROM comments WHERE article_id=? ORDER BY created_at ASC, id ASC",
            )
            .map_err(|e| st.err(500, &format!("服务器错误：{e}")))?;
        let rows: Vec<CmtRow> = stmt
            .query_map([aid], read_cmt_row)
            .map_err(|e| st.err(500, &format!("服务器错误：{e}")))?
            .filter_map(|r| r.ok())
            .collect();
        comments = thread_comments(&rows, owner);
        cmt_total = comments.iter().map(|c| 1 + c.replies.len() as i64).sum::<i64>();
    }
    let outline = crate::md::outline(&body_html);
    let cmt_name = match prefill_name {
        Some(n) => n.to_string(),
        None => session::cookie_pct_value(headers, session::NAME_COOKIE).unwrap_or_default(),
    };
    let mut resp = st.render(
        "article.html",
        json!({
            "post": post,
            "body_html": body_html,
            "outline": outline,
            "comments": comments,
            "can_edit": owner,
            "cerr": cerr,
            "cmt_parent": cmt_parent,
            "captcha_token": captcha_token,
            "cmt_total": cmt_total,
            "cmt_name": cmt_name,
            "cmt_content": prefill_content,
        }),
    );
    if owner {
        state::no_store(&mut resp);
    }
    Ok(resp)
}

/// 确认那条评论还在（删掉评论 = 解锁失效）；站长永远算解锁。
fn charge_unlocked_in_db(conn: &Connection, headers: &HeaderMap, secret: &[u8], aid: i64) -> bool {
    for (a, cid) in session::charge_entries(headers, secret) {
        if a != aid {
            continue;
        }
        let ok = conn
            .query_row(
                "SELECT 1 FROM comments WHERE id=? AND article_id=?",
                rusqlite::params![cid, aid],
                |_| Ok(()),
            )
            .is_ok();
        if ok {
            return true;
        }
    }
    false
}

// ---------------------------------------------------------------- 题号识别
fn luogu_ref_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"~luogu\+?([A-Za-z]{1,4}(?:_[A-Za-z0-9]+)*[0-9][A-Za-z0-9_]*)").unwrap()
    })
}

fn luogu_id(raw: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"^([A-Za-z]+)(.*)$").unwrap());
    match re.captures(raw) {
        Some(c) => format!("{}{}", c[1].to_uppercase(), &c[2]),
        None => raw.to_uppercase(),
    }
}

/// 从标题或链接里认出题号（~luoguP1001 / .../problem/P1001），认不出返回空串。
pub fn problem_id(text: &str) -> String {
    for m in luogu_ref_re().find_iter(text) {
        // Rust 的 regex 不支持后行断言：手动检查前一个字符
        let prev = text[..m.start()].chars().last();
        if let Some(c) = prev {
            if c.is_ascii_alphanumeric() || c == '_' || c == '~' {
                continue;
            }
        }
        if let Some(cap) = luogu_ref_re().captures(m.as_str()) {
            return luogu_id(&cap[1]);
        }
    }
    static URL_RE: OnceLock<Regex> = OnceLock::new();
    let re = URL_RE.get_or_init(|| {
        Regex::new(r"luogu\.com\.cn/problem/([A-Za-z0-9_]+)").unwrap()
    });
    re.captures(text)
        .map(|c| c[1].to_string())
        .unwrap_or_default()
}

// ---------------------------------------------------------------- 草稿箱
pub async fn drafts(State(st): State<AppState>) -> Result<Response, AppError> {
    if !st.admin {
        return Ok(state::redirect("/admin"));
    }
    let list: Vec<DraftPost>;
    {
        let conn = st.db.lock();
        let mut stmt = conn
            .prepare(
                "SELECT id, title, tags, created_at, flags, icon FROM articles \
                 WHERE status='draft' ORDER BY created_at DESC, id DESC",
            )
            .map_err(|e| st.err(500, &format!("服务器错误：{e}")))?;
        let rows = stmt
            .query_map([], |r| {
                Ok(DraftPost {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    tags: tag_list(&r.get::<_, String>(2)?),
                    created: util::fmt_dt(&r.get::<_, String>(3)?, true),
                    flags: util::flag_list(&r.get::<_, String>(4)?),
                    icon: r.get(5)?,
                })
            })
            .map_err(|e| st.err(500, &format!("服务器错误：{e}")))?;
        list = rows.filter_map(|r| r.ok()).collect();
    }
    Ok(st.render("drafts.html", json!({ "drafts": list })))
}

// ---------------------------------------------------------------- 管理页
pub async fn manage(State(st): State<AppState>) -> Result<Response, AppError> {
    if !st.admin {
        return Ok(state::redirect("/admin"));
    }
    let posts: Vec<ManagePost>;
    {
        let conn = st.db.lock();
        let mut stmt = conn
            .prepare(
                "SELECT a.id, a.title, a.status, a.pin, a.created_at, a.updated_at, a.views, \
                 a.tags, a.icon, (SELECT COUNT(*) FROM comments c WHERE c.article_id=a.id) cmt \
                 FROM articles a ORDER BY a.pin DESC, a.created_at DESC, a.id DESC",
            )
            .map_err(|e| st.err(500, &format!("服务器错误：{e}")))?;
        let rows = stmt
            .query_map([], |r| {
                let created_at: String = r.get(4)?;
                let updated_at: String = r.get(5)?;
                Ok(ManagePost {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    draft: util::is_draft(&r.get::<_, String>(2)?),
                    status: r.get(2)?,
                    pin: r.get(3)?,
                    created: util::fmt_dt(&created_at, true),
                    updated: util::fmt_dt(&updated_at, true),
                    created_raw: created_at.clone(),
                    updated_raw: updated_at.clone(),
                    views: r.get(6)?,
                    cmt: r.get(9)?,
                    tags: tag_list(&r.get::<_, String>(7)?),
                    edited: updated_at != created_at,
                    icon: r.get(8)?,
                })
            })
            .map_err(|e| st.err(500, &format!("服务器错误：{e}")))?;
        posts = rows.filter_map(|r| r.ok()).collect();
    }
    let total = posts.len();
    Ok(st.render("manage.html", json!({ "posts": posts, "total": total })))
}

// ---------------------------------------------------------------- 编辑器（GET）
pub async fn editor_new(State(st): State<AppState>) -> Result<Response, AppError> {
    if !st.admin {
        return Ok(state::redirect("/admin"));
    }
    Ok(st.render("editor.html", json!({ "post": Value::Null, "error": "" })))
}

pub async fn editor_edit(
    State(st): State<AppState>,
    Path(aid): Path<i64>,
) -> Result<Response, AppError> {
    if !st.admin {
        return Ok(state::redirect("/admin"));
    }
    let post = {
        let conn = st.db.lock();
        load_article(&conn, aid)
    };
    match post {
        Some(p) => Ok(st.render("editor.html", json!({ "post": p, "error": "" }))),
        None => Err(st.err(404, "你访问的页面不存在")),
    }
}

// ---------------------------------------------------------------- 杂项
pub async fn favicon(State(st): State<AppState>) -> Response {
    let path = st.static_dir().join("favicon.svg");
    match tokio::fs::read(&path).await {
        Ok(bytes) => (StatusCode::OK, [(header::CONTENT_TYPE, "image/svg+xml")], bytes)
            .into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

pub async fn not_found(State(st): State<AppState>) -> AppError {
    st.err(404, "你访问的页面不存在")
}

pub fn html_response(html: String) -> Response {
    let mut resp = (StatusCode::OK, html).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    resp
}
