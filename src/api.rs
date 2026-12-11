//! 验证码图片与「换一张」接口。

use crate::state::{self, AppState};
use crate::util;
use crate::web::SessionCell;
use axum::extract::{Extension, Query, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde_json::json;
use std::collections::HashMap;

/// 给浏览器发一个随机 id（存签名会话）：限流按浏览器算，而不是按来源 IP。
///
/// 本站挂在反向代理 / Cloudflare 隧道后面，所有访客在服务端看到的 IP 都是
/// 同一个内网地址；按 IP 限流等于全站共用一个额度。
fn browser_id(sess: &SessionCell) -> String {
    let mut s = sess.lock();
    if s.data.sid.is_empty() {
        s.data.sid = util::random_hex(8);
    }
    s.data.sid.clone()
}

fn text_response(status: StatusCode, msg: &str) -> Response {
    let mut resp = Response::new(axum::body::Body::from(msg.to_string()));
    *resp.status_mut() = status;
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    resp
}

/// /captcha.png?t=<token>：图按 token 取，不写会话，多标签页互不顶。
pub async fn captcha_png(
    State(st): State<AppState>,
    Extension(sess): Extension<SessionCell>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    // 唯一一个谁都调得动、又要逐像素画图的接口，必须限流，而且放在最前面
    if !st
        .rates
        .ok(&format!("captcha:{}", browser_id(&sess)), util::CAPTCHA_RATE.0, util::CAPTCHA_RATE.1)
    {
        let mut resp = text_response(
            StatusCode::TOO_MANY_REQUESTS,
            "验证码请求过于频繁，请稍后再试",
        );
        resp.headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from_static("60"));
        return resp;
    }
    let token = q.get("t").cloned().unwrap_or_default();
    let png = {
        let conn = st.db.lock();
        crate::captcha::png(&conn, &token)
    };
    let png = match png {
        Some(p) => p,
        None => {
            let mut resp = text_response(
                StatusCode::GONE,
                "验证码已过期，请刷新页面重新获取",
            );
            resp.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            return resp;
        }
    };
    let mut resp = Response::new(axum::body::Body::from(png));
    let h = resp.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("image/png"));
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, no-cache, must-revalidate, max-age=0"),
    );
    h.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    resp
}

/// 「换一张」：发新 token，前端同时更新隐藏域和 <img>。
pub async fn captcha_new(
    State(st): State<AppState>,
    Extension(sess): Extension<SessionCell>,
) -> Response {
    if !st
        .rates
        .ok(&format!("captcha:{}", browser_id(&sess)), util::CAPTCHA_RATE.0, util::CAPTCHA_RATE.1)
    {
        let mut resp = Json(json!({"ok": false, "error": "换验证码太频繁，稍等一会儿再试"}))
            .into_response();
        *resp.status_mut() = StatusCode::TOO_MANY_REQUESTS;
        return resp;
    }
    let token = {
        let conn = st.db.lock();
        crate::captcha::issue(&conn).unwrap_or_default()
    };
    let mut resp = Json(json!({
        "ok": true,
        "token": token,
        "url": format!("/captcha.png?t={token}"),
    }))
    .into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    let _ = state::ctx().nonce;
    resp
}
