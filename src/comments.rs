//! 评论：提交（限流 / 验证码 / 15 秒冷却）与站长删除（递归删子树）。

use crate::pages;
use crate::state::{self, AppError, AppState};
use crate::util;
use crate::web::SessionCell;
use axum::extract::{ConnectInfo, Extension, Multipart, Path, State};
use axum::http::{header, HeaderMap, HeaderValue};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;
use std::net::SocketAddr;

const ERR_NAME: &str = "名字不合法：不能为空、最多 20 字，也不能带 < > 或换行";
const ERR_CONTENT: &str = "评论内容为空，或者太长了（最多 5000 字）";
const ERR_RATE: &str = "提交太频繁了，过几分钟再来";
const ERR_CAPTCHA: &str = "验证码不正确，已经给你换了一张（评论内容还在）";
const ERR_SLOW: &str = "发言太快，15 秒后再试";

fn err_text(code: &str) -> &'static str {
    match code {
        "name" => ERR_NAME,
        "content" => ERR_CONTENT,
        "rate" => ERR_RATE,
        "captcha" => ERR_CAPTCHA,
        "slow" => ERR_SLOW,
        _ => "提交失败，请稍后再试",
    }
}

fn wants_json(headers: &HeaderMap, path: &str) -> bool {
    let is_json = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.to_ascii_lowercase().contains("application/json"))
        .unwrap_or(false);
    let xhr = headers
        .get("x-requested-with")
        .and_then(|v| v.to_str().ok())
        .map(|v| v == "XMLHttpRequest")
        .unwrap_or(false);
    is_json || path.starts_with("/api/") || xhr
}

/// 评论没提交成功：名字和正文原样退回，别让人白打一遍。
async fn comment_failed(
    st: &AppState,
    headers: &HeaderMap,
    aid: i64,
    err: &str,
    parent_id: i64,
    name: &str,
    content: &str,
    as_json: bool,
) -> Result<Response, AppError> {
    if as_json {
        let token = {
            let conn = st.db.lock();
            crate::captcha::issue(&conn).unwrap_or_default()
        };
        let mut resp = Json(json!({
            "ok": false,
            "error": err,
            "message": err_text(err),
            "captcha": {"token": token, "url": format!("/captcha.png?t={token}")},
        }))
        .into_response();
        *resp.status_mut() = axum::http::StatusCode::BAD_REQUEST;
        resp.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-store"),
        );
        return Ok(resp);
    }
    pages::article_page(
        st,
        headers,
        aid,
        err,
        parent_id,
        Some(name),
        content,
        false,
    )
    .await
}

pub async fn add_comment(
    State(st): State<AppState>,
    Extension(sess): Extension<SessionCell>,
    Path(aid): Path<i64>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    mut multipart: Multipart,
) -> Result<Response, AppError> {
    let as_json = wants_json(&headers, &format!("/a/{aid}/comment"));
    let mut name = String::new();
    let mut content = String::new();
    let mut captcha = String::new();
    let mut captcha_token = String::new();
    let mut parent_id: i64 = 0;
    let mut csrf = String::new();
    while let Ok(Some(field)) = multipart.next_field().await {
        let key = field.name().unwrap_or("").to_string();
        let text = field.text().await.unwrap_or_default();
        match key.as_str() {
            "name" => name = text.trim().to_string(),
            "content" => content = text.trim().to_string(),
            "captcha" => captcha = text,
            "captcha_token" => captcha_token = text,
            "parent_id" => parent_id = text.trim().parse::<i64>().unwrap_or(0),
            "_csrf" => csrf = text,
            _ => {}
        }
    }
    let header_csrf = headers
        .get("x-csrf-token")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let token = if header_csrf.is_empty() {
        csrf
    } else {
        header_csrf
    };
    if token.is_empty() || token != sess.lock().data.csrf {
        if as_json {
            return Err(AppError::json(
                400,
                json!({"error": "安全校验失败，请刷新页面"}),
            ));
        }
        return Err(st.err(400, "安全校验失败，请刷新页面"));
    }
    // 文章必须存在；草稿对游客来说连链接都打不开，自然也不该被挂评论
    let draft_and_hidden;
    {
        let conn = st.db.lock();
        let row = conn
            .query_row("SELECT status FROM articles WHERE id=?", [aid], |r| {
                r.get::<_, String>(0)
            })
            .ok();
        match row {
            None => return Err(st.err(404, "你访问的页面不存在")),
            Some(status) => {
                draft_and_hidden = util::is_draft(&status) && !st.admin;
            }
        }
        if parent_id != 0 {
            let ok = conn
                .query_row(
                    "SELECT 1 FROM comments WHERE id=? AND article_id=?",
                    rusqlite::params![parent_id, aid],
                    |_| Ok(()),
                )
                .is_ok();
            if !ok {
                parent_id = 0;
            }
        }
    }
    if draft_and_hidden {
        return Err(st.err(404, "你访问的页面不存在"));
    }
    let client_ip = util::ip_of(&headers, Some(peer), st.cfg.trust_proxy, st.cfg.hops);
    let mut err = "";
    if name.is_empty()
        || name.chars().count() > util::MAX_NAME
        || name.contains('<')
        || name.contains('>')
        || name.contains('\r')
        || name.contains('\n')
        || name.contains('\t')
    {
        err = "name";
    } else if content.is_empty() || content.chars().count() > util::MAX_COMMENT {
        err = "content";
    } else if !st
        .rates
        .ok(&format!("cmt:{client_ip}"), util::COMMENT_RATE.0, util::COMMENT_RATE.1)
    {
        // 限流必须排在验证码前面：「答对才通过」放前面等于不限次数
        err = "rate";
    } else {
        let ok = {
            let conn = st.db.lock();
            crate::captcha::check(&conn, &captcha_token, &captcha)
        };
        if !ok {
            err = "captcha";
        } else {
            let last = sess.lock().data.last_cmt;
            if last > 0 && session_now() - last < util::COMMENT_COOLDOWN {
                err = "slow";
            }
        }
    }
    if !err.is_empty() {
        return comment_failed(&st, &headers, aid, err, parent_id, &name, &content, as_json).await;
    }
    let geo = crate::geo::lookup(&client_ip).await.unwrap_or_default();
    let cid = {
        let conn = st.db.lock();
        conn.execute(
            "INSERT INTO comments(article_id, parent_id, author_name, ip, ip_geo, content) \
             VALUES(?,?,?,?,?,?)",
            rusqlite::params![aid, parent_id, name, client_ip, geo, content],
        )
        .map_err(|e| AppError::json(500, json!({"error": format!("保存失败：{e}")})))?;
        conn.last_insert_rowid()
    };
    sess.lock().data.last_cmt = session_now();
    let secure = state::is_https(&headers, st.cfg.trust_proxy);
    let redirect_to = format!("/a/{aid}#comments");
    let mut resp = if as_json {
        Json(json!({"ok": true, "id": cid, "redirect": redirect_to})).into_response()
    } else {
        state::redirect(&redirect_to)
    };
    if let Ok(v) = HeaderValue::from_str(&crate::session::name_cookie(&name, secure)) {
        resp.headers_mut().append(header::SET_COOKIE, v);
    }
    if let Ok(v) = HeaderValue::from_str(&crate::session::grant_charge(
        &headers,
        &st.cfg.secret,
        aid,
        cid,
        secure,
    )) {
        resp.headers_mut().append(header::SET_COOKIE, v);
    }
    Ok(resp)
}

fn session_now() -> i64 {
    crate::session::now_epoch()
}

pub async fn delete_comment(
    State(st): State<AppState>,
    Extension(sess): Extension<SessionCell>,
    Path((aid, cid)): Path<(i64, i64)>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<Response, AppError> {
    if !st.admin {
        return Err(st.err(404, "你访问的页面不存在"));
    }
    let (data, _) = crate::actions::read_payload(&headers, &body);
    let token = headers
        .get("x-csrf-token")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string())
        .or_else(|| {
            data.get("_csrf")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
        })
        .unwrap_or_default();
    if token.is_empty() || token != sess.lock().data.csrf {
        return Err(st.err(400, "安全校验失败，请刷新页面"));
    }
    {
        let conn = st.db.lock();
        let exists = conn
            .query_row(
                "SELECT 1 FROM comments WHERE id=? AND article_id=?",
                rusqlite::params![cid, aid],
                |_| Ok(()),
            )
            .is_ok();
        if exists {
            // 连带删掉它下面的所有回复（回复的回复也一起）
            let _ = conn.execute(
                "WITH RECURSIVE sub(id) AS ( \
                     SELECT ? UNION ALL \
                     SELECT c.id FROM comments c JOIN sub ON c.parent_id = sub.id \
                 ) \
                 DELETE FROM comments WHERE id IN (SELECT id FROM sub)",
                [cid],
            );
        }
    }
    Ok(state::redirect(&format!("/a/{aid}#comments")))
}
