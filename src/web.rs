//! 路由表、两层中间件（签名会话 + 安全响应头）、静态资源。

use crate::pages;
use crate::state::{self, AppState};
use crate::session::Session;
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use parking_lot::Mutex;
use std::sync::Arc;
use tower_http::services::ServeDir;

pub type SessionCell = Arc<Mutex<Session>>;

pub fn session_id(cell: &SessionCell) -> String {
    cell.lock().data.sid.clone()
}

const CSP: &str = "default-src 'self'; \
script-src 'self' 'nonce-{nonce}' https://cdn.jsdelivr.net; \
style-src 'self' 'unsafe-inline' https://cdn.jsdelivr.net; \
img-src 'self' data: https: http:; \
media-src 'self'; \
frame-src 'none'; \
font-src 'self' data: https://cdn.jsdelivr.net; \
connect-src 'self'; \
object-src 'none'; base-uri 'none'; form-action 'self'; \
frame-ancestors 'none'";

pub fn router(st: AppState) -> Router {
    let static_dir = st.static_dir();
    let mut r = Router::new()
        .route("/", get(pages::index))
        .route("/a/{aid}", get(pages::article))
        .route("/a/{aid}/comment", post(crate::comments::add_comment))
        .route("/captcha.png", get(crate::api::captcha_png))
        .route("/api/captcha", get(crate::api::captcha_new))
        .route("/favicon.ico", get(pages::favicon))
        .route("/u/{*path}", get(crate::upload::serve))
        .nest_service("/static", ServeDir::new(static_dir))
        .fallback(pages::not_found);

    if st.admin {
        r = r
            .route("/admin", get(admin_entry))
            .route("/write", get(pages::editor_new).post(crate::actions::write_article))
            .route("/a/{aid}/edit", get(pages::editor_edit).post(crate::actions::edit_article))
            .route("/a/{aid}/publish", post(crate::actions::publish_article))
            .route("/a/{aid}/delete", post(crate::actions::delete_article))
            .route("/drafts", get(pages::drafts))
            .route("/manage", get(pages::manage))
            .route("/api/manage/{aid}", post(crate::actions::api_manage_article))
            // 删评论只属于站长：路由只挂在管理端，公网侧连路径都不存在
            .route("/a/{aid}/comment/{cid}/delete", post(crate::comments::delete_comment))
            .route("/api/site", post(crate::actions::api_site))
            .route("/api/avatar", post(crate::actions::api_avatar))
            .route("/api/preview", post(crate::actions::api_preview))
            .route("/files", get(crate::upload::files_page))
            .route("/files/{uid}/delete", post(crate::upload::delete_upload))
            .route("/api/upload/init", post(crate::upload::init))
            .route("/api/upload/chunk", post(crate::upload::chunk))
            .route("/api/upload/complete", post(crate::upload::complete))
            .route("/api/upload/abort", post(crate::upload::abort));
    }

    r.layer(DefaultBodyLimit::max(9 * 1024 * 1024))
        .layer(middleware::from_fn_with_state(st.clone(), security_headers))
        .layer(middleware::from_fn_with_state(st.clone(), session_mw))
        .with_state(st)
}

async fn admin_entry() -> Response {
    state::redirect("/manage")
}

/// 签名会话：每请求读 Cookie，响应时写回去（会话里只有 CSRF / 浏览器 id / 冷却时间）。
async fn session_mw(State(st): State<AppState>, mut req: Request, next: Next) -> Response {
    let secure = state::is_https(req.headers(), st.cfg.trust_proxy);
    let sess = Session::load(&st.cfg.secret, req.headers());
    let ctx = state::ReqCtx {
        csrf: sess.data.csrf.clone(),
        nonce: crate::util::random_hex(12),
        owner: st.admin,
    };
    let cell: SessionCell = Arc::new(Mutex::new(sess));
    let cell_for_resp = cell.clone();
    let mut resp = state::CTX
        .scope(ctx, async move {
            req.extensions_mut().insert(cell);
            next.run(req).await
        })
        .await;
    let encoded = cell_for_resp.lock().encode(&st.cfg.secret);
    if let Ok(v) = HeaderValue::from_str(&crate::session::session_cookie(&encoded, secure)) {
        resp.headers_mut().append(header::SET_COOKIE, v);
    }
    resp
}

async fn security_headers(
    State(st): State<AppState>,
    req: Request,
    next: Next,
) -> Response {
    let is_https = state::is_https(req.headers(), st.cfg.trust_proxy);
    let mut resp = next.run(req).await;
    let h = resp.headers_mut();
    h.entry(header::X_CONTENT_TYPE_OPTIONS)
        .or_insert(HeaderValue::from_static("nosniff"));
    h.entry(header::X_FRAME_OPTIONS)
        .or_insert(HeaderValue::from_static("DENY"));
    h.entry(header::REFERRER_POLICY)
        .or_insert(HeaderValue::from_static("strict-origin-when-cross-origin"));
    let nonce = state::ctx().nonce;
    if let Ok(v) = HeaderValue::from_str(&CSP.replace("{nonce}", &nonce)) {
        h.entry(header::CONTENT_SECURITY_POLICY).or_insert(v);
    }
    if is_https {
        h.entry(header::STRICT_TRANSPORT_SECURITY)
            .or_insert(HeaderValue::from_static("max-age=31536000"));
    }
    resp
}

/// 413 之类的框架级错误也走统一错误页（尽力而为）。
pub fn too_large(st: &AppState) -> Response {
    let mut r = st.err(413, "上传内容过大").into_response();
    *r.status_mut() = StatusCode::PAYLOAD_TOO_LARGE;
    r
}
