//! 应用状态、模板环境、每请求上下文（CSRF / nonce / 是否站长）、渲染与错误页。

use crate::config::Config;
use crate::db::Db;
use crate::md::{MdCtx, OutlineItem};
use crate::session::Session;
use crate::util::{self, IconCache};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use minijinja::value::Value;
use minijinja::{Environment, Template};
use parking_lot::Mutex;
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;

pub struct Caches {
    pub icons: IconCache,
    pub theme: Mutex<(u128, String)>,
    pub asset: Mutex<(u128, String)>,
}

/// 模板闭包需要的只读环境（避免 AppState 与 Environment 互相持有）。
pub struct EnvShared {
    pub static_dir: PathBuf,
    pub templates_dir: PathBuf,
    pub theme_from_bg: bool,
    pub bg_path: PathBuf,
    pub caches: Arc<Caches>,
}

#[derive(Clone)]
pub struct AppState {
    pub db: Db,
    pub cfg: Arc<Config>,
    pub admin: bool,
    pub caches: Arc<Caches>,
    pub rates: Arc<util::RateLimiter>,
    pub env: Environment<'static>,
    pub http: reqwest::Client,
}

/// 每请求上下文：模板里的 csrf_token() / csp_nonce() 和 is_owner 都读它。
#[derive(Clone, Default)]
pub struct ReqCtx {
    pub csrf: String,
    pub nonce: String,
    pub owner: bool,
}

tokio::task_local! {
    pub static CTX: ReqCtx;
}

pub fn ctx() -> ReqCtx {
    CTX.try_with(|c| c.clone()).unwrap_or_default()
}

fn mtime_nanos(path: &std::path::Path) -> u128 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

pub fn build_env(shared: Arc<EnvShared>) -> Environment<'static> {
    let mut env = Environment::new();
    // 自己读模板而不用 path_loader：仓库里的模板是 CRLF（Windows checkout），
    // Jinja2 读文件时按 universal newlines 统一成 \n，minijinja 的 path_loader
    // 原样保留 \r\n，渲染出来的页面每一行都多一个 \r（和 Flask 版逐字节比对时暴露）。
    // 顺便保持「同一进程内模板文件改了就生效」的语义。
    let tpl_dir = shared.templates_dir.clone();
    env.set_loader(move |name: &str| -> Result<Option<String>, minijinja::Error> {
        let path = tpl_dir.join(name);
        match std::fs::read(&path) {
            Ok(bytes) => {
                let text = String::from_utf8_lossy(&bytes).into_owned();
                Ok(Some(text.replace("\r\n", "\n").replace('\r', "\n")))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(minijinja::Error::new(
                minijinja::ErrorKind::InvalidOperation,
                format!("读取模板失败 {}: {e}", path.display()),
            )),
        }
    });

    // Jinja2 里 dict.get(key, default) 是常用写法（uploads.html 就在用），
    // minijinja 的 map 没有 get 方法，这里补一个，模板就不用改。
    env.set_unknown_method_callback(|_state, value, method, args| {
        if method == "get" && !args.is_empty() {
            let found = value.get_item(&args[0])?;
            if !found.is_undefined() && !found.is_none() {
                return Ok(found);
            }
            return Ok(args.get(1).cloned().unwrap_or(Value::UNDEFINED));
        }
        // 模板里还有 s.split(',') 这种 Python 字符串方法
        if method == "split" {
            if let Some(text) = value.as_str() {
                let sep = args
                    .first()
                    .and_then(|v| v.as_str().map(|s| s.to_string()))
                    .unwrap_or_else(|| " ".to_string());
                let parts: Vec<Value> = if sep.is_empty() {
                    text.split_whitespace().map(Value::from).collect()
                } else {
                    text.split(sep.as_str()).map(Value::from).collect()
                };
                return Ok(Value::from(parts));
            }
        }
        Err(minijinja::Error::from(minijinja::ErrorKind::UnknownMethod))
    });

    // ---- 过滤器：Markdown 渲染结果都是「已净化 HTML」，必须标 safe ----
    env.add_filter("md", |v: String| {
        Value::from_safe_string(crate::md::render(&v, &MdCtx::default()))
    });
    env.add_filter("md_comment", |v: String| {
        Value::from_safe_string(crate::md::render_comment(&v))
    });
    env.add_filter("md_title", |v: String| {
        Value::from_safe_string(crate::md::title_html(&v))
    });
    env.add_filter("md_title_text", |v: String| crate::md::title_text(&v));
    // Jinja 的 urlencode：百分号编码，空格变 '+'
    env.add_filter("urlencode", |v: Value| {
        let s = v.to_string();
        let enc = percent_encoding::utf8_percent_encode(&s, percent_encoding::NON_ALPHANUMERIC)
            .to_string();
        enc.replace("%20", "+")
    });

    // ---- 全局函数 ----
    env.add_function("csrf_token", || ctx().csrf);
    env.add_function("csp_nonce", || ctx().nonce);

    // 注意：asset_v 在模板里是**当变量**用的（{{ asset_v }}，不是 asset_v()），
    // 所以它必须由 AppState::render 塞进上下文，不能注册成函数——
    // 注册成函数的话 minijinja 会把它渲染成函数名（曾出现过
    // 「?v=petal_blog::state::build_env::{{closure}}」这种 URL）。

    let sh = shared.clone();
    env.add_function("theme_css", move || -> Value {
        if !sh.theme_from_bg {
            return Value::from_safe_string(String::new());
        }
        let mt = mtime_nanos(&sh.bg_path);
        {
            let lock = sh.caches.theme.lock();
            if lock.0 == mt && !lock.1.is_empty() {
                return Value::from_safe_string(lock.1.clone());
            }
        }
        let css = crate::theme::css(&sh.bg_path);
        let mut lock = sh.caches.theme.lock();
        lock.0 = mt;
        lock.1 = css.clone();
        Value::from_safe_string(css)
    });

    let sh = shared.clone();
    env.add_function("post_icons", move || -> Vec<String> {
        sh.caches.icons.all_names(&sh.static_dir)
    });

    let sh = shared.clone();
    env.add_function("post_icon", move |post: Value| -> String {
        let icon = post
            .get_attr("icon")
            .ok()
            .and_then(|v| v.as_str().map(|s| s.to_string()))
            .unwrap_or_default();
        sh.caches.icons.post_icon(&sh.static_dir, &icon)
    });

    env.add_function("post_icon_ref", {
        let sh = shared.clone();
        move |name: Value| -> String {
            let name = name.as_str().map(|s| s.to_string()).unwrap_or_default();
            sh.caches.icons.post_icon_ref(&sh.static_dir, &name)
        }
    });

    let sh = shared.clone();
    env.add_function("post_icon_sprites", move |posts: Value| -> Value {
        let mut icons: Vec<String> = Vec::new();
        if let Ok(iter) = posts.try_iter() {
            for p in iter {
                let icon = p
                    .get_attr("icon")
                    .ok()
                    .and_then(|v| v.as_str().map(|s| s.to_string()))
                    .unwrap_or_default();
                icons.push(icon);
            }
        }
        Value::from_safe_string(sh.caches.icons.sprites(&sh.static_dir, &icons))
    });

    env.add_function("flag_list", |csv: Value| -> Value {
        let text = csv.as_str().map(|s| s.to_string()).unwrap_or_default();
        Value::from_serialize(util::flag_list(&text))
    });

    env.add_function("input_dt", |v: Value| -> String {
        util::input_dt(v.as_str())
    });

    env.add_function("fmt_size", |v: Value| -> String {
        util::fmt_size(v.as_i64().unwrap_or(0))
    });

    env.add_global(
        "FLAGS",
        Value::from_serialize(
            util::FLAGS
                .iter()
                .map(|(k, l)| vec![(*k).to_string(), (*l).to_string()])
                .collect::<Vec<_>>(),
        ),
    );
    env.add_global("MAX_TAGS", Value::from(util::MAX_TAGS));
    env.add_global("MAX_TAG_LEN", Value::from(util::MAX_TAG_LEN));

    env
}

pub fn make_state(cfg: Arc<Config>, db: Db, admin: bool) -> AppState {
    let caches = Arc::new(Caches {
        icons: IconCache::new(),
        theme: Mutex::new((0, String::new())),
        asset: Mutex::new((0, String::new())),
    });
    let shared = Arc::new(EnvShared {
        static_dir: cfg.static_dir(),
        templates_dir: cfg.templates_dir(),
        theme_from_bg: cfg.theme_from_bg,
        bg_path: cfg.bg_path(),
        caches: caches.clone(),
    });
    let env = build_env(shared);
    AppState {
        db,
        cfg,
        admin,
        caches,
        rates: Arc::new(util::RateLimiter::new()),
        env,
        http: reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(4))
            .build()
            .unwrap_or_default(),
    }
}

impl AppState {
    pub fn static_dir(&self) -> PathBuf {
        self.cfg.static_dir()
    }

    pub fn theme_css_now(&self) -> String {
        if !self.cfg.theme_from_bg {
            return String::new();
        }
        crate::theme::css(&self.cfg.bg_path())
    }

    pub fn is_owner(&self) -> bool {
        self.admin
    }

    pub fn site(&self, conn: &rusqlite::Connection) -> util::Site {
        util::load_cfg(conn, util::avatar_url(&self.cfg.avatar_path()))
    }

    /// static/ 下 css/js 的最新 mtime，模板里的 ?v=… 用它破缓存。
    pub fn asset_v(&self) -> String {
        // 每次渲染现算：asset_v 内部只 stat css/js 目录，代价很低，
        // 换来的是「改完 css 刷新就生效」的 Flask 语义（别退回一次性缓存）。
        util::asset_v(&self.cfg.static_dir())
    }

    pub fn render(&self, name: &str, ctx: serde_json::Value) -> Response {
        let mut obj = match ctx {
            serde_json::Value::Object(m) => m,
            _ => serde_json::Map::new(),
        };
        obj.insert("asset_v".into(), json!(self.asset_v()));
        {
            let conn = self.db.lock();
            obj.insert(
                "site".into(),
                serde_json::to_value(self.site(&conn)).unwrap_or(serde_json::Value::Null),
            );
            obj.insert("is_owner".into(), json!(self.admin));
            obj.insert(
                "all_tags".into(),
                serde_json::to_value(util::all_tags(&conn)).unwrap_or(serde_json::Value::Null),
            );
            obj.insert(
                "stats".into(),
                serde_json::to_value(util::Stats {
                    articles: conn
                        .query_row("SELECT COUNT(*) FROM articles WHERE status='published'", [], |r| r.get::<_, i64>(0))
                        .unwrap_or(0),
                    comments: conn
                        .query_row("SELECT COUNT(*) FROM comments", [], |r| r.get::<_, i64>(0))
                        .unwrap_or(0),
                    views: conn
                        .query_row(
                            "SELECT COALESCE(SUM(views),0) FROM articles WHERE status='published'",
                            [],
                            |r| r.get::<_, i64>(0),
                        )
                        .unwrap_or(0),
                })
                .unwrap_or(serde_json::Value::Null),
            );
        }
        match self.render_inner(name, &obj) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("[render] {name}: {e}");
                (StatusCode::INTERNAL_SERVER_ERROR, "服务器错误").into_response()
            }
        }
    }

    fn render_inner(
        &self,
        name: &str,
        obj: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<Response, minijinja::Error> {
        let tpl: Template = self.env.get_template(name)?;
        let html = tpl.render(serde_json::Value::Object(obj.clone()))?;
        // minijinja 的转义比 Jinja2 / MarkupSafe 多转一个 '/'（会变成 &#x2f;），
        // 这会让 href / src / 正文里的斜杠变形。实体在这里还原，语义完全等价，
        // 也让 Rust 版和 Flask 版的 HTML 逐字节可比。
        let html = html.replace("&#x2f;", "/");
        let mut resp = (StatusCode::OK, html).into_response();
        resp.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/html; charset=utf-8"),
        );
        Ok(resp)
    }

    /// 错误页：status + 文案，走统一 error.html。
    pub fn err(&self, status: u16, msg: &str) -> AppError {
        AppError::new(self, status, msg)
    }
}

/// 带着「已经渲染好的响应」的错误，避免 IntoResponse 再去摸 AppState。
pub struct AppError {
    pub response: Response,
}

impl AppError {
    pub fn new(state: &AppState, status: u16, msg: &str) -> AppError {
        let code = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let resp = state.render(
            "error.html",
            json!({ "code": status, "msg": msg }),
        );
        let mut resp = resp;
        *resp.status_mut() = code;
        AppError { response: resp }
    }

    pub fn json(status: u16, body: serde_json::Value) -> AppError {
        let code = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        AppError { response: (code, axum::Json(body)).into_response() }
    }

    pub fn raw(response: Response) -> AppError {
        AppError { response }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        self.response
    }
}

pub fn redirect(to: &str) -> Response {
    let mut resp = StatusCode::FOUND.into_response();
    if let Ok(v) = HeaderValue::from_str(to) {
        resp.headers_mut().insert(header::LOCATION, v);
    }
    resp
}

/// 只允许站内相对路径的跳转（阻断开放重定向）。
pub fn redirect_safe(to: &str) -> Response {
    redirect(&util::safe_next(to))
}

pub fn is_https(headers: &HeaderMap, trust_proxy: bool) -> bool {
    if trust_proxy {
        if let Some(v) = headers.get("x-forwarded-proto").and_then(|v| v.to_str().ok()) {
            return v.trim().eq_ignore_ascii_case("https");
        }
    }
    false
}

pub fn no_store(resp: &mut Response) {
    resp.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, private"),
    );
}

pub fn current_session_id(sess: &Session) -> String {
    sess.data.sid.clone()
}

pub fn outline_json(items: &[OutlineItem]) -> serde_json::Value {
    serde_json::to_value(items).unwrap_or(serde_json::Value::Null)
}
