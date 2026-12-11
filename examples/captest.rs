//! 临时自测：生成 N 张验证码 PNG 到 _captcha/ 目录，用来肉眼检查可读性。
#[path = "../src/captcha.rs"]
mod captcha;

use rusqlite::Connection;

fn main() {
    let n: usize = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(4);
    let conn = Connection::open_in_memory().expect("内存库");
    conn.execute_batch(
        "CREATE TABLE captchas (token TEXT PRIMARY KEY, code TEXT, tries INTEGER, created_at INTEGER);",
    )
    .expect("建表");
    let dir = std::path::Path::new("_captcha");
    std::fs::create_dir_all(dir).expect("建目录");
    for i in 0..n {
        let token = captcha::issue(&conn).expect("发码");
        let code: String = conn
            .query_row(
                "SELECT code FROM captchas WHERE token = ?1",
                rusqlite::params![&token],
                |r| r.get(0),
            )
            .expect("取答案");
        let png = captcha::png(&conn, &token).expect("画图");
        let f = dir.join(format!("{:02}-{}.png", i, code));
        std::fs::write(&f, png).expect("写文件");
        println!("{}", f.display());
    }
}
