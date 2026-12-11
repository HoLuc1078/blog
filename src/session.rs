//! 签名会话 cookie、评论者昵称 cookie、:::charge 解锁 cookie。
//!
//! Flask 的会话是「签名不加密」的 Cookie，这里保持一致：payload 是 base64url(JSON)，
//! 后面接 HMAC-SHA256 前 16 字节的 hex。改一个字节签名就对不上，整份会话作废。

use axum::http::HeaderMap;
use base64::Engine;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::time::{SystemTime, UNIX_EPOCH};

pub const SESSION_COOKIE: &str = "pb_sess";
pub const NAME_COOKIE: &str = "petal_name";
pub const CHARGE_COOKIE: &str = "petal_unlock";
const SESSION_MAX_AGE: i64 = 30 * 24 * 3600;
const NAME_MAX_AGE: i64 = 30 * 24 * 3600;
const CHARGE_MAX_AGE: i64 = 400 * 24 * 3600;

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct SessionData {
    #[serde(default)]
    pub csrf: String,
    #[serde(default)]
    pub sid: String,
    #[serde(default)]
    pub last_cmt: i64,
}

pub struct Session {
    pub data: SessionData,
}

fn b64() -> base64::engine::general_purpose::GeneralPurpose {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
}

fn sign(secret: &[u8], payload: &[u8]) -> String {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(secret).expect("hmac key");
    mac.update(payload);
    let bytes = mac.finalize().into_bytes();
    bytes[..16].iter().map(|b| format!("{b:02x}")).collect()
}

impl Session {
    pub fn new() -> Session {
        Session {
            data: SessionData {
                csrf: crate::util::random_hex(16),
                sid: crate::util::random_hex(8),
                last_cmt: 0,
            },
        }
    }

    /// 从 Cookie 恢复；签名不对 / 解析失败都当作新会话（不报错，直接换一份）。
    pub fn load(secret: &[u8], headers: &HeaderMap) -> Session {
        let raw = match cookie_value(headers, SESSION_COOKIE) {
            Some(v) => v,
            None => return Session::new(),
        };
        let (body, sig) = match raw.rsplit_once('.') {
            Some(x) => x,
            None => return Session::new(),
        };
        if sign(secret, body.as_bytes()) != sig {
            return Session::new();
        }
        let decoded = match b64().decode(body.as_bytes()) {
            Ok(v) => v,
            Err(_) => return Session::new(),
        };
        let mut data: SessionData = match serde_json::from_slice(&decoded) {
            Ok(v) => v,
            Err(_) => return Session::new(),
        };
        if data.csrf.is_empty() {
            data.csrf = crate::util::random_hex(16);
        }
        if data.sid.is_empty() {
            data.sid = crate::util::random_hex(8);
        }
        Session { data }
    }

    pub fn encode(&self, secret: &[u8]) -> String {
        let json = serde_json::to_vec(&self.data).unwrap_or_default();
        let body = b64().encode(&json);
        let sig = sign(secret, body.as_bytes());
        format!("{body}.{sig}")
    }
}

pub fn cookie_value(headers: &HeaderMap, name: &str) -> Option<String> {
    let raw = headers.get("cookie")?.to_str().ok()?;
    for part in raw.split(';') {
        let part = part.trim();
        if let Some((k, v)) = part.split_once('=') {
            if k.trim() == name {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

pub fn cookie_pct_value(headers: &HeaderMap, name: &str) -> Option<String> {
    let v = cookie_value(headers, name)?;
    Some(
        percent_encoding::percent_decode_str(&v)
            .decode_utf8_lossy()
            .to_string(),
    )
}

pub fn now_epoch() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// 拼一行 Set-Cookie。
pub fn set_cookie_line(name: &str, value: &str, max_age: i64, http_only: bool, secure: bool) -> String {
    let mut out = format!(
        "{name}={value}; Path=/; Max-Age={max_age}; SameSite=Lax"
    );
    if http_only {
        out.push_str("; HttpOnly");
    }
    if secure {
        out.push_str("; Secure");
    }
    out
}

pub fn session_cookie(encoded: &str, secure: bool) -> String {
    set_cookie_line(SESSION_COOKIE, encoded, SESSION_MAX_AGE, true, secure)
}

pub fn name_cookie(name: &str, secure: bool) -> String {
    let quoted: String = percent_encoding::utf8_percent_encode(name, percent_encoding::NON_ALPHANUMERIC).to_string();
    set_cookie_line(NAME_COOKIE, &quoted, NAME_MAX_AGE, false, secure)
}

// ------------------------------------------------------------ :::charge
fn charge_sig(secret: &[u8], aid: i64, cid: i64) -> String {
    sign(secret, format!("charge:{aid}:{cid}").as_bytes())[..16].to_string()
}

/// 解析 unlock cookie，丢掉签名不符的项。
pub fn charge_entries(headers: &HeaderMap, secret: &[u8]) -> Vec<(i64, i64)> {
    let raw = match cookie_value(headers, CHARGE_COOKIE) {
        Some(v) => v,
        None => return Vec::new(),
    };
    let mut out = Vec::new();
    for item in raw.split(',') {
        let mut parts = item.split(':');
        let (aid, cid, sig) = match (parts.next(), parts.next(), parts.next()) {
            (Some(a), Some(c), Some(s)) => (a, c, s),
            _ => continue,
        };
        let (Ok(aid), Ok(cid)) = (aid.trim().parse::<i64>(), cid.trim().parse::<i64>()) else {
            continue;
        };
        if charge_sig(secret, aid, cid) == sig.trim() {
            out.push((aid, cid));
        }
    }
    out
}

pub fn charge_unlocked(headers: &HeaderMap, secret: &[u8], aid: i64) -> bool {
    charge_entries(headers, secret).iter().any(|(a, _)| *a == aid)
}

/// 评论成功后追加一条解锁凭证（同一篇文章只留最新一条）。
pub fn grant_charge(headers: &HeaderMap, secret: &[u8], aid: i64, cid: i64, secure: bool) -> String {
    let mut entries: Vec<(i64, i64)> = charge_entries(headers, secret)
        .into_iter()
        .filter(|(a, _)| *a != aid)
        .collect();
    entries.push((aid, cid));
    if entries.len() > 20 {
        let cut = entries.len() - 20;
        entries.drain(..cut);
    }
    let value = entries
        .iter()
        .map(|(a, c)| format!("{a}:{c}:{}", charge_sig(secret, *a, *c)))
        .collect::<Vec<_>>()
        .join(",");
    set_cookie_line(CHARGE_COOKIE, &value, CHARGE_MAX_AGE, true, secure)
}
