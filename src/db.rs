//! SQLite：建表、补列、连接池（单连接 + Mutex，个人博客够用）。

use rusqlite::Connection;
use std::path::Path;
use std::sync::Arc;

/// 全站共用一个连接：SQLite 写锁本来就是串行的，多开连接只会多出 BUSY。
pub type Db = Arc<parking_lot::Mutex<Connection>>;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS articles (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    title       TEXT NOT NULL,
    summary     TEXT NOT NULL DEFAULT '',
    content_md  TEXT NOT NULL DEFAULT '',
    tags        TEXT NOT NULL DEFAULT '',
    pin         INTEGER NOT NULL DEFAULT 0,
    status      TEXT NOT NULL DEFAULT 'published',
    flags       TEXT NOT NULL DEFAULT '',
    icon        TEXT NOT NULL DEFAULT '',
    problem_url TEXT NOT NULL DEFAULT '',
    views       INTEGER NOT NULL DEFAULT 0,
    created_at  TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at  TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE TABLE IF NOT EXISTS comments (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    article_id  INTEGER NOT NULL REFERENCES articles(id) ON DELETE CASCADE,
    parent_id   INTEGER NOT NULL DEFAULT 0,
    author_name TEXT NOT NULL DEFAULT '',
    ip          TEXT NOT NULL DEFAULT '',
    ip_geo      TEXT NOT NULL DEFAULT '',
    content     TEXT NOT NULL,
    created_at  TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_articles_created ON articles(created_at DESC);
CREATE INDEX IF NOT EXISTS idx_comments_article ON comments(article_id);
CREATE TABLE IF NOT EXISTS uploads (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    rel         TEXT NOT NULL UNIQUE,
    name        TEXT NOT NULL DEFAULT '',
    ext         TEXT NOT NULL DEFAULT '',
    kind        TEXT NOT NULL DEFAULT 'file',
    size        INTEGER NOT NULL DEFAULT 0,
    created_at  TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_uploads_created ON uploads(created_at DESC);
CREATE TABLE IF NOT EXISTS upload_parts (
    id          TEXT PRIMARY KEY,
    name        TEXT NOT NULL DEFAULT '',
    ext         TEXT NOT NULL DEFAULT '',
    kind        TEXT NOT NULL DEFAULT '',
    size        INTEGER NOT NULL DEFAULT 0,
    total       INTEGER NOT NULL DEFAULT 0,
    received    INTEGER NOT NULL DEFAULT 0,
    created_at  TEXT NOT NULL DEFAULT (datetime('now')),
    updated_at  TEXT NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_upload_parts_updated ON upload_parts(updated_at);
CREATE TABLE IF NOT EXISTS captchas (
    token       TEXT PRIMARY KEY,
    code        TEXT NOT NULL,
    tries       INTEGER NOT NULL DEFAULT 0,
    created_at  REAL NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_captchas_created ON captchas(created_at);
CREATE TABLE IF NOT EXISTS site_cfg (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL DEFAULT ''
);
"#;

pub fn open(path: &Path) -> rusqlite::Result<Db> {
    let conn = Connection::open(path)?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    init(&conn)?;
    Ok(Arc::new(parking_lot::Mutex::new(conn)))
}

/// 建表（幂等）+ 给老库补列。CREATE TABLE IF NOT EXISTS 不会加列，所以单独 ALTER。
fn init(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(SCHEMA)?;
    add_column_if_missing(conn, "upload_parts", "kind", "TEXT NOT NULL DEFAULT ''")?;
    add_column_if_missing(conn, "articles", "problem_url", "TEXT NOT NULL DEFAULT ''")?;
    add_column_if_missing(conn, "comments", "ip_geo", "TEXT NOT NULL DEFAULT ''")?;
    Ok(())
}

fn add_column_if_missing(
    conn: &Connection,
    table: &str,
    column: &str,
    decl: &str,
) -> rusqlite::Result<()> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let cols: Vec<String> = stmt
        .query_map([], |r| r.get::<_, String>(1))?
        .filter_map(|r| r.ok())
        .collect();
    if !cols.is_empty() && !cols.iter().any(|c| c == column) {
        conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {column} {decl}"))?;
    }
    Ok(())
}
