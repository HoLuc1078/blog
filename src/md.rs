//! Markdown + LaTeX 渲染管线（对齐 md_math.py）。
//!
//! 管线顺序（与 Python 版一致）：
//! 1. 删除输入里的 U+E000..U+E009（内部占位符，防止属性注入）
//! 2. _split_containers：::: 容器 / :: 叶子指令（递归渲染，token 存 U+E004/E005）
//! 3. protect：行内代码 -> 数学 -> 媒体卡片 -> 删除线 / 洛谷题号 / 裸 URL
//! 4. 手写块级 Markdown 解析（标题 / 围栏 / 段落 / 引用 / 列表 / 表格 / 定义列表 / 脚注 / 原始 HTML）
//! 5. 任务列表、表格 ^/< 合并与 colgroup、cute-table、代码块行号
//! 6. sanitize 白名单
//! 7. 回填 token（先行内 store，再容器 hstore）
//! 8. 仅最外层补标题锚点

use regex::Regex;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

#[derive(Default, Clone, Copy)]
pub struct MdCtx {
    pub charge: bool,
}

#[derive(Serialize, Clone, Debug)]
pub struct OutlineItem {
    pub level: u8,
    pub id: String,
    pub text: String,
}

const M_BEGIN: char = '\u{E000}';
const M_END: char = '\u{E001}';
const C_BEGIN: char = '\u{E002}';
const C_END: char = '\u{E003}';
const H_BEGIN: char = '\u{E004}';
const H_END: char = '\u{E005}';
const K_BEGIN: char = '\u{E006}';
const K_END: char = '\u{E007}';
const V_BEGIN: char = '\u{E008}';
const V_END: char = '\u{E009}';

fn rx<'a>(cell: &'a OnceLock<Regex>, pat: &str) -> &'a Regex {
    cell.get_or_init(|| Regex::new(pat).unwrap_or_else(|_| Regex::new("$^").unwrap()))
}

// ----------------------------------------------------------------------
// 基础工具
// ----------------------------------------------------------------------
fn esc_text(v: &str) -> String {
    v.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn esc_attr(v: &str) -> String {
    v.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
}

fn backslash_run(text: &[char], pos: usize) -> usize {
    let mut n = 0;
    let mut k = pos;
    while k > 0 && text[k - 1] == '\\' {
        n += 1;
        k -= 1;
    }
    n
}

fn is_escaped(text: &[char], pos: usize) -> bool {
    backslash_run(text, pos) % 2 == 1
}

fn strip_token_chars(s: &str) -> String {
    s.chars()
        .filter(|c| !(('\u{E000}'..='\u{E009}').contains(c)))
        .collect()
}

// ----------------------------------------------------------------------
// token 仓库
// ----------------------------------------------------------------------
struct TokenStore {
    seq: usize,
    /// (token, kind, raw)
    map: Vec<(String, String, String)>,
    /// cute-table：序号 -> (样式, 表标题)
    cute: Vec<(usize, String, String)>,
}

impl TokenStore {
    fn new() -> Self {
        TokenStore {
            seq: 0,
            map: Vec::new(),
            cute: Vec::new(),
        }
    }

    fn make(&mut self, kind: &str, raw: &str) -> String {
        let i = self.seq;
        self.seq += 1;
        let token = match kind {
            k if k.starts_with("m-") => format!("{}{}{}", M_BEGIN, i, M_END),
            "code" => format!("{}{}{}", C_BEGIN, i, C_END),
            "cute" => format!("{}{}{}", K_BEGIN, i, K_END),
            "media" => format!("{}{}{}", V_BEGIN, i, V_END),
            _ => format!("{}{}{}", H_BEGIN, i, H_END),
        };
        self.map
            .push((token.clone(), kind.to_string(), raw.to_string()));
        token
    }
}

// ----------------------------------------------------------------------
// 容器 / 叶子指令
// ----------------------------------------------------------------------
fn re_container_head() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, r"^[ \t]{0,3}(:{3,})[ \t]*([A-Za-z][\w\-]*)[ \t]*(.*)$")
}
fn re_container_close() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, r"^[ \t]{0,3}:{3,}[ \t]*$")
}
fn re_leaf_head() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, r"^[ \t]{0,3}::[ \t]*([A-Za-z][\w\-]*)(.*)$")
}
fn re_fence_line() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, "^[ \\t]{0,3}(\x60{3,}|~{3,})")
}
fn re_lines_spec() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, r"^[0-9][0-9,\-\s]*$")
}
fn re_attr_ok() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, r"^[A-Za-z_][\w\-]*$")
}
fn re_fence_info() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, "^([ \\t]{0,3})(\x60{3,}|~{3,})[ \\t]*(.*?)[ \\t]*$")
}

fn container_types(name: &str) -> Option<&'static str> {
    match name {
        "info" => Some("提示"),
        "success" => Some("成功"),
        "warning" => Some("警告"),
        "error" => Some("错误"),
        _ => None,
    }
}

fn parse_tail(tail: &str) -> (Option<String>, Option<String>, String) {
    let mut label: Option<String> = None;
    let mut attrs: Option<String> = None;
    let mut extra: Vec<String> = Vec::new();
    let mut rest = tail.trim().to_string();
    while !rest.is_empty() {
        if rest.starts_with('[') {
            match rest.find(']') {
                Some(end) => {
                    if label.is_none() {
                        label = Some(rest[1..end].to_string());
                    }
                    rest = rest[end + 1..].trim().to_string();
                }
                None => {
                    extra.push(rest.clone());
                    break;
                }
            }
        } else if rest.starts_with('{') {
            match rest.find('}') {
                Some(end) => {
                    if attrs.is_none() {
                        attrs = Some(rest[..end + 1].to_string());
                    }
                    rest = rest[end + 1..].trim().to_string();
                }
                None => {
                    extra.push(rest.clone());
                    break;
                }
            }
        } else {
            extra.push(rest.clone());
            break;
        }
    }
    (label, attrs, extra.join(" ").trim().to_string())
}

fn match_container(line: &str) -> Option<(String, Option<String>, Option<String>, String)> {
    let caps = re_container_head().captures(line)?;
    let name = caps.get(2).map(|m| m.as_str()).unwrap_or("").to_string();
    let tail = caps.get(3).map(|m| m.as_str()).unwrap_or("");
    let (label, attrs, extra) = parse_tail(tail);
    Some((name, label, attrs, extra))
}

fn match_leaf(line: &str) -> Option<(String, Option<String>, Option<String>, String)> {
    let caps = re_leaf_head().captures(line)?;
    let name = caps.get(1).map(|m| m.as_str()).unwrap_or("").to_string();
    let tail = caps.get(2).map(|m| m.as_str()).unwrap_or("");
    let (label, attrs, extra) = parse_tail(tail);
    Some((name, label, attrs, extra))
}

fn attr_flags(raw: Option<&str>) -> (HashSet<String>, Vec<String>) {
    let mut flags = HashSet::new();
    let mut toks: Vec<String> = Vec::new();
    let body = match raw {
        Some(r) if !r.trim().is_empty() => r.trim(),
        _ => return (flags, toks),
    };
    let body = if body.starts_with('{') && body.ends_with('}') && body.len() >= 2 {
        &body[1..body.len() - 1]
    } else {
        body
    };
    for t in Regex::new(r"[\s,]+")
        .map(|re| re.split(body).map(|s| s.trim().to_string()).collect::<Vec<_>>())
        .unwrap_or_default()
    {
        if t.is_empty() {
            continue;
        }
        let key = t.split('=').next().unwrap_or("").to_lowercase();
        flags.insert(key);
        toks.push(t);
    }
    (flags, toks)
}

/// start 指向容器开头行：返回 (结束行下标, 内部行)。
fn block_span(lines: &[&str], start: usize) -> (usize, Vec<String>) {
    let n = lines.len();
    let mut depth = 0usize;
    let mut inner: Vec<String> = Vec::new();
    let mut j = start + 1;
    let mut f_in = false;
    let mut fc = ' ';
    let mut fl = 0usize;
    while j < n {
        let line = lines[j];
        if !f_in {
            if let Some(_mf) = re_fence_line().find(line) {
                let whole = _mf.as_str();
                fc = whole.chars().next().unwrap_or(' ');
                fl = whole.chars().count();
                f_in = true;
                inner.push(line.to_string());
                j += 1;
                continue;
            }
            if match_container(line).is_some() {
                depth += 1;
                inner.push(line.to_string());
                j += 1;
                continue;
            }
            if re_container_close().is_match(line) {
                if depth == 0 {
                    return (j, inner);
                }
                depth -= 1;
                inner.push(line.to_string());
                j += 1;
                continue;
            }
            inner.push(line.to_string());
            j += 1;
        } else {
            inner.push(line.to_string());
            if let Some(_mf) = re_fence_line().find(line) {
                let seg = line.trim_start_matches([' ', '\t']);
                if let Some(first) = seg.chars().next() {
                    if first == fc && seg.trim_end_matches([' ', '\t']).chars().filter(|c| *c == fc).count() >= fl {
                        f_in = false;
                    }
                }
            }
            j += 1;
        }
    }
    (n, inner)
}

fn safe_name(name: &str) -> String {
    let s: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    if s.is_empty() {
        "box".to_string()
    } else {
        s
    }
}

fn details_html(name: &str, title: &str, inner: &str, opened: bool) -> String {
    let safe = safe_name(name);
    let open_attr = if opened { " open" } else { "" };
    format!(
        "<details class=\"md-block md-block-{}\"{}><summary class=\"md-block-head\"><span class=\"md-block-tag\">{}</span><span class=\"md-block-caret\">▾</span></summary><div class=\"md-block-body\">{}</div></details>",
        safe, open_attr, esc_text(title), inner
    )
}

fn plain_box_html(name: &str, title: &str, inner: &str) -> String {
    let safe = safe_name(name);
    format!(
        "<div class=\"md-block md-block-{}\"><div class=\"md-block-head\"><span class=\"md-block-tag\">{}</span><span class=\"md-block-caret\">▾</span></div><div class=\"md-block-body\">{}</div></div>",
        safe,
        title,
        inner
    )
}

const LOCK_SVG: &str = "<svg class=\"md-charge-lock\" viewBox=\"0 0 24 24\" aria-hidden=\"true\" focusable=\"false\"><path d=\"M7.5 10V7.4a4.5 4.5 0 0 1 9 0V10\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.9\" stroke-linecap=\"round\"/><rect x=\"4.6\" y=\"10\" width=\"14.8\" height=\"10.4\" rx=\"1.6\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"1.9\"/></svg>";

fn inline_md(text: &str, strict: bool, ctx: &MdCtx) -> String {
    if text.is_empty() {
        return String::new();
    }
    let html = render_depth(text, ctx, strict, false);
    let re = Regex::new(r"(?s)^<p>(.*)</p>\s*$").unwrap();
    match re.captures(&html) {
        Some(c) => c.get(1).map(|m| m.as_str()).unwrap_or("").to_string(),
        None => html,
    }
}

fn render_container(
    name: &str,
    label: Option<&str>,
    attrs_raw: Option<&str>,
    inner_lines: &[String],
    strict: bool,
    ctx: &MdCtx,
) -> String {
    let (flags, toks) = attr_flags(attrs_raw);
    let lname = name.to_lowercase();
    let inner_md = inner_lines.join("\n");

    if lname == "align" {
        let lower: Vec<String> = toks.iter().map(|t| t.to_lowercase()).collect();
        let mut direction = "";
        for d in ["center", "right", "left"] {
            if lower.iter().any(|t| t == d || t == &format!("align={}", d)) {
                direction = d;
                break;
            }
        }
        if direction.is_empty() {
            direction = "center";
        }
        let body = render_depth(&inner_md, ctx, strict, false);
        return format!("<div class=\"md-align md-align-{}\">{}</div>", direction, body);
    }

    if lname == "epigraph" {
        let body = render_depth(&inner_md, ctx, strict, false);
        let src = if let Some(l) = label {
            inline_md(l, strict, ctx)
        } else {
            String::new()
        };
        let tail = if !src.is_empty() {
            format!("<p class=\"md-epigraph-src\">{}</p>", src)
        } else {
            String::new()
        };
        let cls = if !src.is_empty() {
            "epigraph has-source"
        } else {
            "epigraph"
        };
        return format!("<div class=\"{}\">{}{}</div>", cls, body, tail);
    }

    if lname == "charge" && !strict {
        let title = if let Some(l) = label {
            inline_md(l, strict, ctx)
        } else {
            "评论后可见".to_string()
        };
        let head = format!(
            "<div class=\"md-charge-head\">{}<span class=\"md-charge-tag\">{}</span></div>",
            LOCK_SVG, title
        );
        if ctx.charge {
            return format!(
                "<div class=\"md-charge md-charge-open\">{}<div class=\"md-charge-body\">{}</div></div>",
                head,
                render_depth(&inner_md, ctx, strict, false)
            );
        }
        return format!(
            "<div class=\"md-charge md-charge-lock\">{}<div class=\"md-charge-tip\">本条内容需要在本页发表一条评论后才能查看</div><a class=\"md-charge-btn\" href=\"#comments\">去评论区解锁</a></div>",
            head
        );
    }

    if let Some(default_title) = container_types(&lname) {
        let title = if let Some(l) = label {
            inline_md(l, strict, ctx)
        } else {
            default_title.to_string()
        };
        return details_html(
            &lname,
            &title,
            &render_depth(&inner_md, ctx, strict, false),
            flags.contains("open"),
        );
    }

    let title = if let Some(l) = label {
        inline_md(l, strict, ctx)
    } else {
        esc_text(&name.to_uppercase())
    };
    plain_box_html(&lname, &title, &render_depth(&inner_md, ctx, strict, false))
}

fn split_containers(content: &str, store: &mut TokenStore, strict: bool, ctx: &MdCtx) -> String {
    let lines: Vec<&str> = content.split('\n').collect();
    let mut res: Vec<String> = Vec::new();
    let mut buf: Vec<String> = Vec::new();
    let mut i = 0usize;
    let n = lines.len();
    let mut in_fence = false;
    let mut fence_char = ' ';
    let mut fence_len = 0usize;
    while i < n {
        let line = lines[i];
        if in_fence {
            buf.push(line.to_string());
            if let Some(_mf) = re_fence_line().find(line) {
                let whole = _mf.as_str();
                let seg = line.trim_start_matches([' ', '\t']);
                if let Some(first) = seg.chars().next() {
                    if first == fence_char
                        && seg.trim_end_matches([' ', '\t']).chars().filter(|c| *c == fence_char).count() >= fence_len
                    {
                        in_fence = false;
                    }
                }
                let _ = whole;
            }
            i += 1;
            continue;
        }
        if let Some(_mf) = re_fence_line().find(line) {
            let whole = _mf.as_str();
            in_fence = true;
            fence_char = whole.chars().next().unwrap_or(' ');
            fence_len = whole.chars().count();
            buf.push(line.to_string());
            i += 1;
            continue;
        }
        if let Some((name, label, attrs, extra)) = match_container(line) {
            if !buf.is_empty() {
                res.append(&mut buf);
            }
            let (end, mut inner) = block_span(&lines, i);
            if !extra.is_empty() {
                inner.insert(0, extra);
            }
            let html = render_container(&name, label.as_deref(), attrs.as_deref(), &inner, strict, ctx);
            let token = store.make("html", &html);
            res.push(String::new());
            res.push(token);
            res.push(String::new());
            i = end + 1;
            continue;
        }
        if let Some((name, label, attrs, extra)) = match_leaf(line) {
            let lname = name.to_lowercase();
            if lname == "anti-ai" {
                if !buf.is_empty() {
                    res.append(&mut buf);
                }
                let text = [label.unwrap_or_default(), extra]
                    .iter()
                    .filter(|s| !s.is_empty())
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" ");
                let token = store.make("html", &format!("<p class=\"invisible\">{}</p>", esc_text(&text)));
                res.extend([String::new(), token, String::new()]);
                i += 1;
                continue;
            }
            if lname == "cute-table" {
                let (flags, _toks) = attr_flags(attrs.as_deref());
                let mut style = "tuack";
                for s in ["tuack", "three"] {
                    if flags.contains(s) {
                        style = s;
                        break;
                    }
                }
                if !buf.is_empty() {
                    res.append(&mut buf);
                }
                let token = store.make("cute", "");
                store.cute.push((store.seq - 1, style.to_string(), label.unwrap_or_default()));
                res.extend([String::new(), token, String::new()]);
                i += 1;
                continue;
            }
        }
        buf.push(line.to_string());
        i += 1;
    }
    if !buf.is_empty() {
        res.append(&mut buf);
    }
    res.join("\n")
}

// ----------------------------------------------------------------------
// 行内保护：行内代码 / 数学 / 媒体 / 删除线 / 洛谷题号 / 裸 URL
// ----------------------------------------------------------------------
fn re_fence_open() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, "^[ \\t]{0,3}(\\x60{3,}|~{3,})[ \\t]*(.*)$")
}
fn re_fence_close() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, "^[ \\t]{0,3}(\\x60{3,}|~{3,})[ \\t]*$")
}
fn re_scheme() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, r"^[A-Za-z][A-Za-z0-9+.\-]*:")
}
fn re_rel_url() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, r"^(?:\.{0,2}/)")
}
fn re_file_ext() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, r"\.([A-Za-z0-9]{1,8})(?:$|[?#])")
}
fn re_luogu() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, r"~luogu\+?([A-Za-z]{1,4}(?:_[A-Za-z0-9]+)*[0-9][A-Za-z0-9_]*)")
}
fn re_luogu_case() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, r"^([A-Za-z]+)(.*)$")
}
fn re_autolink() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, "https?://[^\\s<>\"'\\x60）】」]+")
}
fn re_autolink_tail() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, r"[.,;:!?、。，；：！？]+$")
}
fn re_video() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, "~\\[([^\\]\\n]{0,120})\\]\\([ \\t]*([^\\s()<>\"']{1,2000})[ \\t]*\\)")
}
fn re_file() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, "\\*\\[([^\\]\\n]{0,200})\\]\\([ \\t]*([^\\s()<>\"']{1,2000})[ \\t]*\\)")
}

fn safe_url(u: &str) -> String {
    let u = u.trim();
    if u.is_empty() || u.chars().count() > 2000 {
        return String::new();
    }
    if u.chars().any(|c| c == '"' || c == '\'' || c == '<' || c == '>' || c == '\x60' || c.is_whitespace()) {
        return String::new();
    }
    if re_scheme().is_match(u) {
        let lower = u.to_lowercase();
        return if lower.starts_with("http://") || lower.starts_with("https://") {
            u.to_string()
        } else {
            String::new()
        };
    }
    if u.starts_with("//") || !re_rel_url().is_match(u) {
        return String::new();
    }
    u.to_string()
}

fn media_link_card(label: &str, url: &str, kind: &str, tip: &str) -> String {
    format!(
        "<div class=\"md-file md-file-link\"><span class=\"md-file-ext\">{}</span><span class=\"md-file-main\"><a class=\"md-file-name\" href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer\">{}</a><span class=\"md-file-sub\">{}</span></span></div>",
        esc_text(kind),
        esc_attr(url),
        esc_text(label),
        esc_text(tip)
    )
}

fn video_html(label: &str, url: &str) -> Option<String> {
    let u = safe_url(url);
    if u.is_empty() {
        return None;
    }
    let cap = if label.trim().is_empty() { "视频" } else { label.trim() };
    Some(media_link_card(cap, &u, "视频", "点击观看"))
}

fn file_html(label: &str, url: &str) -> Option<String> {
    let u = safe_url(url);
    if u.is_empty() {
        return None;
    }
    let cleaned = Regex::new(r"[\\/\r\n\t]+")
        .map(|re| re.replace_all(label, " ").to_string())
        .unwrap_or_else(|_| label.to_string());
    let mut name: String = cleaned.trim().chars().take(120).collect();
    if name.is_empty() {
        let tail = u.rsplit('/').next().unwrap_or("");
        let tail = tail.split('?').next().unwrap_or("");
        let tail = tail.split('#').next().unwrap_or("");
        name = tail.chars().take(120).collect();
        if name.is_empty() {
            name = "下载文件".to_string();
        }
    }
    let ext = match re_file_ext().captures(&u) {
        Some(c) => {
            let e = c.get(1).map(|m| m.as_str().to_uppercase()).unwrap_or_default();
            if e.chars().count() > 4 { "FILE".to_string() } else { e }
        }
        None => "FILE".to_string(),
    };
    let href = esc_attr(&u);
    let dl = esc_attr(&name);
    Some(format!(
        "<div class=\"md-file\"><span class=\"md-file-ext\">{}</span><span class=\"md-file-main\"><a class=\"md-file-name\" href=\"{}\" download=\"{}\" target=\"_blank\" rel=\"noopener noreferrer\">{}</a><span class=\"md-file-sub\">点击下载</span></span><a class=\"md-file-btn\" href=\"{}\" download=\"{}\" target=\"_blank\" rel=\"noopener noreferrer\">下载</a></div>",
        esc_text(&ext),
        href,
        dl,
        esc_text(&name),
        href,
        dl
    ))
}

fn prev_char(s: &str, byte_pos: usize) -> Option<char> {
    s[..byte_pos].chars().next_back()
}

fn next_boundary(s: &str, byte_pos: usize) -> usize {
    match s[byte_pos..].chars().next() {
        Some(c) => byte_pos + c.len_utf8(),
        None => s.len(),
    }
}

fn backslash_run_str(s: &str, byte_pos: usize) -> usize {
    let mut n = 0;
    let bytes = s.as_bytes();
    let mut k = byte_pos;
    while k > 0 && bytes[k - 1] == b'\\' {
        n += 1;
        k -= 1;
    }
    n
}

/// 在 pos 之后找第一个合法的媒体匹配（跳过被转义 / 被同字符前缀遮挡的）。
fn first_media_match(text: &str, pos: usize, re: &Regex, is_video: bool) -> Option<(usize, usize, String)> {
    let mut search = pos;
    while search < text.len() {
        let m = re.find_at(text, search)?;
        let mut next = m.start() + 1;
        while next < text.len() && !text.is_char_boundary(next) {
            next += 1;
        }
        let prev = prev_char(text, m.start());
        let blocked = if is_video {
            matches!(prev, Some('~') | Some('\\'))
        } else {
            matches!(prev, Some('*') | Some('\\'))
        };
        if blocked || backslash_run_str(text, m.start()) % 2 == 1 {
            search = next;
            continue;
        }
        let caps = match re.captures_at(text, m.start()) {
            Some(c) if c.get(0).map(|x| x.start()) == Some(m.start()) => c,
            _ => {
                search = next;
                continue;
            }
        };
        let label = caps.get(1).map(|x| x.as_str()).unwrap_or("");
        let url = caps.get(2).map(|x| x.as_str()).unwrap_or("");
        let html = if is_video {
            video_html(label, url)
        } else {
            file_html(label, url)
        };
        if let Some(h) = html {
            return Some((m.start(), m.end(), h));
        }
        search = next;
    }
    None
}

fn substitute_media(text: &str, store: &mut TokenStore, _strict: bool) -> String {
    let mut out = String::new();
    let mut pos = 0usize;
    while pos < text.len() {
        let a = first_media_match(text, pos, re_video(), true);
        let b = first_media_match(text, pos, re_file(), false);
        // 取两者中起点更早的；相同起点时视频优先（与原实现循环顺序一致）
        let matched = match (a, b) {
            (Some(x), Some(y)) => Some(if x.0 <= y.0 { x } else { y }),
            (Some(x), None) => Some(x),
            (None, Some(y)) => Some(y),
            (None, None) => None,
        };
        match matched {
            Some((start, end, html)) => {
                out.push_str(&text[pos..start]);
                let token = store.make("media", &html);
                out.push_str(&token);
                pos = end;
            }
            None => {
                let nb = next_boundary(text, pos);
                out.push_str(&text[pos..nb]);
                pos = nb;
            }
        }
    }
    out
}

fn substitute_code(text: &[char], store: &mut TokenStore) -> String {
    let n = text.len();
    let mut out = String::new();
    let mut i = 0usize;
    while i < n {
        if text[i] == '\x60' && (i == 0 || text[i - 1] != '\x60') {
            let mut k = 0usize;
            while k < 3 && i + k < n && text[i + k] == '\x60' {
                k += 1;
            }
            if k > 0 && (i + k >= n || text[i + k] != '\x60') {
                let mut j = i + k;
                let mut found: Option<usize> = None;
                while j < n && text[j] != '\n' {
                    if text[j] == '\x60' && (j == 0 || text[j - 1] != '\x60') {
                        let mut k2 = 0usize;
                        while k2 < k && j + k2 < n && text[j + k2] == '\x60' {
                            k2 += 1;
                        }
                        if k2 == k && (j + k >= n || text[j + k] != '\x60') {
                            found = Some(j);
                            break;
                        }
                    }
                    j += 1;
                }
                if let Some(p) = found {
                    let raw: String = text[i + k..p].iter().collect();
                    out.push_str(&store.make("code", &raw));
                    i = p + k;
                    continue;
                }
            }
        }
        out.push(text[i]);
        i += 1;
    }
    out
}

fn has_blank_line(chars: &[char]) -> bool {
    let n = chars.len();
    let mut i = 0usize;
    while i + 1 < n {
        if chars[i] == '\n' {
            let mut j = i + 1;
            while j < n && (chars[j] == ' ' || chars[j] == '\t') {
                j += 1;
            }
            if j < n && chars[j] == '\n' {
                return true;
            }
            if j >= n {
                return true;
            }
        }
        i += 1;
    }
    false
}

fn find_close(text: &[char], start: usize, close: &[char], allow_newlines: bool) -> Option<usize> {
    let n = text.len();
    let mut k = start;
    while k + close.len() <= n {
        if text[k..k + close.len()] == *close {
            if !allow_newlines && text[start..k].contains(&'\n') {
                return None;
            }
            if allow_newlines && has_blank_line(&text[start..k]) {
                return None;
            }
            if backslash_run(text, k) % 2 == 1 {
                k += close.len();
                continue;
            }
            return Some(k);
        }
        k += 1;
    }
    None
}

fn substitute_math(text: &[char], store: &mut TokenStore) -> String {
    let n = text.len();
    let mut out = String::new();
    let mut i = 0usize;
    while i < n {
        let ch = text[i];
        if is_escaped(text, i) {
            out.push(ch);
            i += 1;
            continue;
        }
        if ch == '$' && i + 1 < n && text[i + 1] == '$' {
            if let Some(j) = find_close(text, i + 2, &['$', '$'], true) {
                let raw: String = text[i + 2..j].iter().collect();
                out.push_str(&store.make("m-block", &raw));
                i = j + 2;
                continue;
            }
            i += 1;
            continue;
        }
        if ch == '\\' && i + 1 < n && (text[i + 1] == '(' || text[i + 1] == '[') {
            let (close, kind, allow): (Vec<char>, &str, bool) = if text[i + 1] == '[' {
                (vec!['\\', ']'], "m-block", true)
            } else {
                (vec!['\\', ')'], "m-inline", false)
            };
            if let Some(j) = find_close(text, i + 2, &close, allow) {
                let raw: String = text[i + 2..j].iter().collect();
                out.push_str(&store.make(kind, &raw));
                i = j + 2;
                continue;
            }
            out.push(ch);
            i += 1;
            continue;
        }
        if ch == '\\' && i + 1 < n && text[i + 1] == '$' {
            out.push('$');
            i += 2;
            continue;
        }
        if ch == '$' {
            let nxt = if i + 1 < n { text[i + 1] } else { '\0' };
            if nxt == '\0' || nxt.is_whitespace() || nxt.is_numeric() {
                out.push(ch);
                i += 1;
                continue;
            }
            let mut j: Option<usize> = None;
            for k in i + 1..n {
                if text[k] == '$' {
                    j = Some(k);
                    break;
                }
                if text[k] == '\n' {
                    break;
                }
            }
            let Some(j) = j else {
                out.push(ch);
                i += 1;
                continue;
            };
            let inner = &text[i + 1..j];
            if inner.is_empty()
                || inner[0].is_whitespace()
                || inner[inner.len() - 1].is_whitespace()
                || inner[inner.len() - 1] == '\\'
            {
                out.push(ch);
                i += 1;
                continue;
            }
            let raw: String = inner.iter().collect();
            out.push_str(&store.make("m-inline", &raw));
            i = j + 1;
            continue;
        }
        out.push(ch);
        i += 1;
    }
    out
}

fn luogu_id(raw: &str) -> String {
    match re_luogu_case().captures(raw) {
        Some(c) => {
            let a = c.get(1).map(|m| m.as_str().to_uppercase()).unwrap_or_default();
            let b = c.get(2).map(|m| m.as_str()).unwrap_or("");
            format!("{}{}", a, b)
        }
        None => raw.to_uppercase(),
    }
}

fn luogu_link(pid: &str) -> String {
    format!(
        "<a class=\"md-luogu\" href=\"https://www.luogu.com.cn/problem/{}\" target=\"_blank\" rel=\"noopener\">{}</a>",
        pid, pid
    )
}

fn apply_luogu(text: &str) -> String {
    let re = re_luogu();
    let mut out = String::new();
    let mut pos = 0usize;
    while pos < text.len() {
        match re.find_at(text, pos) {
            Some(m) => {
                let bad_prev = match prev_char(text, m.start()) {
                    Some(c) => c.is_alphanumeric() || c == '_' || c == '~',
                    None => false,
                };
                if bad_prev {
                    let nb = next_boundary(text, m.start());
                    out.push_str(&text[pos..nb]);
                    pos = nb;
                    continue;
                }
                out.push_str(&text[pos..m.start()]);
                let raw = m.as_str().trim_start_matches("~luogu").trim_start_matches('+');
                out.push_str(&luogu_link(&luogu_id(raw)));
                pos = m.end();
            }
            None => {
                out.push_str(&text[pos..]);
                break;
            }
        }
    }
    out
}

fn apply_strike(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let n = chars.len();
    let mut out = String::new();
    let mut i = 0usize;
    while i < n {
        if i + 1 < n && chars[i] == '~' && chars[i + 1] == '~' && (i == 0 || chars[i - 1] != '~') {
            let mut j = i + 2;
            let mut found: Option<usize> = None;
            while j + 1 < n {
                if chars[j] == '~' && chars[j + 1] == '~'
                    && (j == 0 || chars[j - 1] != '~')
                    && (j + 2 >= n || chars[j + 2] != '~')
                {
                    let inner = &chars[i + 2..j];
                    if !inner.is_empty()
                        && !inner[0].is_whitespace()
                        && inner[0] != '~'
                        && !inner[inner.len() - 1].is_whitespace()
                        && inner[inner.len() - 1] != '~'
                    {
                        found = Some(j);
                        break;
                    }
                }
                j += 1;
            }
            if let Some(p) = found {
                out.push_str("<del>");
                out.extend(chars[i + 2..p].iter());
                out.push_str("</del>");
                i = p + 2;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn apply_autolink(text: &str) -> String {
    let re = re_autolink();
    let mut out = String::new();
    let mut pos = 0usize;
    while pos < text.len() {
        match re.find_at(text, pos) {
            Some(m) => {
                let bad_prev = match prev_char(text, m.start()) {
                    Some(c) => {
                        c.is_alphanumeric()
                            || matches!(c, '/' | '"' | '\'' | '=' | '(' | '<' | '[' | '\x60' | '>')
                    }
                    None => false,
                };
                if bad_prev {
                    let nb = next_boundary(text, m.start());
                    out.push_str(&text[pos..nb]);
                    pos = nb;
                    continue;
                }
                out.push_str(&text[pos..m.start()]);
                let mut url = m.as_str().to_string();
                let mut tail = String::new();
                if let Some(t) = re_autolink_tail().find(&url) {
                    tail = url[t.start()..].to_string();
                    url.truncate(t.start());
                }
                while url.ends_with(')') && url.matches('(').count() < url.matches(')').count() {
                    url.pop();
                    tail.insert(0, ')');
                }
                if url.is_empty() {
                    out.push_str(m.as_str());
                } else {
                    out.push_str(&format!("<a href=\"{}\">{}</a>{}", url, url, tail));
                }
                pos = m.end();
            }
            None => {
                out.push_str(&text[pos..]);
                break;
            }
        }
    }
    out
}

fn apply_inline_extras(text: &str) -> String {
    let a = apply_strike(text);
    let b = apply_luogu(&a);
    apply_autolink(&b)
}

fn normalize_fence(line: &str) -> String {
    let Some(caps) = re_fence_info().captures(line) else {
        return line.to_string();
    };
    let indent = caps.get(1).map(|m| m.as_str()).unwrap_or("");
    let fence = caps.get(2).map(|m| m.as_str()).unwrap_or("");
    let info = caps.get(3).map(|m| m.as_str()).unwrap_or("");
    if info.is_empty() || info.starts_with('{') {
        return line.to_string();
    }
    let mut lang = String::new();
    let mut classes: Vec<String> = Vec::new();
    let mut dataline = String::new();
    for tok in info.split_whitespace() {
        if matches!(tok, "line-numbers" | "linenums" | "showLineNumbers" | "showLineNumber") {
            if !classes.iter().any(|c| c == "line-numbers") {
                classes.push("line-numbers".to_string());
            }
        } else if let Some(spec) = tok.strip_prefix("lines=") {
            let spec = spec.trim();
            if !spec.is_empty() && re_lines_spec().is_match(spec) {
                dataline = spec.to_string();
            }
        } else if tok.contains(':') && lang.is_empty() {
            let mut it = tok.splitn(2, ':');
            let head = it.next().unwrap_or("");
            let extra = it.next().unwrap_or("");
            if !head.is_empty() {
                lang = head.to_string();
            }
            if (extra == "line-numbers" || extra == "linenums")
                && !classes.iter().any(|c| c == "line-numbers")
            {
                classes.push("line-numbers".to_string());
            }
        } else if lang.is_empty() {
            lang = tok.to_string();
        } else {
            let t = tok.trim_start_matches('.');
            if re_attr_ok().is_match(t) && !classes.iter().any(|c| c == t) {
                classes.push(t.to_string());
            }
        }
    }
    let lang_clean: String = lang
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '#' | '+' | '.' | '_' | '-'))
        .collect();
    let first = if lang_clean.is_empty() {
        ".plain".to_string()
    } else {
        format!(".{}", lang_clean)
    };
    let mut parts = vec![first];
    for c in &classes {
        parts.push(format!(".{}", c));
    }
    let attr = if dataline.is_empty() {
        String::new()
    } else {
        format!(" data-line=\"{}\"", dataline)
    };
    // 注意：围栏与属性之间必须有空格，否则 "\x60\x60\x60cpp{...}" 会被当成语言名
    format!("{}{} {{{}{}}}", indent, fence, parts.join(" "), attr)
}

fn process_proc(text: &str, store: &mut TokenStore, strict: bool) -> String {
    let chars: Vec<char> = text.chars().collect();
    let with_code = substitute_code(&chars, store);
    let chars2: Vec<char> = with_code.chars().collect();
    let with_math = substitute_math(&chars2, store);
    let with_media = substitute_media(&with_math, store, strict);
    apply_inline_extras(&with_media)
}

fn protect(content: &str, strict: bool) -> (String, TokenStore) {
    let mut store = TokenStore::new();
    let mut out_parts: Vec<String> = Vec::new();
    let mut proc_buf: Vec<String> = Vec::new();
    let mut in_fence = false;
    let mut fence_char = ' ';
    let mut fence_len = 0usize;
    for line in content.split('\n') {
        if !in_fence {
            if let Some(m) = re_fence_open().captures(line) {
                if !proc_buf.is_empty() {
                    out_parts.push(process_proc(&proc_buf.join("\n"), &mut store, strict));
                    proc_buf.clear();
                }
                let f = m.get(1).map(|x| x.as_str()).unwrap_or("");
                fence_char = f.chars().next().unwrap_or(' ');
                fence_len = f.chars().count();
                out_parts.push(normalize_fence(line));
                in_fence = true;
                continue;
            }
            proc_buf.push(line.to_string());
        } else if let Some(m) = re_fence_close().captures(line) {
            let f = m.get(1).map(|x| x.as_str()).unwrap_or("");
            if f.chars().next().unwrap_or(' ') == fence_char && f.chars().count() >= fence_len {
                out_parts.push(line.to_string());
                in_fence = false;
            } else {
                out_parts.push(line.to_string());
            }
        } else {
            out_parts.push(line.to_string());
        }
    }
    if !proc_buf.is_empty() {
        out_parts.push(process_proc(&proc_buf.join("\n"), &mut store, strict));
    }
    (out_parts.join("\n"), store)
}

// ----------------------------------------------------------------------
// 块级 Markdown 解析
// ----------------------------------------------------------------------
#[derive(Clone)]
enum Block {
    Para(String),
    Html(String),
}

impl Block {
    fn html(&self, p: &mut Parser) -> String {
        match self {
            Block::Para(t) => format!("<p>{}</p>", p.inline(t)),
            Block::Html(h) => h.clone(),
        }
    }
}

fn indent_of(line: &str) -> usize {
    let mut n = 0;
    for c in line.chars() {
        match c {
            ' ' => n += 1,
            '\t' => n += 4,
            _ => break,
        }
    }
    n
}

fn strip_indent(line: &str, n: usize) -> String {
    let mut removed = 0usize;
    let mut idx = 0usize;
    for (bi, c) in line.char_indices() {
        if removed >= n {
            idx = bi;
            break;
        }
        match c {
            ' ' => {
                removed += 1;
                idx = bi + 1;
            }
            '\t' => {
                removed += 4;
                idx = bi + 1;
            }
            _ => {
                idx = bi;
                break;
            }
        }
    }
    line[idx..].to_string()
}

fn re_atx() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, r"^[ \t]{0,3}(#{1,6})(?:[ \t]+(.*?))?[ \t]*$")
}
fn re_setext() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, r"^[ \t]{0,3}(=+|-+)[ \t]*$")
}
fn re_hr() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, r"^[ \t]{0,3}((\*[ \t]*){3,}|(-[ \t]*){3,}|(_[ \t]*){3,})$")
}
fn re_list_marker() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, r"^( {0,3})([-*+]|[0-9]+\.)([ \t]+)(.*)$")
}
fn re_task_item() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, r"^\[([ xX])\][ \t]+")
}
fn re_ref_def() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, r"^[ \t]{0,3}\[([^\]^][^\]]*)\]:[ \t]*(.*)$")
}
fn re_fn_def() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, r"^[ \t]{0,3}\[\^([^\]]+)\]:[ \t]*(.*)$")
}
fn re_continuation() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, r"^(?: {4}|\t)")
}
fn re_cute_mark() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, "^\\s*\u{E006}([0-9]+)\u{E007}\\s*$")
}
fn re_attr_only() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, r"^[ \t]{0,3}\{[^{}\n]+\}[ \t]*$")
}
fn starts_block_level_tag(line: &str) -> bool {
    let t = line.trim_start_matches([' ', '\t']);
    if line.len() - t.len() > 3 {
        return false;
    }
    match scan_tag(t, 0) {
        Some((name, _, closing, _)) => !closing && block_level_tag(&name),
        None => false,
    }
}

fn is_escape_char(c: char) -> bool {
    matches!(
        c,
        '\\' | '\x60' | '*' | '_' | '{' | '}' | '[' | ']' | '(' | ')' | '>' | '#' | '+' | '-' | '.' | '!' | '|' | '~'
    )
}

fn parse_block_attrs(s: &str) -> (String, Option<String>, Vec<String>) {
    let trimmed = s.trim_end();
    let mut id: Option<String> = None;
    let mut classes: Vec<String> = Vec::new();
    let mut text = trimmed.to_string();
    if trimmed.ends_with('}') {
        if let Some(pos) = trimmed.rfind('{') {
            let body = &trimmed[pos + 1..trimmed.len() - 1];
            let mut any = false;
            for tok in body.split_whitespace() {
                if let Some(v) = tok.strip_prefix('#') {
                    if !v.is_empty() {
                        id = Some(v.to_string());
                        any = true;
                    }
                } else if let Some(v) = tok.strip_prefix('.') {
                    if !v.is_empty() {
                        classes.push(v.to_string());
                        any = true;
                    }
                } else if tok.contains('=') {
                    any = true;
                }
            }
            if any {
                text = trimmed[..pos].trim_end().to_string();
            }
        }
    }
    (text, id, classes)
}

/// 把 {#id .class} 属性合并进一段 HTML 的第一个开始标签（用于 attr_list 的前置块）。
fn apply_open_attrs(html: &str, id: Option<&str>, classes: &[String]) -> String {
    if id.is_none() && classes.is_empty() {
        return html.to_string();
    }
    let Some((name, attrs, end, _sc, closing)) = parse_tag_at(html, 0) else {
        return html.to_string();
    };
    if closing {
        return html.to_string();
    }
    let mut merged: Vec<(String, String)> = Vec::new();
    let mut existing_class: Vec<String> = Vec::new();
    let mut had_id = false;
    for (k, v) in attrs {
        if k == "class" {
            existing_class.extend(v.split_whitespace().map(|s| s.to_string()));
        } else if k == "id" {
            had_id = true;
            if id.is_none() {
                merged.push((k, v));
            }
        } else {
            merged.push((k, v));
        }
    }
    for c in classes {
        if !existing_class.iter().any(|x| x == c) {
            existing_class.push(c.clone());
        }
    }
    let mut open = format!("<{}", name);
    if !existing_class.is_empty() {
        open.push_str(&format!(" class=\"{}\"", esc_attr(&existing_class.join(" "))));
    }
    if let Some(i) = id {
        open.push_str(&format!(" id=\"{}\"", esc_attr(i)));
    } else if had_id {
        // 保留原有 id
        for (k, v) in &merged {
            if k == "id" {
                open.push_str(&format!(" id=\"{}\"", esc_attr(v)));
            }
        }
    }
    for (k, v) in &merged {
        if k == "id" && id.is_none() {
            continue;
        }
        open.push(' ');
        open.push_str(k);
        if !v.is_empty() {
            open.push_str(&format!("=\"{}\"", esc_attr(v)));
        }
    }
    open.push('>');
    format!("{}{}", open, &html[end..])
}

// ----------------------------------------------------------------------
// 原始 HTML 块：对齐 python-markdown 的 HTMLExtractor
// ----------------------------------------------------------------------
fn block_level_tag(tag: &str) -> bool {
    matches!(
        tag,
        "address" | "article" | "aside" | "blockquote" | "details" | "div" | "dl"
            | "fieldset" | "figcaption" | "figure" | "footer" | "form" | "h1" | "h2"
            | "h3" | "h4" | "h5" | "h6" | "header" | "hgroup" | "hr" | "main"
            | "menu" | "nav" | "ol" | "p" | "pre" | "section" | "table" | "ul"
            | "canvas" | "colgroup" | "dd" | "body" | "dt" | "group" | "html"
            | "iframe" | "li" | "legend" | "math" | "map" | "noscript" | "output"
            | "object" | "option" | "progress" | "script" | "style" | "summary"
            | "tbody" | "td" | "textarea" | "tfoot" | "th" | "thead" | "tr"
            | "video" | "center"
    )
}

/// 从 pos 处解析一个 HTML 标签，返回 (小写标签名, 结束位置, 是否闭合标签, 是否自闭合)
fn scan_tag(s: &str, pos: usize) -> Option<(String, usize, bool, bool)> {
    let b = s.as_bytes();
    if b.get(pos) != Some(&b'<') {
        return None;
    }
    let mut j = pos + 1;
    let closing = b.get(j) == Some(&b'/');
    if closing {
        j += 1;
    }
    let start = j;
    while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'-') {
        j += 1;
    }
    if j == start {
        return None;
    }
    let name = s[start..j].to_ascii_lowercase();
    let mut quote = 0u8;
    while j < b.len() {
        let c = b[j];
        if quote != 0 {
            if c == quote {
                quote = 0;
            }
        } else if c == b'"' || c == b'\'' {
            quote = c;
        } else if c == b'>' {
            break;
        }
        j += 1;
    }
    if j >= b.len() {
        return None;
    }
    let end = j + 1;
    let self_closing = s[pos..end].trim_end_matches('>').trim_end().ends_with('/');
    Some((name, end, closing, self_closing))
}

/// 在一行里找下一个块级开始标签（python-markdown 的 intail 语义）
fn find_next_block_tag(s: &str) -> Option<usize> {
    let mut pos = 0usize;
    while pos < s.len() {
        let rel = s[pos..].find('<')?;
        let p = pos + rel;
        if s[p..].starts_with("<!--") {
            match s[p + 4..].find("-->") {
                Some(k) => {
                    pos = p + 4 + k + 3;
                    continue;
                }
                None => return None,
            }
        }
        match scan_tag(s, p) {
            Some((name, e, closing, _)) => {
                if !closing && block_level_tag(&name) {
                    return Some(p);
                }
                pos = e;
            }
            None => pos = p + 1,
        }
    }
    None
}

/// 尝试把 lines[i] 起始的原始 HTML 块整体切出来。
/// 返回值：(原始 HTML, 下一行下标, 同一行剩余的 Markdown 文本)
fn consume_raw_html(lines: &[String], i: usize) -> Option<(String, usize, Option<String>)> {
    let text = lines[i..].join("\n");
    let mut leading = 0usize;
    for c in text.chars() {
        if c == ' ' || c == '\t' {
            leading += 1;
        } else {
            break;
        }
    }
    if leading > 3 || !text[leading..].starts_with('<') {
        return None;
    }
    let (tag, first_end, closing, self_closing) = scan_tag(&text, leading)?;
    if closing || !block_level_tag(&tag) {
        return None;
    }
    let start = leading;
    let mut final_end = first_end;
    if !self_closing && tag != "hr" {
        let mut stack: Vec<String> = vec![tag.clone()];
        let mut pos = first_end;
        while pos < text.len() {
            let Some(rel) = text[pos..].find('<') else {
                break;
            };
            let p = pos + rel;
            if text[p..].starts_with("<!--") {
                match text[p + 4..].find("-->") {
                    Some(k) => {
                        pos = p + 4 + k + 3;
                        continue;
                    }
                    None => {
                        break;
                    }
                }
            }
            match scan_tag(&text, p) {
                Some((nm, e, cl, sc)) => {
                    if cl {
                        if let Some(idx) = stack.iter().rposition(|x| x == &nm) {
                            stack.truncate(idx);
                        }
                        if stack.is_empty() {
                            final_end = e;
                            break;
                        }
                    } else if !sc && !void_tag(&nm) && stack.contains(&nm) {
                        stack.push(nm);
                    }
                    pos = e;
                }
                None => {
                    pos = p + 1;
                }
            }
        }
        if !stack.is_empty() {
            final_end = text.len();
        }
    }
    let mut raw = text[start..final_end].to_string();
    let newlines = text[..final_end].matches('\n').count();
    let end_line = i + newlines;
    let rest: String = text[final_end..].split('\n').next().unwrap_or("").to_string();
    if !rest.trim().is_empty() {
        return Some((raw, end_line, Some(rest)));
    }
    let next_line = end_line + 1;
    // python-markdown 只在结束标签后确实还有空行时保留一个换行；EOF 的单个换行不算
    let after = &text[final_end..];
    let mut k = 0usize;
    let ab = after.as_bytes();
    let mut blanks = 0usize;
    while blanks < 2 {
        while k < ab.len() && ab[k] == b' ' {
            k += 1;
        }
        if k < ab.len() && ab[k] == b'\n' {
            k += 1;
            blanks += 1;
        } else {
            break;
        }
    }
    if blanks == 2 {
        raw.push('\n');
    }
    Some((raw, next_line.min(lines.len()), None))
}

struct Parser {
    refs: HashMap<String, (String, Option<String>)>,
    foot_defs: HashMap<String, Vec<String>>,
    foot_used: Vec<String>,
    foot_counts: HashMap<String, usize>,
    foot_nums: HashMap<String, usize>,
    cute: HashMap<usize, (String, String)>,
}


// ----------------------------------------------------------------------
// python-markdown 的 NormalizeWhitespace（见 Parser::convert 的注释）
// ----------------------------------------------------------------------

/// Python str.expandtabs(4)：\t 补到下一个 4 的整数倍列，\n 归零。
fn expand_tabs(s: &str, tab: usize) -> String {
    let mut out = String::with_capacity(s.len() + 16);
    let mut col = 0usize;
    for ch in s.chars() {
        match ch {
            '\t' => {
                let n = tab - (col % tab);
                for _ in 0..n {
                    out.push(' ');
                }
                col += n;
            }
            '\n' | '\r' => {
                out.push(ch);
                col = 0;
            }
            _ => {
                out.push(ch);
                col += 1;
            }
        }
    }
    out
}

fn normalize_ws(content: &str) -> String {
    let cleaned: String = content.chars().filter(|c| *c != '\u{2}' && *c != '\u{3}').collect();
    let expanded = expand_tabs(&cleaned, 4);
    // 逐行处理：除首行外，只由空格组成的行清空（对齐 re.sub(r'(?<=\n) +\n', '\n')）。
    let mut out = String::with_capacity(expanded.len());
    for (idx, line) in expanded.split('\n').enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        if idx > 0 && !line.is_empty() && line.bytes().all(|b| b == b' ') {
            continue;
        }
        out.push_str(line);
    }
    out
}

impl Parser {
    fn new(cute: HashMap<usize, (String, String)>) -> Self {
        Parser {
            refs: HashMap::new(),
            foot_defs: HashMap::new(),
            foot_used: Vec::new(),
            foot_counts: HashMap::new(),
            foot_nums: HashMap::new(),
            cute,
        }
    }

    fn convert(&mut self, content: &str) -> String {
        // python-markdown 的 NormalizeWhitespace 预处理器（解析前、对已保护过的文本执行）：
        // 1) 删掉 STX/ETX 占位符；2) 全文 expandtabs(4)（Python 语义：按列对齐）；
        // 3) 只由空格构成的整行（且不在文本最开头）清成空行：re.sub(r'(?<=\n) +\n', '\n')。
        // 三步缺一不可 —— 少做的话代码块里的 tab / 空白行会和 Flask 版逐字节不一致。
        let normalized = normalize_ws(content);
        let prep = self.prepare(&normalized);
        let mut blocks = self.blocks(&prep);
        let mut out: Vec<String> = blocks.drain(..).map(|b| b.html(self)).collect();
        if !self.foot_used.is_empty() {
            out.push(self.footnote_section());
        }
        // python-markdown 里 cute-table 是一个行内占位符，恢复后与下一块之间没有换行
        let mut joined = String::new();
        let mut prev_cute = false;
        for h in out {
            if !joined.is_empty() && !prev_cute {
                joined.push('\n');
            }
            prev_cute = h.starts_with("<div class=\"cute-table");
            joined.push_str(&h);
        }
        joined
    }

    /// 预扫描引用定义与脚注定义（返回清洗后的行）。
    fn prepare(&mut self, content: &str) -> Vec<String> {
        let lines: Vec<String> = content.split('\n').map(|s| s.to_string()).collect();
        let mut out: Vec<String> = Vec::new();
        let mut i = 0usize;
        let n = lines.len();
        let mut in_fence = false;
        let mut fc = ' ';
        let mut fl = 0usize;
        while i < n {
            let line = &lines[i];
            if in_fence {
                out.push(line.clone());
                if let Some(m) = re_fence_line().find(line) {
                    let seg = line.trim_start_matches([' ', '\t']);
                    let f = m.as_str();
                    let c = f.chars().next().unwrap_or(' ');
                    let cnt = seg.trim_end_matches([' ', '\t']).chars().filter(|x| *x == c).count();
                    if c == fc && cnt >= fl {
                        in_fence = false;
                    }
                }
                i += 1;
                continue;
            }
            if re_fence_open().is_match(line) {
                in_fence = true;
                if let Some(m) = re_fence_open().captures(line) {
                    let f = m.get(1).map(|x| x.as_str()).unwrap_or("");
                    fc = f.chars().next().unwrap_or(' ');
                    fl = f.chars().count();
                }
                out.push(line.clone());
                i += 1;
                continue;
            }
            if let Some(c) = re_fn_def().captures(line) {
                let label = c.get(1).map(|m| m.as_str()).unwrap_or("").to_string();
                let first = c.get(2).map(|m| m.as_str()).unwrap_or("").to_string();
                let mut body: Vec<String> = vec![first];
                i += 1;
                while i < n {
                    let l = &lines[i];
                    if l.trim().is_empty() {
                        let mut k = i;
                        while k < n && lines[k].trim().is_empty() {
                            k += 1;
                        }
                        if k < n && re_continuation().is_match(&lines[k]) {
                            body.push(String::new());
                            i += 1;
                            continue;
                        }
                        break;
                    }
                    if re_continuation().is_match(l) {
                        body.push(strip_indent(l, 4));
                        i += 1;
                        continue;
                    }
                    break;
                }
                self.foot_defs.entry(label).or_insert(body);
                continue;
            }
            if let Some(c) = re_ref_def().captures(line) {
                let key = c.get(1).map(|m| m.as_str()).unwrap_or("").trim().to_lowercase();
                let rest = c.get(2).map(|m| m.as_str()).unwrap_or("").trim();
                let (dest, title) = parse_ref_target(rest);
                // 目标里带行内占位符（例如裸 URL 已被自动链接替换）时，
                // python-markdown 的引用定义正则匹配不上，定义失效
                let has_token = dest
                    .chars()
                    .any(|c| (c >= '\u{E000}' && c <= '\u{E009}') || c == '<' || c == '>');
                // 形如 "[id]: <a href=...>..." 的残行：python 的引用定义正则要求尖括号里
                // 是完整地址、后面只能跟标题，这种行匹配不上，定义应当失效
                let bad_angle = if rest.starts_with('<') {
                    match rest.find('>') {
                        Some(g) => {
                            let after = rest[g + 1..].trim();
                            !(after.is_empty()
                                || after.starts_with('"')
                                || after.starts_with('\'')
                                || after.starts_with('('))
                        }
                        None => true,
                    }
                } else {
                    false
                };
                if !key.is_empty() && !dest.is_empty() && !has_token && !bad_angle {
                    self.refs.entry(key).or_insert((dest, title));
                    i += 1;
                    continue;
                }
            }
            out.push(line.clone());
            i += 1;
        }
        out
    }

    fn footnote_section(&mut self) -> String {
        let used = self.foot_used.clone();
        let mut lis: Vec<String> = Vec::new();
        for (idx, label) in used.iter().enumerate() {
            let num = idx + 1;
            let mut body: Vec<String> = Vec::new();
            if let Some(lines) = self.foot_defs.get(label).cloned() {
                let mut blocks = self.blocks(&lines);
                for b in blocks.drain(..) {
                    body.push(b.html(self));
                }
            }
            if body.is_empty() {
                body.push(String::new());
            }
            let count = *self.foot_counts.get(label).unwrap_or(&1);
            let mut back = String::new();
            for r in 0..count {
                let href = if r == 0 {
                    format!("#fnref:{}", label)
                } else {
                    format!("#fnref{}:{}", r + 1, label)
                };
                back.push_str(&format!(
                    "<a class=\"footnote-backref\" href=\"{}\" title=\"Jump back to footnote {} in the text\">↩</a>",
                    href, num
                ));
            }
            let last = body.len() - 1;
            if body[last].ends_with("</p>") {
                let keep = body[last].len() - 4;
                body[last] = format!("{}\u{a0}{}</p>", &body[last][..keep], back);
            } else {
                body.push(format!("<p>\u{a0}{}</p>", back));
            }
            lis.push(format!("<li id=\"fn:{}\">\n{}\n</li>", label, body.join("\n")));
        }
        format!(
            "<div class=\"footnote\">\n<hr>\n<ol>\n{}\n</ol>\n</div>",
            lis.join("\n")
        )
    }

    fn blocks(&mut self, lines: &[String]) -> Vec<Block> {
        // 原始 HTML 块可能把同一行剩余内容再交回 Markdown，需要就地改写行
        let mut lines: Vec<String> = lines.to_vec();
        let mut out: Vec<Block> = Vec::new();
        let mut i = 0usize;
        let n = lines.len();
        while i < n {
            let line = &lines[i];
            if line.trim().is_empty() {
                i += 1;
                continue;
            }
            // 独占一行的属性列表：作用于上一个块（python-markdown attr_list 语义）
            if re_attr_only().is_match(line) {
                let (_, id, classes) = parse_block_attrs(line.trim());
                if let Some(last) = out.pop() {
                    let html = last.html(self);
                    out.push(Block::Html(apply_open_attrs(&html, id.as_deref(), &classes)));
                }
                i += 1;
                continue;
            }
            // 围栏代码块
            if let Some(c) = re_fence_open().captures(line) {
                let f = c.get(1).map(|m| m.as_str()).unwrap_or("");
                let fc = f.chars().next().unwrap_or(' ');
                let fl = f.chars().count();
                let info = c.get(2).map(|m| m.as_str()).unwrap_or("").trim().to_string();
                let mut body: Vec<String> = Vec::new();
                i += 1;
                while i < n {
                    let l = &lines[i];
                    if let Some(cm) = re_fence_close().captures(l) {
                        let cf = cm.get(1).map(|m| m.as_str()).unwrap_or("");
                        if cf.chars().next().unwrap_or(' ') == fc && cf.chars().count() >= fl {
                            i += 1;
                            break;
                        }
                    }
                    body.push(l.clone());
                    i += 1;
                }
                out.push(Block::Html(self.code_block(&info, &body)));
                continue;
            }
            // 缩进代码块
            if indent_of(line) >= 4 {
                let mut body: Vec<String> = Vec::new();
                while i < n {
                    if lines[i].trim().is_empty() {
                        body.push(String::new());
                        i += 1;
                    } else if indent_of(&lines[i]) >= 4 {
                        body.push(strip_indent(&lines[i], 4));
                        i += 1;
                    } else {
                        break;
                    }
                }
                while body.last().map(|s| s.is_empty()).unwrap_or(false) {
                    body.pop();
                }
                let raw = format!("{}\n", body.join("\n"));
                out.push(Block::Html(format!("<pre><code>{}</code></pre>", esc_text(&raw))));
                continue;
            }
            // ATX 标题
            if let Some(c) = re_atx().captures(line) {
                let level = c.get(1).map(|m| m.as_str().chars().count()).unwrap_or(1);
                let mut text = c.get(2).map(|m| m.as_str()).unwrap_or("").to_string();
                text = text.trim_end_matches('#').trim_end().to_string();
                let (text, id, classes) = parse_block_attrs(&text);
                out.push(Block::Html(heading_html(level, &text, id.as_deref(), &classes, self)));
                i += 1;
                continue;
            }
            // setext 标题
            if i + 1 < n {
                if let Some(c) = re_setext().captures(&lines[i + 1]) {
                    let underline = c.get(1).map(|m| m.as_str()).unwrap_or("");
                    if !line.trim().is_empty()
                        && !re_list_marker().is_match(line)
                        && !re_fence_open().is_match(line)
                    {
                        let level = if underline.starts_with('=') { 1 } else { 2 };
                        let text = line.trim().to_string();
                        out.push(Block::Html(format!("<h{}>{}</h{}>", level, self.inline(&text), level)));
                        i += 2;
                        continue;
                    }
                }
            }
            // 分隔线
            if re_hr().is_match(line) {
                out.push(Block::Html("<hr>".to_string()));
                i += 1;
                continue;
            }
            // 引用
            if is_quote_line(line) {
                let (inner, next) = collect_quote(&lines, i);
                let blocks = self.blocks(&inner);
                let body = blocks
                    .into_iter()
                    .map(|b| b.html(self))
                    .collect::<Vec<_>>()
                    .join("\n");
                out.push(Block::Html(format!("<blockquote>\n{}\n</blockquote>", body)));
                i = next;
                continue;
            }
            // 列表
            if re_list_marker().is_match(line) {
                let (html, next) = self.parse_list(&lines, i);
                out.push(Block::Html(html));
                i = next;
                continue;
            }
            // cute-table 指令
            if let Some(c) = re_cute_mark().captures(line) {
                let id: usize = c.get(1).and_then(|m| m.as_str().parse().ok()).unwrap_or(usize::MAX);
                if let Some((style, caption)) = self.cute.get(&id).cloned() {
                    let mut j = i + 1;
                    while j < n && lines[j].trim().is_empty() {
                        j += 1;
                    }
                    if j + 1 < n && is_table_start(&lines[j], &lines[j + 1]) {
                        let (table, next) = self.parse_table(&lines[j..], 0, Some((&style, &caption)));
                        out.push(Block::Html(table));
                        i = next + j;
                        continue;
                    }
                }
            }
            // 表格
            if i + 1 < n && is_table_start(line, &lines[i + 1]) {
                let (table, used) = self.parse_table(&lines[i..], 0, None);
                out.push(Block::Html(table));
                i += used;
                continue;
            }
            // ": 定义" 行前面是普通段落：该段落就是词条（允许中间隔空行）
            if is_def_line(line) {
                if let Some(Block::Para(t)) = out.last().cloned() {
                    let terms: Vec<String> = t
                        .lines()
                        .map(|x| x.trim().to_string())
                        .filter(|x| !x.is_empty())
                        .collect();
                    if !terms.is_empty() {
                        out.pop();
                        let (html, next) = self.parse_deflist_loose(&lines, i, &terms);
                        out.push(Block::Html(html));
                        i = next;
                        continue;
                    }
                }
            }
            // 定义列表
            if i + 1 < n && is_def_line(&lines[i + 1]) {
                let (html, next) = self.parse_deflist(&lines, i);
                out.push(Block::Html(html));
                i = next;
                continue;
            }
            // HTML 注释：整块原样通过（sanitize 会整体丢弃）
            if line.trim_start().starts_with("<!--") {
                let mut raw: Vec<String> = Vec::new();
                while i < n {
                    raw.push(lines[i].clone());
                    let done = lines[i].contains("-->");
                    i += 1;
                    if done {
                        break;
                    }
                }
                let mut raw_html = raw.join("\n");
                if i + 1 < n && lines[i].trim().is_empty() {
                    raw_html.push('\n');
                }
                out.push(Block::Html(raw_html));
                continue;
            }
            // 原始 HTML 块：只切出块级标签本身，同行剩余内容继续按 Markdown 解析
            if let Some((raw, next, rest)) = consume_raw_html(&lines, i) {
                out.push(Block::Html(raw));
                match rest {
                    Some(r) if !r.trim().is_empty() => {
                        // 同一行后面若还有块级开始标签，前面的文本先成段，标签另起块
                        if let Some(k) = find_next_block_tag(&r) {
                            if k > 0 {
                                let prefix = r[..k].trim_end().to_string();
                                if !prefix.is_empty() {
                                    out.push(Block::Para(prefix));
                                }
                                lines[i] = r[k..].to_string();
                            } else {
                                lines[i] = r;
                            }
                        } else {
                            lines[i] = r;
                        }
                    }
                    _ => {
                        i = next;
                    }
                }
                continue;
            }
            // 段落
            let mut para: Vec<String> = Vec::new();
            while i < n {
                let l = &lines[i];
                if l.trim().is_empty() {
                    break;
                }
                if !para.is_empty() {
                    if re_fence_open().is_match(l)
                        || re_atx().is_match(l)
                        || re_hr().is_match(l)
                        || is_quote_line(l)
                        || starts_block_level_tag(l)
                    {
                        break;
                    }
                    if re_attr_only().is_match(l) {
                        break;
                    }
                    // 定义行同样不能并入上一段，交给定义列表分支
                    if is_def_line(l) {
                        break;
                    }
                }
                if para.is_empty() {
                    para.push(l.trim_start().to_string());
                } else {
                    para.push(l.clone());
                }
                i += 1;
            }
            out.push(Block::Para(para.join("\n")));
        }
        out
    }

    fn code_block(&self, info: &str, body: &[String]) -> String {
        let mut lang = String::new();
        let mut classes: Vec<String> = Vec::new();
        let mut dataline = String::new();
        let info = info.trim();
        if info.starts_with('{') && info.ends_with('}') {
            let inner = &info[1..info.len() - 1];
            for tok in inner.split_whitespace() {
                if let Some(c) = tok.strip_prefix('.') {
                    if c == "line-numbers" {
                        classes.push("line-numbers".to_string());
                    } else if lang.is_empty() {
                        lang = c.to_string();
                    } else if !classes.iter().any(|x| x == c) {
                        classes.push(c.to_string());
                    }
                } else if let Some(d) = tok.strip_prefix("data-line=") {
                    dataline = d.trim_matches('"').to_string();
                }
            }
        } else {
            lang = info.split_whitespace().next().unwrap_or("").to_string();
        }
        if lang == "plain" {
            lang.clear();
        }
        let raw = format!("{}\n", body.join("\n"));
        let mut code_attr = String::new();
        if !lang.is_empty() {
            code_attr.push_str(&format!(" class=\"language-{}\"", lang));
        }
        if !dataline.is_empty() {
            code_attr.push_str(&format!(" data-line=\"{}\"", dataline));
        }
        let mut pre_attr = String::new();
        if classes.iter().any(|c| c == "line-numbers") {
            pre_attr = " class=\"line-numbers\"".to_string();
        }
        if classes.is_empty() && dataline.is_empty() && lang.is_empty() {
            return format!("<pre><code>{}</code></pre>", esc_text(&raw));
        }
        let numbered = !pre_attr.is_empty();
        if !numbered && dataline.is_empty() {
            return format!("<pre><code{}>{}</code></pre>", code_attr, esc_text(&raw));
        }
        let mut lines: Vec<String> = raw.split('\n').map(|s| s.to_string()).collect();
        if lines.last().map(|s| s.is_empty()).unwrap_or(false) {
            lines.pop();
        }
        let hl = split_lines_spec(&dataline, lines.len());
        let spans: String = lines
            .iter()
            .enumerate()
            .map(|(idx, ln)| {
                let cls = if hl.contains(&(idx + 1)) {
                    "md-line md-hl"
                } else {
                    "md-line"
                };
                format!("<span class=\"{}\">{}</span>", cls, esc_text(ln))
            })
            .collect();
        format!("<pre{}><code{}>{}</code></pre>", pre_attr, code_attr, spans)
    }

    fn parse_list(&mut self, lines: &[String], start: usize) -> (String, usize) {
        let n = lines.len();
        let first = match re_list_marker().captures(&lines[start]) {
            Some(c) => c,
            None => return (String::new(), start + 1),
        };
        let ordered = !first.get(2).map(|m| m.as_str()).unwrap_or("").starts_with(['-', '*', '+']);
        let mut items: Vec<Vec<String>> = Vec::new();
        let mut list_loose = false;
        let mut i = start;
        loop {
            if i >= n {
                break;
            }
            let Some(c) = re_list_marker().captures(&lines[i]) else {
                break;
            };
            let m = c.get(2).map(|m| m.as_str()).unwrap_or("");
            let this_ordered = !m.starts_with(['-', '*', '+']);
            if this_ordered != ordered {
                break;
            }
            let indent = c.get(1).map(|m| m.as_str().len()).unwrap_or(0);
            if indent > 3 {
                break;
            }
            let content = c.get(4).map(|m| m.as_str()).unwrap_or("").to_string();
            let mut item: Vec<String> = vec![content];
            // 是否已经进入本项的嵌套列表（避免给嵌套项的每一项都插一个空行）
            let mut in_nested = false;
            i += 1;
            loop {
                if i >= n {
                    break;
                }
                let l = &lines[i];
                if l.trim().is_empty() {
                    let mut k = i;
                    while k < n && lines[k].trim().is_empty() {
                        k += 1;
                    }
                    if k >= n {
                        i = k;
                        break;
                    }
                    let nxt = &lines[k];
                    if let Some(nc) = re_list_marker().captures(nxt) {
                        let ni = nc.get(1).map(|m| m.as_str().len()).unwrap_or(0);
                        if ni <= 3 {
                            let nm = nc.get(2).map(|m| m.as_str()).unwrap_or("");
                            let no = !nm.starts_with(['-', '*', '+']);
                            // 只有空行后仍是**同类型**列表项才算松散；
                            // 换类型是新列表，上一张表保持紧凑
                            if no == ordered {
                                list_loose = true;
                            }
                            i = k;
                            break;
                        }
                    }
                    if re_continuation().is_match(nxt) {
                        // 空行后接缩进内容：属于本项，整表变松散
                        list_loose = true;
                        item.push(String::new());
                        i = k;
                        continue;
                    }
                    i = k;
                    break;
                }
                if let Some(nc) = re_list_marker().captures(l) {
                    let ni = nc.get(1).map(|m| m.as_str().len()).unwrap_or(0);
                    if ni <= 3 {
                        let nm = nc.get(2).map(|m| m.as_str()).unwrap_or("");
                        let no = !nm.starts_with(['-', '*', '+']);
                        if no == ordered || ni == 0 {
                            break;
                        }
                        // 0..3 空格缩进的异类标记不足以开启新列表，按惰性续行处理
                        item.push(l.trim_end().to_string());
                        i += 1;
                        continue;
                    }
                }
                let ind = indent_of(l);
                if ind >= 4 {
                    let stripped = strip_indent(l, 4);
                    // 缩进 >=4 且本身是列表标记 = 嵌套列表：先插入一个空行，
                    // 让 blocks() 把前面的段落和这张子列表分成两个块
                    if re_list_marker().is_match(&stripped) && !in_nested {
                        item.push(String::new());
                    }
                    in_nested = true;
                    item.push(stripped);
                    i += 1;
                    continue;
                }
                in_nested = false;
                item.push(l.trim_end().to_string());
                i += 1;
            }
            items.push(item);
            if i >= n {
                break;
            }
            let Some(c2) = re_list_marker().captures(&lines[i]) else {
                break;
            };
            let m2 = c2.get(2).map(|m| m.as_str()).unwrap_or("");
            if !m2.starts_with(['-', '*', '+']) != ordered {
                break;
            }
        }
        let tight = !list_loose;
        let mut parts: Vec<String> = Vec::new();
        let mut any_task = false;
        for item in &items {
            let mut blocks = self.blocks(item);
            // 任务列表只在紧凑项里识别（松散项的第一段是 <p>，原实现不认）
            let mut task: Option<bool> = None;
            // python-markdown 的 task_list 只处理无序列表
            if tight && !ordered {
                if let Some(Block::Para(t)) = blocks.first_mut() {
                    if let Some(c) = re_task_item().captures(t) {
                        task = Some(c.get(1).map(|m| m.as_str().eq_ignore_ascii_case("x")).unwrap_or(false));
                        *t = t[c.get(0).map(|m| m.len()).unwrap_or(0)..].to_string();
                    }
                }
            }
            if task.is_some() {
                any_task = true;
            }
            let cls = if task.is_some() { " class=\"task-list-item\"" } else { "" };
            let box_ = task_box(task);
            if tight {
                let mut inner = String::new();
                for b in blocks.iter() {
                    match b {
                        Block::Para(t) => {
                            if inner.is_empty() {
                                inner.push_str(&box_);
                            }
                            inner.push_str(&self.inline(t));
                        }
                        Block::Html(h) => inner.push_str(h),
                    }
                }
                if blocks.len() == 1 && matches!(blocks.first(), Some(Block::Para(_))) {
                    parts.push(format!("<li{}>{}</li>", cls, inner));
                } else {
                    parts.push(format!("<li{}>{}\n</li>", cls, inner));
                }
            } else if blocks.is_empty() {
                parts.push(format!("<li{}></li>", cls));
            } else {
                let inner = blocks
                    .drain(..)
                    .map(|b| b.html(self))
                    .collect::<Vec<_>>()
                    .join("\n");
                parts.push(format!("<li{}>\n{}\n</li>", cls, inner));
            }
        }
        let tag = if ordered { "ol" } else { "ul" };
        let cls = if any_task {
            " class=\"contains-task-list\""
        } else {
            ""
        };
        (
            format!("<{}{}>\n{}\n</{}>", tag, cls, parts.join("\n"), tag),
            i,
        )
    }

    fn parse_table(&mut self, lines: &[String], start: usize, cute: Option<(&str, &str)>) -> (String, usize) {
        let header = split_row(&lines[start]);
        // 分隔行（start+1）决定每列对齐：|:--|:-:|--:| 依次是左 / 居中 / 右。
        // 老实现直接 i = start + 2 把这一行整行跳过，所以对齐一直没生效。
        let aligns: Vec<Align> = if start + 1 < lines.len() {
            split_row(&lines[start + 1])
                .iter()
                .map(|c| parse_align(c).unwrap_or(Align::None))
                .collect()
        } else {
            Vec::new()
        };
        let mut rows: Vec<TableRow> = Vec::new();
        rows.push(TableRow {
            cells: header
                .iter()
                .enumerate()
                .map(|(ci, c)| TableCell {
                    raw: c.trim().to_string(),
                    text: self.inline(c.trim()),
                    rowspan: 1,
                    colspan: 1,
                    keep: true,
                    align: aligns.get(ci).copied().unwrap_or(Align::None),
                })
                .collect(),
            header: true,
            kept: Vec::new(),
        });
        let mut i = start + 2;
        while i < lines.len() {
            let l = &lines[i];
            if l.trim().is_empty() || !l.contains('|') {
                break;
            }
            let mut cells = split_row(l);
            while cells.len() < header.len() {
                cells.push(String::new());
            }
            cells.truncate(header.len());
            rows.push(TableRow {
                cells: cells
                    .iter()
                    .enumerate()
                    .map(|(ci, c)| TableCell {
                        raw: c.trim().to_string(),
                        text: self.inline(c.trim()),
                        rowspan: 1,
                        colspan: 1,
                        keep: true,
                        align: aligns.get(ci).copied().unwrap_or(Align::None),
                    })
                    .collect(),
                header: false,
                kept: Vec::new(),
            });
            i += 1;
        }
        // 合并 ^（向上 rowspan）/ <（向左 colspan）
        let mut occupy_until: HashMap<usize, usize> = HashMap::new();
        let mut grid: Vec<HashMap<usize, (usize, usize)>> = Vec::new();
        for r in 0..rows.len() {
            let mut occupied: HashSet<usize> = HashSet::new();
            for (c, last) in occupy_until.iter() {
                if *last >= r {
                    occupied.insert(*c);
                }
            }
            let mut col = 0usize;
            let mut keep: Vec<usize> = Vec::new();
            let mut rowmap: HashMap<usize, (usize, usize)> = HashMap::new();
            let cell_count = rows[r].cells.len();
            for ci in 0..cell_count {
                while occupied.contains(&col) {
                    col += 1;
                }
                let marker = rows[r].cells[ci].raw.trim().to_string();
                if marker == "^" && r > 0 {
                    if let Some(&(pr, pc)) = grid.get(r - 1).and_then(|m| m.get(&col)) {
                        rows[pr].cells[pc].rowspan += 1;
                        occupy_until.insert(col, r);
                        rowmap.insert(col, (pr, pc));
                        rows[r].cells[ci].keep = false;
                        col += 1;
                        continue;
                    }
                } else if marker == "<" && !keep.is_empty() {
                    let prev = *keep.last().unwrap_or(&ci);
                    rows[r].cells[prev].colspan += 1;
                    rows[r].cells[ci].keep = false;
                    col += 1;
                    continue;
                }
                keep.push(ci);
                rowmap.insert(col, (r, ci));
                occupy_until.insert(col, r);
                rows[r].cells[ci].keep = true;
                col += 1;
            }
            rows[r].kept = keep;
            grid.push(rowmap);
        }
        let mut ncols = 0usize;
        for row in &rows {
            let mut span = 0usize;
            for &ci in &row.kept {
                let cell = &row.cells[ci];
                if cell.rowspan > 1 {
                    continue;
                }
                span += cell.colspan;
            }
            ncols = ncols.max(span);
        }
        let mut s = String::new();
        if let Some((style, _)) = cute {
            s.push_str(&format!("<div class=\"cute-table cute-table-{}\"><table>\n", safe_name(style)));
        } else {
            s.push_str("<table>\n");
        }
        if let Some((_, caption)) = cute {
            if !caption.is_empty() {
                s.push_str(&format!("<caption>{}</caption>", esc_text(caption)));
            }
        }
        if ncols > 0 {
            s.push_str("<colgroup>");
            for _ in 0..ncols {
                s.push_str("<col>");
            }
            s.push_str("</colgroup>");
        }
        s.push_str("<thead>\n");
        for row in &rows {
            if !row.header {
                continue;
            }
            s.push_str("<tr>\n");
            for &ci in &row.kept {
                let cell = &row.cells[ci];
                s.push_str(&format!("<th{}>{}</th>\n", span_attrs(cell), cell.text));
            }
            s.push_str("</tr>\n");
        }
        s.push_str("</thead>\n");
        if rows.iter().any(|r| !r.header) {
            s.push_str("<tbody>\n");
            for row in &rows {
                if row.header {
                    continue;
                }
                s.push_str("<tr>\n");
                for &ci in &row.kept {
                    let cell = &row.cells[ci];
                    s.push_str(&format!("<td{}>{}</td>\n", span_attrs(cell), cell.text));
                }
                s.push_str("</tr>\n");
            }
            s.push_str("</tbody>\n");
        }
        s.push_str("</table>");
        if cute.is_some() {
            s.push_str("\n</div>");
        }
        (s, i - start)
    }

    fn parse_deflist(&mut self, lines: &[String], start: usize) -> (String, usize) {
        let n = lines.len();
        let mut i = start;
        let mut out = String::from("<dl>\n");
        while i < n {
            let term = lines[i].trim().to_string();
            if term.is_empty() || i + 1 >= n || !is_def_line(&lines[i + 1]) {
                break;
            }
            out.push_str(&format!("<dt>{}</dt>\n", self.inline(&term)));
            i += 1;
            while i < n && is_def_line(&lines[i]) {
                let Some(c) = re_def_line().captures(&lines[i]) else {
                    break;
                };
                let first = c.get(1).map(|m| m.as_str()).unwrap_or("").to_string();
                let mut body: Vec<String> = vec![first];
                i += 1;
                while i < n {
                    if lines[i].trim().is_empty() {
                        let mut k = i;
                        while k < n && lines[k].trim().is_empty() {
                            k += 1;
                        }
                        if k < n && re_continuation().is_match(&lines[k]) {
                            body.push(String::new());
                            i += 1;
                            continue;
                        }
                        break;
                    }
                    if re_continuation().is_match(&lines[i]) {
                        body.push(strip_indent(&lines[i], 4));
                        i += 1;
                        continue;
                    }
                    // 定义项内的普通软换行：直到空行、下一个 ": 定义" 或新的块级构造
                    if is_def_line(&lines[i]) || def_cont_stop(&lines[i]) {
                        break;
                    }
                    body.push(lines[i].clone());
                    i += 1;
                }
                let blocks = self.blocks(&body);
                if blocks.len() == 1 {
                    if let Some(Block::Para(t)) = blocks.first() {
                        out.push_str(&format!("<dd>{}</dd>\n", self.inline(t)));
                        continue;
                    }
                }
                let inner = blocks
                    .into_iter()
                    .map(|b| b.html(self))
                    .collect::<Vec<_>>()
                    .join("\n");
                out.push_str(&format!("<dd>\n{}\n</dd>\n", inner));
            }
            if i >= n {
                break;
            }
            // python-markdown 的定义列表允许词条之间空一行，仍属同一个 <dl>
            let mut k = i;
            while k < n && lines[k].trim().is_empty() {
                k += 1;
            }
            if k + 1 < n && !lines[k].trim().is_empty() && is_def_line(&lines[k + 1]) {
                i = k;
                continue;
            }
            break;
        }
        out.push_str("</dl>");
        (out, i)
    }

    /// 词条已在上一段里（python-markdown 的 looselist 状态）：
    /// 定义内容始终包 <p>，定义项之间允许空行。
    fn parse_deflist_loose(&mut self, lines: &[String], start: usize, terms: &[String]) -> (String, usize) {
        let n = lines.len();
        let mut i = start;
        let mut out = String::from("<dl>\n");
        for t in terms {
            let t = t.trim();
            if !t.is_empty() {
                out.push_str(&format!("<dt>{}</dt>\n", self.inline(t)));
            }
        }
        while i < n && is_def_line(&lines[i]) {
            let Some(c) = re_def_line().captures(&lines[i]) else {
                break;
            };
            let first = c.get(1).map(|m| m.as_str()).unwrap_or("").to_string();
            let mut body: Vec<String> = vec![first];
            i += 1;
            while i < n {
                if lines[i].trim().is_empty() {
                    let mut k = i;
                    while k < n && lines[k].trim().is_empty() {
                        k += 1;
                    }
                    if k < n && re_continuation().is_match(&lines[k]) {
                        body.push(String::new());
                        i += 1;
                        continue;
                    }
                    break;
                }
                if re_continuation().is_match(&lines[i]) {
                    body.push(strip_indent(&lines[i], 4));
                    i += 1;
                    continue;
                }
                // 定义项内的普通软换行
                if is_def_line(&lines[i]) || def_cont_stop(&lines[i]) {
                    break;
                }
                body.push(lines[i].clone());
                i += 1;
            }
            let blocks = self.blocks(&body);
            let inner = blocks
                .into_iter()
                .map(|b| match b {
                    Block::Para(t) => format!("<p>{}</p>", self.inline(&t)),
                    Block::Html(h) => h,
                })
                .collect::<Vec<_>>()
                .join("\n");
            out.push_str(&format!("<dd>\n{}\n</dd>\n", inner));
            while i < n && lines[i].trim().is_empty() {
                i += 1;
            }
        }
        out.push_str("</dl>");
        (out, i)
    }

    // ---------------- 行内渲染 ----------------
    fn inline(&mut self, text: &str) -> String {
        let mut chars: Vec<char> = Vec::new();
        let src: Vec<char> = text.chars().collect();
        let mut i = 0usize;
        while i < src.len() {
            if src[i] == '\n' {
                let mut k = 0usize;
                while chars.len() > k && chars[chars.len() - 1 - k] == ' ' {
                    k += 1;
                }
                if k >= 2 {
                    // 行尾两个及以上空格 = 硬换行（多余空格保留）
                    chars.truncate(chars.len() - 2);
                    chars.push('<');
                    chars.extend("br>\n".chars());
                } else {
                    // 普通软换行保留换行符
                    chars.push('\n');
                }
                i += 1;
                continue;
            }
            chars.push(src[i]);
            i += 1;
        }
        self.inline_chars(&chars)
    }

    fn inline_chars(&mut self, s: &[char]) -> String {
        let n = s.len();
        let mut out = String::new();
        let mut i = 0usize;
        while i < n {
            let c = s[i];
            if c == '\\' && i + 1 < n && is_escape_char(s[i + 1]) {
                out.push(s[i + 1]);
                i += 2;
                continue;
            }
            if c >= '\u{E000}' && c <= '\u{E009}' {
                out.push(c);
                i += 1;
                continue;
            }
            if c == '<' {
                if let Some((html, used)) = self.parse_angle(s, i) {
                    out.push_str(&html);
                    i += used;
                    continue;
                }
                out.push_str("&lt;");
                i += 1;
                continue;
            }
            if c == '&' {
                if let Some(used) = entity_len(s, i) {
                    out.extend(&s[i..i + used]);
                    i += used;
                    continue;
                }
                out.push_str("&amp;");
                i += 1;
                continue;
            }
            if c == '!' && i + 1 < n && s[i + 1] == '[' {
                if let Some((html, used)) = self.parse_link(s, i, true) {
                    out.push_str(&html);
                    i += used;
                    continue;
                }
            }
            if c == '[' {
                if i + 1 < n && s[i + 1] == '^' {
                    if let Some((html, used)) = self.footnote_ref(s, i) {
                        out.push_str(&html);
                        i += used;
                        continue;
                    }
                }
                if let Some((html, used)) = self.parse_link(s, i, false) {
                    out.push_str(&html);
                    i += used;
                    continue;
                }
            }
            if c == '*' || c == '_' {
                if let Some((html, used)) = self.emphasis(s, i) {
                    out.push_str(&html);
                    i += used;
                    continue;
                }
            }
            match c {
                '>' => out.push_str("&gt;"),
                '"' => out.push('"'),
                _ => out.push(c),
            }
            i += 1;
        }
        out
    }

    fn parse_angle(&mut self, s: &[char], i: usize) -> Option<(String, usize)> {
        let n = s.len();
        if i + 1 < n && s[i + 1] == '!' {
            if i + 3 < n && s[i + 2] == '-' && s[i + 3] == '-' {
                let mut j = i + 4;
                while j + 2 < n {
                    if s[j] == '-' && s[j + 1] == '-' && s[j + 2] == '>' {
                        return Some((String::new(), j + 3 - i));
                    }
                    j += 1;
                }
                return None;
            }
        }
        let mut j = i + 1;
        while j < n && s[j] != '>' && s[j] != '\n' {
            j += 1;
        }
        if j >= n || s[j] != '>' {
            return None;
        }
        let inner: String = s[i + 1..j].iter().collect();
        if inner.starts_with("http://")
            || inner.starts_with("https://")
            || inner.to_lowercase().starts_with("mailto:")
        {
            let (href, text) = if inner.to_lowercase().starts_with("mailto:") {
                (inner.clone(), inner[7..].to_string())
            } else {
                (inner.clone(), inner.clone())
            };
            return Some((
                format!("<a href=\"{}\">{}</a>", href, esc_text(&text)),
                j + 1 - i,
            ));
        }
        if is_email(&inner) {
            return Some((
                format!("<a href=\"mailto:{}\">{}</a>", inner, esc_text(&inner)),
                j + 1 - i,
            ));
        }
        if is_tag(&inner) {
            return Some((format!("<{}>", inner), j + 1 - i));
        }
        None
    }

    fn parse_link(&mut self, s: &[char], i: usize, image: bool) -> Option<(String, usize)> {
        let n = s.len();
        let start = if image { i + 1 } else { i };
        let close = find_bracket(s, start)?;
        let text: String = s[start + 1..close].iter().collect();
        let mut j = close + 1;
        if j < n && s[j] == '(' {
            j += 1;
            while j < n && (s[j] == ' ' || s[j] == '\t') {
                j += 1;
            }
            let mut url = String::new();
            if j < n && s[j] == '<' {
                j += 1;
                while j < n && s[j] != '>' && s[j] != '\n' {
                    url.push(s[j]);
                    j += 1;
                }
                if j < n && s[j] == '>' {
                    j += 1;
                }
            } else {
                let mut depth = 0i32;
                while j < n {
                    let c = s[j];
                    if c == '\\' && j + 1 < n {
                        url.push(s[j + 1]);
                        j += 2;
                        continue;
                    }
                    if c == '(' {
                        depth += 1;
                        url.push(c);
                        j += 1;
                        continue;
                    }
                    if c == ')' {
                        if depth == 0 {
                            break;
                        }
                        depth -= 1;
                        url.push(c);
                        j += 1;
                        continue;
                    }
                    if c.is_whitespace() {
                        break;
                    }
                    url.push(c);
                    j += 1;
                }
            }
            while j < n && (s[j] == ' ' || s[j] == '\t') {
                j += 1;
            }
            let mut title: Option<String> = None;
            if j < n && (s[j] == '"' || s[j] == '\'' || s[j] == '(') {
                let q = s[j];
                let endq = if q == '(' { ')' } else { q };
                j += 1;
                let mut t = String::new();
                while j < n && s[j] != endq {
                    t.push(s[j]);
                    j += 1;
                }
                if j < n {
                    j += 1;
                }
                title = Some(t);
                while j < n && (s[j] == ' ' || s[j] == '\t') {
                    j += 1;
                }
            }
            if j < n && s[j] == ')' {
                j += 1;
            } else {
                return None;
            }
            return Some((self.link_html(&text, &url, title.as_deref(), image), j - i));
        }
        if j < n && s[j] == '[' {
            let end = find_bracket(s, j)?;
            let id: String = s[j + 1..end].iter().collect();
            let key = if id.trim().is_empty() {
                text.to_lowercase()
            } else {
                id.trim().to_lowercase()
            };
            if let Some((url, title)) = self.refs.get(&key).cloned() {
                return Some((self.link_html(&text, &url, title.as_deref(), image), end + 1 - i));
            }
            return None;
        }
        let key = text.to_lowercase();
        if let Some((url, title)) = self.refs.get(&key).cloned() {
            return Some((self.link_html(&text, &url, title.as_deref(), image), close + 1 - i));
        }
        None
    }

    fn link_html(&mut self, text: &str, url: &str, title: Option<&str>, image: bool) -> String {
        // python-markdown 的 html 序列化器把「属性值 == 属性名」写成布尔属性，
        // 例如 alt="alt" 会输出成裸的 alt，净化时被当作空值丢掉。这里照做。
        let bool_attr = |name: &str, val: &str| -> String {
            if val == name {
                format!(" {}", name)
            } else {
                format!(" {}=\"{}\"", name, esc_attr(val))
            }
        };
        if image {
            let mut s = format!("<img{}{}", bool_attr("alt", text), bool_attr("src", url));
            if let Some(t) = title {
                s.push_str(&format!(" title=\"{}\"", esc_attr(t)));
            }
            s.push('>');
            return s;
        }
        let inner = self.inline_chars(&text.chars().collect::<Vec<_>>());
        let mut s = format!("<a href=\"{}\">", esc_attr(url));
        if let Some(t) = title {
            s = format!("<a href=\"{}\" title=\"{}\">", esc_attr(url), esc_attr(t));
        }
        s.push_str(&inner);
        s.push_str("</a>");
        s
    }

    fn footnote_ref(&mut self, s: &[char], i: usize) -> Option<(String, usize)> {
        let close = find_bracket(s, i)?;
        let label: String = s[i + 2..close].iter().collect();
        if !self.foot_defs.contains_key(&label) {
            return None;
        }
        let count = self.foot_counts.entry(label.clone()).or_insert(0);
        *count += 1;
        let first = *count == 1;
        let num = if let Some(n) = self.foot_nums.get(&label) {
            *n
        } else {
            self.foot_used.push(label.clone());
            let n = self.foot_used.len();
            self.foot_nums.insert(label.clone(), n);
            n
        };
        let id = if first {
            format!(" id=\"fnref:{}\"", label)
        } else {
            String::new()
        };
        Some((
            format!(
                "<sup{}><a class=\"footnote-ref\" href=\"#fn:{}\">{}</a></sup>",
                id, label, num
            ),
            close + 1 - i,
        ))
    }

    /// 强调/加粗：完整复刻 python-markdown 的 AsteriskProcessor / UnderscoreProcessor。
    ///
    /// Python 侧对每个星号位置按固定优先级尝试 5 条正则（\* 与 _ 各一套），
    /// 命中的元素内部只允许「优先级更低」（index 更大）的模式继续嵌套，
    /// 因此像 "**a *b* c**" 这种常见写法能正确嵌套，而畸形星号串也会
    /// 和 Python 一样产出畸形但一致的嵌套结构。
    fn emphasis(&mut self, s: &[char], i: usize) -> Option<(String, usize)> {
        let c = s[i];
        if c != '*' && c != '_' {
            return None;
        }
        // NOT_STRONG：两侧都是空白/边界的一到三个星号按字面输出
        if not_strong_char(s, i) {
            return None;
        }
        let mut run = 1usize;
        while i + run < s.len() && s[i + run] == c && run < 3 {
            run += 1;
        }
        let before_blank = i == 0 || s[i - 1].is_whitespace();
        let after_blank = i + run >= s.len() || s[i + run].is_whitespace();
        if before_blank && after_blank {
            return None;
        }
        for index in 0..5usize {
            if let Some(m) = match_emph(s, i, c, index) {
                let used = m.end - i;
                if used == 0 {
                    continue;
                }
                let html = self.build_emph(s, c, &m);
                return Some((html, used));
            }
        }
        None
    }

    /// 按 Python 的 build_single / build_double / build_double2 组装元素。
    fn build_emph(&mut self, s: &[char], c: char, m: &EmphMatch) -> String {
        match m.builder {
            1 => {
                // 双层：外层 tag1，内层 tag2 只包 group2，group3 接在内层之后
                let inner = self.emph_sub(s, m.g2.0, m.g2.1, c, m.index);
                let tail = self.emph_sub(s, m.g3.0, m.g3.1, c, m.index);
                format!(
                    "<{0}><{1}>{2}</{1}>{3}</{0}>",
                    m.tag1, m.tag2, inner, tail
                )
            }
            2 => {
                // double2：group2 直接进外层，group3 进末尾的内层
                let first = self.emph_sub(s, m.g2.0, m.g2.1, c, m.index);
                let second = self.emph_sub(s, m.g3.0, m.g3.1, c, m.index);
                format!(
                    "<{0}>{1}<{2}>{3}</{2}></{0}>",
                    m.tag1, first, m.tag2, second
                )
            }
            _ => {
                let inner = self.emph_sub(s, m.g2.0, m.g2.1, c, m.index);
                format!("<{}>{}</{}>", m.tag1, inner, m.tag1)
            }
        }
    }

    /// Python 的 parse_sub_patterns：只尝试优先级低于父级（index 更大）的模式，
    /// 其余文本照常走行内渲染（链接、实体、转义仍然生效）。
    fn emph_sub(&mut self, s: &[char], from: usize, to: usize, c: char, parent: usize) -> String {
        let data = if from < to && to <= s.len() { &s[from..to] } else { &[] };
        let n = data.len();
        let mut out = String::new();
        let mut pos = 0usize;
        let mut text_start = 0usize;
        while pos < n {
            if data[pos] == c && !not_strong_char(data, pos) {
                let mut hit: Option<EmphMatch> = None;
                for index in (parent + 1)..5usize {
                    if let Some(m) = match_emph(data, pos, c, index) {
                        if m.end > pos {
                            hit = Some(m);
                            break;
                        }
                    }
                }
                if let Some(m) = hit {
                    if text_start < pos {
                        out.push_str(&self.inline_chars(&data[text_start..pos]));
                    }
                    out.push_str(&self.build_emph(data, c, &m));
                    pos = m.end;
                    text_start = pos;
                    continue;
                }
            }
            pos += 1;
        }
        if text_start < n {
            out.push_str(&self.inline_chars(&data[text_start..]));
        }
        out
    }
}

/// 一次强调匹配的结果：分组区间 + 用哪套构建方式 + 命中的模式序号。
struct EmphMatch {
    end: usize,
    g2: (usize, usize),
    g3: (usize, usize),
    builder: u8,
    tag1: &'static str,
    tag2: &'static str,
    index: usize,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// 把 Python 的 5 条强调正则改写成锚定匹配（regex crate 不支持反向引用）。
/// NOT_STRONG_RE 覆盖的星号/下划线：两侧是空白或文本边界、连续 1 到 3 个。
/// Python 会先把这些串替换成占位符，因此它们不能再参与强调配对。
fn not_strong_char(s: &[char], j: usize) -> bool {
    let n = s.len();
    if j >= n || (s[j] != '*' && s[j] != '_') {
        return false;
    }
    let c = s[j];
    let mut start = j;
    while start > 0 && s[start - 1] == c {
        start -= 1;
    }
    let mut end = j + 1;
    while end < n && s[end] == c {
        end += 1;
    }
    if end - start > 3 {
        return false;
    }
    let before = start == 0 || s[start - 1].is_whitespace();
    let after = end >= n || s[end].is_whitespace();
    before && after
}

/// 这个位置是否真的是可用于配对的标记（排除被 NOT_STRONG 保护掉的串）。
fn is_mark(s: &[char], k: usize, c: char) -> bool {
    k < s.len() && s[k] == c && !not_strong_char(s, k)
}

fn match_emph(s: &[char], pos: usize, c: char, index: usize) -> Option<EmphMatch> {
    let n = s.len();
    if pos >= n || !is_mark(s, pos, c) {
        return None;
    }
    if c == '*' {
        match index {
            // EM_STRONG_RE: (\*)\1{2}(.+?)\1(.*?)\1{2}
            0 => {
                if pos + 2 >= n || !is_mark(s, pos + 1, c) || !is_mark(s, pos + 2, c) {
                    return None;
                }
                let mut p = pos + 3;
                while p < n {
                    // group2 至少一个字符，随后一个单独的星号作分隔
                    if p > pos + 3 && is_mark(s, p, c) {
                        let mut q = p + 1;
                        while q + 1 < n {
                            if is_mark(s, q, c) && is_mark(s, q + 1, c) {
                                return Some(EmphMatch {
                                    end: q + 2,
                                    g2: (pos + 3, p),
                                    g3: (p + 1, q),
                                    builder: 1,
                                    tag1: "strong",
                                    tag2: "em",
                                    index,
                                });
                            }
                            q += 1;
                        }
                    }
                    p += 1;
                }
                None
            }
            // STRONG_EM_RE: (\*)\1{2}(.+?)\1{2}(.*?)\1
            1 => {
                if pos + 2 >= n || !is_mark(s, pos + 1, c) || !is_mark(s, pos + 2, c) {
                    return None;
                }
                let mut p = pos + 3;
                while p < n {
                    if p > pos + 3 && is_mark(s, p, c) && p + 1 < n && is_mark(s, p + 1, c) {
                        let mut q = p + 2;
                        while q < n {
                            if is_mark(s, q, c) {
                                return Some(EmphMatch {
                                    end: q + 1,
                                    g2: (pos + 3, p),
                                    g3: (p + 2, q),
                                    builder: 1,
                                    tag1: "em",
                                    tag2: "strong",
                                    index,
                                });
                            }
                            q += 1;
                        }
                    }
                    p += 1;
                }
                None
            }
            // STRONG_EM3_RE: (\*)\1(?!\1)([^*]+?)\1(?!\1)(.+?)\1{3}
            2 => {
                if pos + 1 >= n || !is_mark(s, pos + 1, c) {
                    return None;
                }
                if pos + 2 < n && is_mark(s, pos + 2, c) {
                    return None;
                }
                let mut p = pos + 2;
                while p < n && !is_mark(s, p, c) {
                    p += 1;
                }
                if p >= n || p == pos + 2 {
                    return None;
                }
                if p + 1 < n && is_mark(s, p + 1, c) {
                    return None;
                }
                let mut q = p + 2;
                while q + 2 < n {
                    if is_mark(s, q, c) && is_mark(s, q + 1, c) && is_mark(s, q + 2, c) {
                        return Some(EmphMatch {
                            end: q + 3,
                            g2: (pos + 2, p),
                            g3: (p + 1, q),
                            builder: 2,
                            tag1: "strong",
                            tag2: "em",
                            index,
                        });
                    }
                    q += 1;
                }
                None
            }
            // STRONG_RE: (\*{2})(.+?)\1
            3 => {
                if pos + 1 >= n || !is_mark(s, pos + 1, c) {
                    return None;
                }
                let mut q = pos + 3;
                while q + 1 < n {
                    if is_mark(s, q, c) && is_mark(s, q + 1, c) {
                        return Some(EmphMatch {
                            end: q + 2,
                            g2: (pos + 2, q),
                            g3: (0, 0),
                            builder: 0,
                            tag1: "strong",
                            tag2: "",
                            index,
                        });
                    }
                    q += 1;
                }
                None
            }
            // EMPHASIS_RE: (\*)([^*]+)\1
            _ => {
                let mut j = pos + 1;
                while j < n && !is_mark(s, j, c) {
                    j += 1;
                }
                if j >= n || j == pos + 1 {
                    return None;
                }
                Some(EmphMatch {
                    end: j + 1,
                    g2: (pos + 1, j),
                    g3: (0, 0),
                    builder: 0,
                    tag1: "em",
                    tag2: "",
                    index,
                })
            }
        }
    } else {
        match index {
            // EM_STRONG2_RE / STRONG_EM2_RE 与星号版结构相同
            0 | 1 => {
                if pos + 2 >= n || !is_mark(s, pos + 1, c) || !is_mark(s, pos + 2, c) {
                    return None;
                }
                let mut p = pos + 3;
                while p < n {
                    let ok = if index == 0 {
                        p > pos + 3 && is_mark(s, p, c)
                    } else {
                        p > pos + 3 && is_mark(s, p, c) && p + 1 < n && is_mark(s, p + 1, c)
                    };
                    if ok {
                        let start = if index == 0 { p + 1 } else { p + 2 };
                        let mut q = start;
                        while q < n {
                            let close = if index == 0 {
                                q + 1 < n && is_mark(s, q, c) && is_mark(s, q + 1, c)
                            } else {
                                is_mark(s, q, c)
                            };
                            if close {
                                let end = if index == 0 { q + 2 } else { q + 1 };
                                return Some(EmphMatch {
                                    end,
                                    g2: (pos + 3, p),
                                    g3: (start, q),
                                    builder: 1,
                                    tag1: if index == 0 { "strong" } else { "em" },
                                    tag2: if index == 0 { "em" } else { "strong" },
                                    index,
                                });
                            }
                            q += 1;
                        }
                    }
                    p += 1;
                }
                None
            }
            // SMART_STRONG_EM_RE: (?<!\w)(_)\1(?!\1)(.+?)(?<!\w)\1(?!\1)(.+?)\1{3}(?!\w)
            2 => {
                if pos > 0 && is_word(s[pos - 1]) {
                    return None;
                }
                if pos + 1 < n && is_mark(s, pos + 1, c) {
                    return None;
                }
                let mut p = pos + 2;
                while p + 1 < n {
                    if is_mark(s, p, c) && !is_word(s[p - 1]) && !is_mark(s, p + 1, c) {
                        let mut q = p + 2;
                        while q + 2 < n {
                            if is_mark(s, q, c)
                                && is_mark(s, q + 1, c)
                                && is_mark(s, q + 2, c)
                                && (q + 3 >= n || !is_word(s[q + 3]))
                            {
                                return Some(EmphMatch {
                                    end: q + 3,
                                    g2: (pos + 1, p),
                                    g3: (p + 1, q),
                                    builder: 2,
                                    tag1: "strong",
                                    tag2: "em",
                                    index,
                                });
                            }
                            q += 1;
                        }
                    }
                    p += 1;
                }
                None
            }
            // SMART_STRONG_RE: (?<!\w)(_{2})(?!_)(.+?)(?<!_)\1(?!\w)
            3 => {
                if pos > 0 && is_word(s[pos - 1]) {
                    return None;
                }
                if !is_mark(s, pos + 1, c) {
                    return None;
                }
                if pos + 2 < n && is_mark(s, pos + 2, c) {
                    return None;
                }
                let mut q = pos + 3;
                while q + 1 < n {
                    if is_mark(s, q, c)
                        && is_mark(s, q + 1, c)
                        && !is_mark(s, q - 1, c)
                        && (q + 2 >= n || !is_word(s[q + 2]))
                    {
                        return Some(EmphMatch {
                            end: q + 2,
                            g2: (pos + 2, q),
                            g3: (0, 0),
                            builder: 0,
                            tag1: "strong",
                            tag2: "",
                            index,
                        });
                    }
                    q += 1;
                }
                None
            }
            // SMART_EMPHASIS_RE: (?<!\w)(_)(?!_)(.+?)(?<!_)\1(?!\w)
            _ => {
                if pos > 0 && is_word(s[pos - 1]) {
                    return None;
                }
                if pos + 1 < n && is_mark(s, pos + 1, c) {
                    return None;
                }
                let mut q = pos + 2;
                while q < n {
                    if is_mark(s, q, c) && !is_mark(s, q - 1, c) && (q + 1 >= n || !is_word(s[q + 1])) {
                        return Some(EmphMatch {
                            end: q + 1,
                            g2: (pos + 1, q),
                            g3: (0, 0),
                            builder: 0,
                            tag1: "em",
                            tag2: "",
                            index,
                        });
                    }
                    q += 1;
                }
                None
            }
        }
    }
}

fn task_box(task: Option<bool>) -> String {
    match task {
        Some(false) => "<input type=\"checkbox\" disabled>".to_string(),
        Some(true) => "<input type=\"checkbox\" disabled checked>".to_string(),
        None => String::new(),
    }
}

fn heading_html(level: usize, text: &str, id: Option<&str>, classes: &[String], p: &mut Parser) -> String {
    let inner = p.inline(text);
    let mut attrs = String::new();
    if !classes.is_empty() {
        attrs.push_str(&format!(" class=\"{}\"", classes.join(" ")));
    }
    if let Some(id) = id {
        attrs.push_str(&format!(" id=\"{}\"", esc_attr(id)));
    }
    format!("<h{}{}>{}</h{}>", level, attrs, inner, level)
}

/// 表格列对齐（GFM 分隔行 |:--|:-:|--:| 解析出来的）
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Align {
    #[default]
    None,
    Left,
    Center,
    Right,
}

/// 解析分隔行里的单个单元格：":" 开头 = 左对齐，":" 结尾 = 右对齐，两头都有 = 居中。
/// 不合法（没有横线、含别的字符）返回 None，整列按默认（左）处理。
fn parse_align(cell: &str) -> Option<Align> {
    let t = cell.trim();
    if t.is_empty() {
        return None;
    }
    let left = t.starts_with(':');
    let right = t.ends_with(':');
    let core = t.trim_start_matches(':').trim_end_matches(':');
    if core.is_empty() || !core.chars().all(|c| c == '-') {
        return None;
    }
    Some(match (left, right) {
        (true, true) => Align::Center,
        (false, true) => Align::Right,
        (true, false) => Align::Left,
        (false, false) => Align::None,
    })
}

struct TableCell {
    /// 单元格原始文本（合并标记 ^ / < 判断用，不能拿渲染后的 HTML 比）
    raw: String,
    text: String,
    rowspan: usize,
    colspan: usize,
    keep: bool,
    /// 列对齐。输出成 class="md-ta-xxx"，由 style.css 落成 text-align
    /// （不能直接写 style：净化白名单只放行 class / align / rowspan / colspan）
    align: Align,
}
struct TableRow {
    cells: Vec<TableCell>,
    header: bool,
    kept: Vec<usize>,
}

fn span_attrs(cell: &TableCell) -> String {
    let mut s = String::new();
    if cell.colspan > 1 {
        s.push_str(&format!(" colspan=\"{}\"", cell.colspan));
    }
    // 对齐走 class：style 在净化白名单里被剥掉，class="md-ta-*" 落在 md- 前缀白名单内
    match cell.align {
        Align::Left => s.push_str(" class=\"md-ta-left\""),
        Align::Center => s.push_str(" class=\"md-ta-center\""),
        Align::Right => s.push_str(" class=\"md-ta-right\""),
        Align::None => {}
    }
    if cell.rowspan > 1 {
        s.push_str(&format!(" rowspan=\"{}\"", cell.rowspan));
    }
    s
}

fn split_lines_spec(spec: &str, total: usize) -> HashSet<usize> {
    let mut out = HashSet::new();
    for part in spec.split(',') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if part.len() > 1 && part[1..].contains('-') {
            let mut it = part.splitn(2, '-');
            let a = it.next().unwrap_or("").trim().parse::<i64>().ok();
            let b = it.next().unwrap_or("").trim().parse::<i64>().ok();
            if let (Some(mut a), Some(mut b)) = (a, b) {
                if a > b {
                    std::mem::swap(&mut a, &mut b);
                }
                for x in a..=b {
                    if x >= 1 && x <= total as i64 {
                        out.insert(x as usize);
                    }
                }
            }
        } else if let Ok(x) = part.parse::<i64>() {
            if x >= 1 && x <= total as i64 {
                out.insert(x as usize);
            }
        }
    }
    out
}

fn is_quote_line(line: &str) -> bool {
    let t = line.trim_start_matches([' ', '\t']);
    t.starts_with('>')
}

fn collect_quote(lines: &[String], start: usize) -> (Vec<String>, usize) {
    let n = lines.len();
    let mut inner: Vec<String> = Vec::new();
    let mut i = start;
    while i < n {
        let line = &lines[i];
        let t = line.trim_start_matches([' ', '\t']);
        if t.starts_with('>') {
            let rest = &t[1..];
            inner.push(rest.strip_prefix(' ').unwrap_or(rest).to_string());
            i += 1;
            continue;
        }
        if line.trim().is_empty() {
            let mut k = i;
            while k < n && lines[k].trim().is_empty() {
                k += 1;
            }
            if k < n && is_quote_line(&lines[k]) {
                inner.push(String::new());
                i += 1;
                continue;
            }
            break;
        }
        // 懒续行：普通文字并入引用，但新的块级构造应结束引用
        if re_fence_open().is_match(line)
            || re_atx().is_match(line)
            || starts_block_level_tag(line)
            || line.trim_start().starts_with('\u{E004}')
            || line.trim_start().starts_with('\u{E006}')
        {
            break;
        }
        inner.push(line.clone());
        i += 1;
    }
    (inner, i)
}

fn def_cont_stop(line: &str) -> bool {
    re_fence_open().is_match(line)
        || re_atx().is_match(line)
        || re_hr().is_match(line)
        || is_quote_line(line)
        || re_list_marker().is_match(line)
        || starts_block_level_tag(line)
        || line.trim_start().starts_with('\u{E004}')
        || line.trim_start().starts_with('\u{E006}')
}

fn is_def_line(line: &str) -> bool {
    re_def_line().is_match(line)
}
fn re_def_line() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, r"^[ \t]{0,3}:[ \t]+(.*)$")
}

fn is_table_start(line: &str, next: &str) -> bool {
    if !line.contains('|') {
        return false;
    }
    let cells = split_row(next);
    if cells.is_empty() {
        return false;
    }
    let Ok(re) = Regex::new(r"^[ \t]*:?-+:?[ \t]*$") else {
        return false;
    };
    cells.iter().all(|c| re.is_match(c.trim()))
}

fn split_row(line: &str) -> Vec<String> {
    let chars: Vec<char> = line.trim().chars().collect();
    let mut cells: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut in_code = false;
    let mut i = 0usize;
    let n = chars.len();
    let mut started = false;
    while i < n {
        let c = chars[i];
        if c == '\\' && i + 1 < n {
            cur.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if c == '\x60' {
            in_code = !in_code;
            cur.push(c);
            i += 1;
            continue;
        }
        if c == '|' && !in_code {
            if !started && cur.trim().is_empty() {
                started = true;
                cur.clear();
                i += 1;
                continue;
            }
            cells.push(cur.clone());
            cur.clear();
            i += 1;
            started = true;
            continue;
        }
        cur.push(c);
        i += 1;
    }
    if !cur.trim().is_empty() || !cells.is_empty() {
        if !(cur.trim().is_empty() && line.trim_end().ends_with('|')) {
            cells.push(cur);
        }
    }
    cells
}

fn parse_ref_target(rest: &str) -> (String, Option<String>) {
    let rest = rest.trim();
    let mut chars = rest.chars().peekable();
    let mut dest = String::new();
    if rest.starts_with('<') {
        chars.next();
        for c in chars.by_ref() {
            if c == '>' {
                break;
            }
            dest.push(c);
        }
    } else {
        for c in chars.by_ref() {
            if c.is_whitespace() {
                break;
            }
            dest.push(c);
        }
    }
    let tail: String = chars.collect();
    let tail = tail.trim();
    let title = if tail.len() >= 2 {
        let first = tail.chars().next().unwrap_or(' ');
        let last = tail.chars().next_back().unwrap_or(' ');
        if (first == '"' && last == '"') || (first == '\'' && last == '\'') || (first == '(' && last == ')') {
            Some(tail[1..tail.len() - 1].to_string())
        } else {
            None
        }
    } else {
        None
    };
    (dest, title)
}

fn is_email(s: &str) -> bool {
    let re = Regex::new(r"^[^@\s<>]+@[^@\s<>]+\.[^@\s<>]+$").ok();
    re.map(|r| r.is_match(s)).unwrap_or(false)
}

fn is_tag(inner: &str) -> bool {
    // 标签名必须紧跟左尖括号：python-markdown 的 <tag> 规则不允许 "< b >"
    let t = inner;
    if t.is_empty() {
        return false;
    }
    let mut chars = t.chars();
    let first = chars.next().unwrap_or(' ');
    if first == '/' {
        let rest = &t[1..];
        let mut rc = rest.chars();
        let rfirst = rc.next().unwrap_or(' ');
        return rfirst.is_ascii_alphabetic()
            && rest
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c.is_whitespace());
    }
    if !first.is_ascii_alphabetic() {
        return false;
    }
    let rest: String = chars.collect();
    // 名字之后的第一个字符只能是空白、/ 或结束，否则不是合法开标签
    match rest.chars().find(|c| !(c.is_ascii_alphanumeric() || *c == '-')) {
        None => true,
        Some(c) => c.is_whitespace() || c == '/',
    }
}

fn find_bracket(s: &[char], open: usize) -> Option<usize> {
    let mut depth = 0i32;
    let mut j = open;
    while j < s.len() {
        if s[j] == '\\' {
            j += 2;
            continue;
        }
        if s[j] == '[' {
            depth += 1;
        } else if s[j] == ']' {
            depth -= 1;
            if depth == 0 {
                return Some(j);
            }
        } else if s[j] == '\n' {
            return None;
        }
        j += 1;
    }
    None
}

fn entity_len(s: &[char], i: usize) -> Option<usize> {
    let n = s.len();
    let mut j = i + 1;
    if j >= n {
        return None;
    }
    if s[j] == '#' {
        j += 1;
        let hex = j < n && (s[j] == 'x' || s[j] == 'X');
        if hex {
            j += 1;
        }
        let start = j;
        while j < n && (if hex { s[j].is_ascii_hexdigit() } else { s[j].is_ascii_digit() }) {
            j += 1;
        }
        if j > start && j < n && s[j] == ';' {
            return Some(j + 1 - i);
        }
        return None;
    }
    let start = j;
    while j < n && s[j].is_ascii_alphanumeric() {
        j += 1;
    }
    if j > start && j < n && s[j] == ';' {
        return Some(j + 1 - i);
    }
    None
}

// ----------------------------------------------------------------------
// 净化（白名单）
// ----------------------------------------------------------------------
fn re_class_allow() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(
        &R,
        r"^(?:md-[\w-]+|math|math-inline|math-block|katex|katex-display|language-[\w#+.+-]+|line-numbers|contains-task-list|task-list-item|footnote|footnotes|footnote-ref|footnote-backref|epigraph|has-source|cute-table|cute-table-tuack|cute-table-three|invisible)$",
    )
}
fn re_footnote_id() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, r"^(?:user-content-)?fn(?:ref)?[-:][\w.-]+$")
}
fn re_heading_id() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, r"^h-[\w.-]{1,80}$")
}
fn re_url_proto() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    rx(&R, r"^(?i)(https?:|mailto:|#|/|\.\.?/)")
}

fn safe_tags(tag: &str) -> bool {
    matches!(
        tag,
        "p" | "br" | "strong" | "b" | "em" | "i" | "del" | "s" | "u" | "code" | "pre"
            | "blockquote" | "ul" | "ol" | "li" | "hr" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
            | "a" | "img" | "table" | "thead" | "tbody" | "tfoot" | "tr" | "th" | "td"
            | "sup" | "sub" | "span" | "div" | "kbd" | "mark" | "details" | "summary"
            | "section" | "colgroup" | "col" | "caption" | "input" | "dl" | "dt" | "dd"
    )
}
fn block_drop(tag: &str) -> bool {
    matches!(tag, "script" | "style" | "noscript" | "template" | "iframe" | "object" | "embed")
}
fn skip_tag(tag: &str) -> bool {
    matches!(
        tag,
        "form" | "select" | "textarea" | "button" | "svg" | "math" | "video" | "audio"
            | "canvas" | "link" | "meta" | "base"
    )
}
fn void_tag(tag: &str) -> bool {
    matches!(tag, "br" | "hr" | "img" | "input" | "wbr" | "source" | "col")
}
fn heading_tag(tag: &str) -> bool {
    matches!(tag, "h1" | "h2" | "h3" | "h4" | "h5" | "h6")
}

fn clean_class(value: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    for raw in value.split_whitespace() {
        let c: String = raw.chars().take(64).collect();
        if !c.is_empty() && re_class_allow().is_match(&c) && !out.iter().any(|x| x == &c) {
            out.push(c);
        }
    }
    out.join(" ")
}

fn local_src_ok(v: &str) -> bool {
    if v.is_empty() || v.chars().count() > 2000 {
        return false;
    }
    if v.starts_with("//") || re_scheme().is_match(v) {
        return false;
    }
    v.starts_with('/') || v.starts_with("./") || v.starts_with("../")
}

fn decode_entity(name: &str) -> Option<char> {
    let lower = name.to_ascii_lowercase();
    let c = match lower.as_str() {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "hellip" => '…',
        "mdash" => '—',
        "ndash" => '–',
        "laquo" => '«',
        "raquo" => '»',
        "times" => '×',
        "divide" => '÷',
        "middot" => '·',
        "bull" => '•',
        "rarr" => '→',
        "larr" => '←',
        "harr" => '↔',
        "deg" => '°',
        "plusmn" => '±',
        "frac12" => '½',
        "frac14" => '¼',
        "frac34" => '¾',
        "sup2" => '²',
        "sup3" => '³',
        "euro" => '€',
        "pound" => '£',
        "yen" => '¥',
        "cent" => '¢',
        "sect" => '§',
        "para" => '¶',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "sbquo" => '‚',
        "bdquo" => '„',
        "dagger" => '†',
        "Dagger" => '‡',
        "permil" => '‰',
        "prime" => '′',
        "Prime" => '″',
        "infin" => '∞',
        "ne" => '≠',
        "le" => '≤',
        "ge" => '≥',
        _ => return None,
    };
    Some(c)
}

fn decode_entities(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let n = chars.len();
    let mut out = String::new();
    let mut i = 0usize;
    while i < n {
        if chars[i] == '&' {
            if let Some(used) = entity_len(&chars, i) {
                let end = i + used;
                let body: String = chars[i + 1..end - 1].iter().collect();
                if let Some(rest) = body.strip_prefix('#') {
                    let code = if let Some(hex) = rest.strip_prefix('x').or_else(|| rest.strip_prefix('X')) {
                        u32::from_str_radix(hex, 16).ok()
                    } else {
                        rest.parse::<u32>().ok()
                    };
                    if let Some(cp) = code.and_then(char::from_u32) {
                        out.push(cp);
                        i = end;
                        continue;
                    }
                } else if let Some(c) = decode_entity(&body) {
                    out.push(c);
                    i = end;
                    continue;
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn parse_tag_at(s: &str, i: usize) -> Option<(String, Vec<(String, String)>, usize, bool, bool)> {
    let n = s.len();
    let bytes = s.as_bytes();
    if i >= n || bytes[i] != b'<' {
        return None;
    }
    let mut j = i + 1;
    let closing = j < n && bytes[j] == b'/';
    if closing {
        j += 1;
    }
    while j < n && bytes[j].is_ascii_whitespace() {
        j += 1;
    }
    let name_start = j;
    while j < n && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b':' || bytes[j] == b'-') {
        j += 1;
    }
    if j == name_start {
        return None;
    }
    let name = s[name_start..j].to_ascii_lowercase();
    let mut attrs: Vec<(String, String)> = Vec::new();
    let mut self_closing = false;
    loop {
        while j < n && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        if j >= n {
            break;
        }
        if bytes[j] == b'>' {
            j += 1;
            break;
        }
        if bytes[j] == b'/' {
            self_closing = true;
            j += 1;
            continue;
        }
        let an_start = j;
        while j < n && !bytes[j].is_ascii_whitespace() && bytes[j] != b'=' && bytes[j] != b'>' && bytes[j] != b'/' {
            j += 1;
        }
        let aname = s[an_start..j].to_ascii_lowercase();
        while j < n && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        let mut avalue = String::new();
        if j < n && bytes[j] == b'=' {
            j += 1;
            while j < n && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < n && (bytes[j] == b'"' || bytes[j] == b'\'') {
                let q = bytes[j];
                j += 1;
                let vs = j;
                while j < n && bytes[j] != q {
                    j += 1;
                }
                avalue = decode_entities(&s[vs..j]);
                if j < n {
                    j += 1;
                }
            } else {
                let vs = j;
                while j < n && !bytes[j].is_ascii_whitespace() && bytes[j] != b'>' {
                    j += 1;
                }
                avalue = decode_entities(&s[vs..j]);
            }
        }
        if !aname.is_empty() {
            attrs.push((aname, avalue));
        }
    }
    Some((name, attrs, j, self_closing, closing))
}

fn allowed_attrs(tag: &str, attrs: &[(String, String)], strict: bool) -> Vec<(String, String)> {
    let mut allowed: Vec<(String, String)> = Vec::new();
    for (k, v) in attrs {
        let kl = k.to_lowercase();
        if kl == "class" && !v.is_empty() {
            let cls = clean_class(v);
            if !cls.is_empty() {
                allowed.push((kl, cls));
            }
        } else if kl == "href" && tag == "a" {
            if re_url_proto().is_match(v) && v.chars().count() <= 2000 {
                allowed.push((kl, v.clone()));
            }
        } else if kl == "src" && tag == "img" {
            let ok = if strict {
                local_src_ok(v)
            } else {
                re_url_proto().is_match(v) && v.chars().count() <= 2000
            };
            if ok {
                allowed.push((kl, v.clone()));
            }
        } else if kl == "id"
            && (re_footnote_id().is_match(v) || (heading_tag(tag) && re_heading_id().is_match(v)))
        {
            allowed.push((kl, v.clone()));
        } else if kl == "open" && tag == "details" {
            allowed.push((kl, String::new()));
        } else if (kl == "alt" || kl == "title" || kl == "target" || kl == "rel")
            && (tag == "a" || tag == "img")
            && !v.is_empty()
        {
            if kl == "rel" && strict {
                continue;
            }
            if kl == "target" && strict && v != "_blank" {
                continue;
            }
            if v.chars().count() <= 500 {
                allowed.push((kl, v.clone()));
            }
        } else if (kl == "align" || kl == "rowspan" || kl == "colspan")
            && (tag == "th" || tag == "td" || tag == "table")
        {
            let ok = !v.is_empty()
                && v.chars().count() <= 8
                && v.chars().all(|c| c.is_ascii_alphanumeric());
            if ok {
                allowed.push((kl, v.clone()));
            }
        }
    }
    if strict && tag == "a" {
        allowed.push(("rel".to_string(), "nofollow noopener noreferrer".to_string()));
    }
    allowed
}

fn strict_img_placeholder(attrs: &[(String, String)]) -> Option<String> {
    let mut src = String::new();
    let mut alt = String::new();
    for (k, v) in attrs {
        let kl = k.to_lowercase();
        if kl == "src" && !v.is_empty() {
            src = v.clone();
        } else if kl == "alt" && !v.is_empty() {
            alt = v.chars().take(200).collect();
        }
    }
    if src.is_empty() || src.chars().count() > 2000 || src.starts_with('#') {
        return None;
    }
    if local_src_ok(&src) {
        return None;
    }
    if !re_url_proto().is_match(&src) {
        return None;
    }
    let mut host = re_scheme().replace(&src, "").to_string();
    if let Some(h) = host.strip_prefix("//") {
        host = h.to_string();
    }
    let host = host
        .split('/')
        .next()
        .unwrap_or("")
        .split('?')
        .next()
        .unwrap_or("")
        .split('#')
        .next()
        .unwrap_or("")
        .chars()
        .take(80)
        .collect::<String>();
    let host = if host.is_empty() { "外部站点".to_string() } else { host };
    let host_e = esc_text(&host);
    let data_alt = if alt.is_empty() {
        String::new()
    } else {
        format!(" data-alt=\"{}\"", esc_attr(&alt))
    };
    Some(format!(
        "<span class=\"ext-img\"><span class=\"ext-img-tip\">外部图片 · {} · 点击前不会加载</span><button type=\"button\" class=\"ext-img-load\" data-src=\"{}\"{}>点击加载图片（会向 {} 发起请求，对方能看到你的 IP 和来源页）</button></span>",
        host_e,
        esc_attr(&src),
        data_alt,
        host_e
    ))
}

fn sanitize(html_text: &str, strict: bool) -> String {
    let mut out = String::new();
    let n = html_text.len();
    let mut i = 0usize;
    let mut drop_depth = 0usize;
    while i < n {
        let bytes = html_text.as_bytes();
        if bytes[i] == b'<' {
            if html_text[i..].starts_with("<!--") {
                if let Some(p) = html_text[i + 4..].find("-->") {
                    i = i + 4 + p + 3;
                } else {
                    break;
                }
                continue;
            }
            if html_text[i..].starts_with("<!") || html_text[i..].starts_with("<?") {
                if let Some(p) = html_text[i..].find('>') {
                    i = i + p + 1;
                } else {
                    break;
                }
                continue;
            }
            if let Some((tag, attrs, end, _sc, closing)) = parse_tag_at(html_text, i) {
                if closing {
                    if block_drop(&tag) {
                        drop_depth = drop_depth.saturating_sub(1);
                        i = end;
                        continue;
                    }
                    if drop_depth > 0 {
                        i = end;
                        continue;
                    }
                    if skip_tag(&tag) {
                        i = end;
                        continue;
                    }
                    if safe_tags(&tag) && !void_tag(&tag) {
                        out.push_str(&format!("</{}>", tag));
                    }
                    i = end;
                    continue;
                }
                if block_drop(&tag) {
                    drop_depth += 1;
                    i = end;
                    continue;
                }
                if drop_depth > 0 {
                    i = end;
                    continue;
                }
                if skip_tag(&tag) {
                    i = end;
                    continue;
                }
                if tag == "input" {
                    let mut type_ok = false;
                    let mut disabled = false;
                    let mut checked = false;
                    for (k, v) in &attrs {
                        if k == "type" && v.eq_ignore_ascii_case("checkbox") {
                            type_ok = true;
                        }
                        if k == "disabled" {
                            disabled = true;
                        }
                        if k == "checked" {
                            checked = true;
                        }
                    }
                    if type_ok && disabled {
                        out.push_str("<input type=\"checkbox\" disabled");
                        if checked {
                            out.push_str(" checked");
                        }
                        out.push('>');
                    }
                    i = end;
                    continue;
                }
                if !safe_tags(&tag) {
                    i = end;
                    continue;
                }
                if strict && tag == "img" {
                    if let Some(ph) = strict_img_placeholder(&attrs) {
                        out.push_str(&ph);
                        i = end;
                        continue;
                    }
                }
                let allowed = allowed_attrs(&tag, &attrs, strict);
                out.push('<');
                out.push_str(&tag);
                for (k, v) in allowed {
                    out.push(' ');
                    out.push_str(&k);
                    out.push_str("=\"");
                    out.push_str(&esc_attr(&v));
                    out.push('"');
                }
                out.push('>');
                i = end;
                continue;
            }
            out.push_str("&lt;");
            i += 1;
            continue;
        }
        let start = i;
        while i < n && html_text.as_bytes()[i] != b'<' {
            i += 1;
        }
        let raw = &html_text[start..i];
        if drop_depth > 0 {
            // script/style 等块级丢弃：连同内部文本一起丢
            continue;
        }
        let decoded = decode_entities(raw);
        out.push_str(&esc_text(&decoded));
    }
    out
}

fn restore(mut html_text: String, store: &TokenStore) -> String {
    for (token, kind, raw) in &store.map {
        let repl = match kind.as_str() {
            "code" => format!("<code>{}</code>", esc_text(raw)),
            "m-inline" => format!("<span class=\"math math-inline\">{}</span>", esc_text(raw)),
            "m-block" => format!("<span class=\"math math-block\">{}</span>", esc_text(raw)),
            "cute" => String::new(),
            _ => raw.clone(),
        };
        html_text = html_text.replace(token, &repl);
    }
    html_text
}

// ----------------------------------------------------------------------
// 标题锚点 / 目录 / 摘要 / 标题
// ----------------------------------------------------------------------
fn slugify(text: &str) -> String {
    let mut t = text.trim().to_lowercase();
    t.retain(|c| !matches!(c, '*' | '_' | '\x60' | '~' | '[' | ']' | '(' | ')' | '#' | '>' | '!' | '|'));
    let mut spaced = String::new();
    let mut in_ws = false;
    for c in t.chars() {
        if c.is_whitespace() {
            if !in_ws {
                spaced.push('-');
            }
            in_ws = true;
        } else {
            spaced.push(c);
            in_ws = false;
        }
    }
    let mut clean = String::new();
    for c in spaced.chars() {
        if c.is_alphanumeric() || c == '_' || c == '-' {
            clean.push(c);
        }
    }
    let mut collapsed = String::new();
    let mut prev_dash = false;
    for c in clean.chars() {
        if c == '-' {
            if !prev_dash {
                collapsed.push(c);
            }
            prev_dash = true;
        } else {
            collapsed.push(c);
            prev_dash = false;
        }
    }
    let trimmed = collapsed.trim_matches('-');
    trimmed.chars().take(60).collect()
}

fn unescape_html(s: &str) -> String {
    decode_entities(s)
}

fn strip_tags(s: &str) -> String {
    let mut out = String::new();
    let mut i = 0usize;
    let bytes = s.as_bytes();
    while i < s.len() {
        if bytes[i] == b'<' {
            if let Some(p) = s[i..].find('>') {
                i += p + 1;
                continue;
            }
        }
        let start = i;
        i += 1;
        while i < s.len() && bytes[i] != b'<' {
            i += 1;
        }
        out.push_str(&s[start..i]);
    }
    out
}

fn heading_anchors(html: &str) -> String {
    let mut out = String::new();
    let mut used: HashSet<String> = HashSet::new();
    let n = html.len();
    let mut pos = 0usize;
    while pos < n {
        let Some(rel) = html[pos..].find('<') else {
            out.push_str(&html[pos..]);
            break;
        };
        let i = pos + rel;
        let mut handled = false;
        if i + 2 < n && html.as_bytes()[i + 1] == b'h' && html.as_bytes()[i + 2].is_ascii_digit() {
            let level = (html.as_bytes()[i + 2] - b'0') as usize;
            if (1..=6).contains(&level) {
                if let Some(gt) = html[i..].find('>') {
                    let attrs = &html[i + 3..i + gt];
                    let body_start = i + gt + 1;
                    let close = format!("</h{}>", level);
                    if let Some(cpos) = html[body_start..].find(&close) {
                        let body = &html[body_start..body_start + cpos];
                        let has_id = find_attr_id(attrs).is_some();
                        if !has_id {
                            let text = unescape_html(&strip_tags(body));
                            let slug = slugify(text.trim());
                            let base = format!("h-{}", if slug.is_empty() { "section" } else { &slug });
                            let mut hid = base.clone();
                            let mut num = 2;
                            while used.contains(&hid) {
                                hid = format!("{}-{}", base, num);
                                num += 1;
                            }
                            used.insert(hid.clone());
                            // id 追加在已有属性之后（与 Python 的 <h1{attrs} id=...> 一致）
                            out.push_str(&html[pos..body_start - 1]);
                            out.push_str(&format!(" id=\"{}\"", hid));
                            out.push('>');
                            out.push_str(body);
                            out.push_str(&format!(
                                "<a class=\"md-anchor\" href=\"#{}\" aria-label=\"本节链接\">#</a></h{}>",
                                hid, level
                            ));
                            pos = body_start + cpos + close.len();
                            handled = true;
                        } else {
                            let end = body_start + cpos + close.len();
                            out.push_str(&html[pos..end]);
                            pos = end;
                            handled = true;
                        }
                    }
                }
            }
        }
        if !handled {
            out.push_str(&html[pos..i + 1]);
            pos = i + 1;
        }
    }
    out
}

fn find_attr_id(attrs: &str) -> Option<String> {
    let re = Regex::new(r#"(?:^|\s)id="([^"]+)""#).ok()?;
    re.captures(attrs).and_then(|c| c.get(1).map(|m| m.as_str().to_string()))
}

pub fn outline(html: &str) -> Vec<OutlineItem> {
    let mut items: Vec<OutlineItem> = Vec::new();
    let n = html.len();
    let mut pos = 0usize;
    while pos < n {
        let Some(rel) = html[pos..].find('<') else {
            break;
        };
        let i = pos + rel;
        if i + 2 < n && html.as_bytes()[i + 1] == b'h' && html.as_bytes()[i + 2].is_ascii_digit() {
            let level = (html.as_bytes()[i + 2] - b'0') as u8;
            if (1..=6).contains(&level) {
                if let Some(gt) = html[i..].find('>') {
                    let attrs = &html[i + 3..i + gt];
                    let body_start = i + gt + 1;
                    let close = format!("</h{}>", level);
                    if let Some(cpos) = html[body_start..].find(&close) {
                        let body = &html[body_start..body_start + cpos];
                        if let Some(id) = find_attr_id(attrs) {
                            let mut clean = String::new();
                            let mut rest = body;
                            while let Some(p) = rest.find("<a class=\"md-anchor\"") {
                                clean.push_str(&rest[..p]);
                                if let Some(e) = rest[p..].find("</a>") {
                                    rest = &rest[p + e + 4..];
                                } else {
                                    rest = "";
                                    break;
                                }
                            }
                            clean.push_str(rest);
                            let text = unescape_html(&strip_tags(&clean)).trim().to_string();
                            if !text.is_empty() {
                                items.push(OutlineItem {
                                    level,
                                    id,
                                    text,
                                });
                            }
                        }
                        pos = body_start + cpos + close.len();
                        continue;
                    }
                }
            }
        }
        pos = i + 1;
    }
    items
}

pub fn plain_excerpt(content: &str, limit: usize) -> String {
    if content.is_empty() {
        return String::new();
    }
    let text = content.replace("\r\n", "\n").replace('\r', "\n");
    let mut s = text;
    for (pat, repl) in [
        (r"(?m)^[ \t]*:{2,4}[^\n]*\n?", ""),
        (r"(?s)\x60\x60\x60.*?\x60\x60\x60", " "),
        (r"(?s)~~~.*?~~~", " "),
        (r"\x60{1,3}[^\x60\n]*\x60{1,3}", " "),
        (r"!\[[^\]]*\]\([^)]*\)", " "),
        (r"[~*]\[([^\]]*)\]\([^)]*\)", "$1"),
        (r"\[([^\]]*)\]\([^)]*\)", "$1"),
        (r"~luogu\+?([A-Za-z]{1,4}(?:_[A-Za-z0-9]+)*[0-9][A-Za-z0-9_]*)", "$1"),
        (r"(?m)^\s{0,3}#{1,6}\s*", ""),
        (r"(?m)^\s*>\s?", ""),
        (r"(?m)^\s*([-*+]|\d+[.)])\s+(\[[ xX]\]\s*)?", ""),
        (r"\[\^[^\]]*\]", " "),
        (r"(?m)^\s*\[\^[^\]]*\]:.*$", ""),
        (r"\$\$", " "),
        (r"\$", " "),
        (r"(?m)^[-=]{2,}\s*$", ""),
        (r"[*_~=]", ""),
    ] {
        if let Ok(re) = Regex::new(pat) {
            s = re.replace_all(&s, repl).to_string();
        }
    }
    s = s.replace("\\(", " ").replace("\\)", " ");
    s = s.replace("\\[", " ").replace("\\]", " ");
    let re_ws = Regex::new(r"\s+").unwrap();
    s = re_ws.replace_all(&s, " ").trim().to_string();
    if s.chars().count() <= limit {
        return s;
    }
    let cut: String = s.chars().take(limit).collect();
    if let Some(pos) = cut.rfind(' ') {
        cut[..pos].to_string()
    } else {
        cut
    }
}

fn escape_html_all(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#x27;")
}

pub fn title_html(s: &str) -> String {
    let escaped = escape_html_all(s);
    apply_luogu(&escaped)
}

pub fn title_text(s: &str) -> String {
    let re = re_luogu();
    let mut out = String::new();
    let mut pos = 0usize;
    while pos < s.len() {
        match re.find_at(s, pos) {
            Some(m) => {
                out.push_str(&s[pos..m.start()]);
                let raw = m.as_str().trim_start_matches("~luogu").trim_start_matches('+');
                out.push_str(&luogu_id(raw));
                pos = m.end();
            }
            None => {
                out.push_str(&s[pos..]);
                break;
            }
        }
    }
    out
}

fn render_depth(content: &str, ctx: &MdCtx, strict: bool, top: bool) -> String {
    if content.is_empty() {
        return String::new();
    }
    let normalized = content.replace("\r\n", "\n").replace('\r', "\n");
    let text = strip_token_chars(&normalized);
    let mut hstore = TokenStore::new();
    let md_text = split_containers(&text, &mut hstore, strict, ctx);
    let (protected, store) = protect(&md_text, strict);
    let cute: HashMap<usize, (String, String)> = hstore
        .cute
        .iter()
        .map(|(i, style, label)| (*i, (style.clone(), label.clone())))
        .collect();
    let mut parser = Parser::new(cute);
    let mut html_text = parser.convert(&protected);
    for (token, kind, _raw) in hstore.map.iter().chain(store.map.iter()) {
        if kind == "html" {
            html_text = html_text.replace(&format!("<p>{}</p>", token), token);
        }
    }
    let safe = sanitize(&html_text, strict);
    let out = restore(restore(safe, &store), &hstore);
    if top {
        heading_anchors(&out)
    } else {
        out
    }
}

pub fn render(src: &str, ctx: &MdCtx) -> String {
    render_depth(src, ctx, false, true)
}

pub fn render_comment(src: &str) -> String {
    render_depth(src, &MdCtx::default(), true, true)
}
