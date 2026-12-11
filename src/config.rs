//! 进程配置：路径、端口、密钥、调试开关。
//!
//! 与 Flask 版的环境变量保持一致（PORT / SECRET_KEY / DEBUG / TRUST_PROXY /
//! PROXY_HOPS / THEME_FROM_BG），另外新增 ADMIN_PORT（管理端端口，默认 57773）。

use std::fs;
use std::path::{Path, PathBuf};

pub struct Config {
    pub base: PathBuf,
    pub db_path: PathBuf,
    pub secret: Vec<u8>,
    pub port: u16,
    pub admin_port: u16,
    pub host: String,
    pub admin_host: String,
    pub debug: bool,
    pub trust_proxy: bool,
    pub hops: usize,
    pub theme_from_bg: bool,
}

fn env_str(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|v| !v.trim().is_empty())
}

fn env_flag(key: &str) -> bool {
    match env_str(key) {
        Some(v) => !matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "no" | "off"
        ),
        None => false,
    }
}

fn env_u16(key: &str, default: u16) -> u16 {
    env_str(key)
        .and_then(|v| v.trim().parse::<u16>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(default)
}

impl Config {
    pub fn load() -> Config {
        let base = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let db_path = env_str("DB_PATH")
            .map(PathBuf::from)
            .unwrap_or_else(|| base.join("blog.db"));
        Config {
            secret: load_secret(&base),
            db_path,
            port: env_u16("PORT", 8848),
            admin_port: env_u16("ADMIN_PORT", 57773),
            host: env_str("HOST").unwrap_or_else(|| "0.0.0.0".into()),
            admin_host: env_str("ADMIN_HOST").unwrap_or_else(|| "0.0.0.0".into()),
            debug: env_flag("DEBUG"),
            trust_proxy: env_flag("TRUST_PROXY"),
            hops: env_str("PROXY_HOPS")
                .and_then(|v| v.trim().parse::<usize>().ok())
                .unwrap_or(1)
                .max(1),
            theme_from_bg: env_flag("THEME_FROM_BG"),
            base,
        }
    }

    pub fn static_dir(&self) -> PathBuf {
        self.base.join("static")
    }

    pub fn templates_dir(&self) -> PathBuf {
        self.base.join("templates")
    }

    pub fn upload_root(&self) -> PathBuf {
        self.base.join("uploads")
    }

    pub fn upload_parts(&self) -> PathBuf {
        self.upload_root().join(".parts")
    }

    pub fn bg_path(&self) -> PathBuf {
        self.static_dir().join("bg.jpg")
    }

    pub fn avatar_path(&self) -> PathBuf {
        self.static_dir().join("avatar.png")
    }
}

/// 会话签名密钥：优先 SECRET_KEY 环境变量，其次仓库根目录的 .secret_key，
/// 都没有就生成一个写回去（和 Flask 版行为一致，重启不会把所有人踢下线）。
fn load_secret(base: &Path) -> Vec<u8> {
    if let Some(v) = env_str("SECRET_KEY") {
        return v.into_bytes();
    }
    let path = base.join(".secret_key");
    if let Ok(text) = fs::read_to_string(&path) {
        let text = text.trim().to_string();
        if !text.is_empty() {
            return text.into_bytes();
        }
    }
    let secret = crate::util::random_hex(32);
    let _ = fs::write(&path, &secret);
    secret.into_bytes()
}
