//! 樱羽小筑 · Petal Blog —— Rust 后端。
//!
//! 同一份代码起两个监听：
//! - 公网端口（默认 8848）：只有游客能看的东西，站长入口一个都没有；
//! - 管理端口（默认 57773）：整站 + 写文章 / 草稿箱 / 管理 / 文件 / 站点设置，**免口令**。
//!
//! 两个监听共用同一个 SQLite 连接与同一份模板环境，前端模板一字未改，
//! 靠 is_owner（= 当前监听是不是管理端口）决定顶栏那些入口出不出现。

mod actions;
mod api;
mod captcha;
mod comments;
mod config;
mod db;
mod geo;
mod md;
mod pages;
mod session;
mod state;
mod theme;
mod upload;
mod util;
mod web;

use axum::extract::connect_info::IntoMakeServiceWithConnectInfo;
use std::sync::Arc;
use tokio::net::TcpListener;

fn main() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    rt.block_on(async_main())
}

async fn async_main() {
    // 只做参数识别：--version / -V 打印版本就退出，不碰数据库、不占端口。
    // update.sh 之类脚本用它确认二进制能跑（否则会被当成正常启动，去抢 8848）。
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--version" | "-V" | "-v" => {
                println!("petal-blog {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            "--help" | "-h" => {
                println!("petal-blog {}", env!("CARGO_PKG_VERSION"));
                println!("用法：petal-blog        （用环境变量配置，见 README）");
                println!("      petal-blog --version");
                return;
            }
            other => {
                eprintln!("未知参数：{other}（试试 --help）");
                std::process::exit(2);
            }
        }
    }

    let cfg = Arc::new(config::Config::load());
    let db = match db::open(&cfg.db_path) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("打不开数据库 {}：{e}", cfg.db_path.display());
            std::process::exit(1);
        }
    };
    // 启动时清掉几天前没拼完的残片
    crate::upload::gc_parts(&cfg, &db);

    let public = web::router(state::make_state(cfg.clone(), db.clone(), false));
    let admin = web::router(state::make_state(cfg.clone(), db.clone(), true));

    let pub_addr = format!("{}:{}", cfg.host, cfg.port);
    let adm_addr = format!("{}:{}", cfg.admin_host, cfg.admin_port);

    let l1 = match TcpListener::bind(&pub_addr).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("监听 {pub_addr} 失败：{e}");
            std::process::exit(1);
        }
    };
    let l2 = match TcpListener::bind(&adm_addr).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("监听 {adm_addr} 失败：{e}");
            std::process::exit(1);
        }
    };

    println!(
        "Petal Blog: http://{pub_addr}  (public)  http://{adm_addr}  (admin, debug={})",
        if cfg.debug { "on" } else { "off" }
    );

    let serve_public: IntoMakeServiceWithConnectInfo<_, std::net::SocketAddr> =
        public.into_make_service_with_connect_info();
    let serve_admin: IntoMakeServiceWithConnectInfo<_, std::net::SocketAddr> =
        admin.into_make_service_with_connect_info();
    let a = axum::serve(l1, serve_public);
    let b = axum::serve(l2, serve_admin);
    if let Err(e) = tokio::try_join!(a, b) {
        eprintln!("服务退出：{e}");
    }
}
