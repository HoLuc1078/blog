//! 自测工具：从 stdin 读 Markdown，按参数渲染到 stdout。
//!
//! 用法：
//!   echo "# hi" | mdtest
//!   mdtest --charge 1 < a.md
//!   mdtest --comment < a.md          # render_comment（strict）
//!   mdtest --title < title.txt
//!   mdtest --title-text < title.txt
//!   mdtest --excerpt 150 < a.md
//!   mdtest --outline < rendered.html
//!   mdtest --batch < cases.json      # 批量对照，输出 JSON
//!
//! --batch 输入形如 {"名字": {"src": "...", "mode": "render|comment|title|title_text|excerpt",
//!                            "charge": false, "limit": 150}}

#[path = "../src/md.rs"]
mod md;

use std::io::Read;
use std::process::exit;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut charge = false;
    let mut mode = "render".to_string();
    let mut limit = 150usize;
    let mut batch = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--charge" => {
                if i + 1 < args.len() {
                    charge = args[i + 1] != "0";
                    i += 1;
                }
            }
            "--comment" | "--strict" => mode = "comment".to_string(),
            "--title" => mode = "title".to_string(),
            "--title-text" => mode = "title_text".to_string(),
            "--outline" => mode = "outline".to_string(),
            "--excerpt" => {
                mode = "excerpt".to_string();
                if i + 1 < args.len() {
                    if let Ok(n) = args[i + 1].parse::<usize>() {
                        limit = n;
                    }
                    i += 1;
                }
            }
            "--batch" => batch = true,
            _ => {}
        }
        i += 1;
    }

    let mut input = String::new();
    if std::io::stdin().read_to_string(&mut input).is_err() {
        exit(1);
    }

    if batch {
        let value: serde_json::Value = match serde_json::from_str(&input) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("bad json: {}", e);
                exit(1);
            }
        };
        let mut out = serde_json::Map::new();
        if let Some(obj) = value.as_object() {
            for (name, spec) in obj {
                let src = spec.get("src").and_then(|v| v.as_str()).unwrap_or("");
                let mode = spec.get("mode").and_then(|v| v.as_str()).unwrap_or("render");
                let charge = spec.get("charge").and_then(|v| v.as_bool()).unwrap_or(false);
                let limit = spec.get("limit").and_then(|v| v.as_u64()).unwrap_or(150) as usize;
                let ctx = md::MdCtx { charge };
                let result = match mode {
                    "comment" => md::render_comment(src),
                    "title" => md::title_html(src),
                    "title_text" => md::title_text(src),
                    "excerpt" => md::plain_excerpt(src, limit),
                    "outline" => {
                        let items = md::outline(&md::render(src, &ctx));
                        serde_json::to_string(&items).unwrap_or_default()
                    }
                    _ => md::render(src, &ctx),
                };
                out.insert(name.clone(), serde_json::Value::String(result));
            }
        }
        match serde_json::to_string(&serde_json::Value::Object(out)) {
            Ok(s) => println!("{}", s),
            Err(e) => {
                eprintln!("encode: {}", e);
                exit(1);
            }
        }
        return;
    }

    let ctx = md::MdCtx { charge };
    let out = match mode.as_str() {
        "comment" => md::render_comment(&input),
        "title" => md::title_html(&input),
        "title_text" => md::title_text(&input),
        "excerpt" => md::plain_excerpt(&input, limit),
        "outline" => {
            let items = md::outline(&md::render(&input, &ctx));
            serde_json::to_string(&items).unwrap_or_default()
        }
        _ => md::render(&input, &ctx),
    };
    print!("{}", out);
}
