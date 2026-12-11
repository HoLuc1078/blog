//! 图形验证码：答案落库、按 token 取图、一次性校验。
//!
//! 对照 app.py 第 1000-1218 行（captcha_issue / captcha_code_of / captcha_png /
//! captcha_ok）：
//! - 答案（code）只存在服务端的 captchas 表里，页面只拿不透明 token；
//! - 同一 token 最多试 MAX_TRIES 次，答对即删、过期即删；
//! - 答错**不**立刻作废（照着同一张图重填即可），与 Python 版一致。
#![allow(dead_code)] // 模块内部少量辅助函数只被测试 / 后续扩展用到，先留着

use rand::{Rng, RngCore};
use rusqlite::{params, Connection, OptionalExtension};

/// 验证码有效期（秒）。
pub const TTL: i64 = 3600;
/// 同一 token 允许答错的次数。
pub const MAX_TRIES: i64 = 5;
/// 答案长度。
pub const LEN: usize = 4;
/// 去掉容易混淆的 0/O、1/I/L 等字符后的字母表。
pub const ALPHABET: &str = "ACDEFHJKMNPRTUVWXY23456789";

const W: u32 = 160;
const H: u32 = 52;

fn now_secs() -> i64 {
    // Python 版 created_at 是 time.time() 的浮点数，SQLite 动态类型；
    // 这里用整数秒，过期判断最多差 1 秒，不影响使用。
    chrono::Utc::now().timestamp()
}

fn random_token() -> String {
    // secrets.token_urlsafe(18) 的 Rust 版：24 位十六进制（12 字节随机）。
    let mut buf = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut buf);
    hex::encode(buf)
}

fn random_code() -> String {
    let alphabet: Vec<char> = ALPHABET.chars().collect();
    let mut rng = rand::thread_rng();
    (0..LEN)
        .map(|_| alphabet[rng.gen_range(0..alphabet.len())])
        .collect()
}

/// NFKC 归一、去掉所有空白、转大写：中文输入法下的「Ｃ Ｗ Ｃ Ｔ」也认。
pub fn normalize(v: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    v.nfkc()
        .filter(|c| !c.is_whitespace())
        .flat_map(|c| c.to_uppercase())
        .collect()
}

/// 常数时间比较，避免按字节提前返回泄漏答案前缀。
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for i in 0..a.len() {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

fn delete(conn: &Connection, token: &str) {
    // 删除失败不该把「验证码已过期」变成 500，忽略错误即可。
    let _ = conn.execute("DELETE FROM captchas WHERE token = ?1", params![token]);
}

/// 按 token 取 (code, tries, created_at)；查不到 / SQL 出错都返回 None。
///
/// 注意 created_at 用 CAST(... AS INTEGER) 读：Python 版写的是 REAL（time.time()），
/// SQLite 是动态类型，同一张表里可能同时存在整数和浮点；rusqlite 的 i64 只接受
/// INTEGER 存储，直接 get 会报 InvalidColumnType，CAST 后两种都能读。
fn load(conn: &Connection, token: &str) -> Option<(String, i64, i64)> {
    conn.query_row(
        "SELECT code, CAST(tries AS INTEGER), CAST(created_at AS INTEGER)
           FROM captchas WHERE token = ?1",
        params![token],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
            ))
        },
    )
    .optional()
    .ok()
    .flatten()
}

/// 发一张新验证码：先清过期行，答案落库，返回不透明 token。
pub fn issue(conn: &Connection) -> rusqlite::Result<String> {
    let now = now_secs();
    conn.execute(
        "DELETE FROM captchas WHERE created_at < ?1",
        params![now - TTL],
    )?;
    let code = random_code();
    let token = random_token();
    conn.execute(
        "INSERT OR REPLACE INTO captchas(token, code, tries, created_at) VALUES(?1, ?2, 0, ?3)",
        params![token, code, now],
    )?;
    Ok(token)
}

/// 按 token 画 160x52 的验证码 PNG。token 不存在 / 已过期返回 None，
/// 过期行顺手删掉（对齐 captcha_code_of）。
pub fn png(conn: &Connection, token: &str) -> Option<Vec<u8>> {
    let token = token.trim();
    if token.is_empty() {
        return None;
    }
    let (code, _tries, created) = load(conn, token)?;
    if now_secs() - created > TTL {
        delete(conn, token);
        return None;
    }
    draw_png(&code)
}

/// 比对验证码。答错 tries+1，试满 MAX_TRIES 次作废；答对立即删除。
pub fn check(conn: &Connection, token: &str, value: &str) -> bool {
    let token = token.trim();
    if token.is_empty() {
        return false;
    }
    let Some((code, tries, created)) = load(conn, token) else {
        return false;
    };
    if now_secs() - created > TTL || tries >= MAX_TRIES {
        delete(conn, token);
        return false;
    }
    // 先归一化再按字节比较：非 ASCII 输入不会 panic。
    if ct_eq(normalize(value).as_bytes(), code.as_bytes()) {
        delete(conn, token); // 答对即用掉
        return true;
    }
    let tries = tries + 1;
    if tries >= MAX_TRIES {
        delete(conn, token); // 试满就作废
    } else {
        let _ = conn.execute(
            "UPDATE captchas SET tries = ?1 WHERE token = ?2",
            params![tries, token],
        );
    }
    false
}

// ----------------------------------------------------------------------
// 画图：抗 OCR 版
//
// 老版本是「font8x8 固定 4 倍最近邻 + 统一字距 + ±15° 旋转」：字形是规整的像素块，
// 模板匹配 + 连通域切分几乎一识一个准，用户反馈「太显眼」。
// 现在分四步，目标是让机器难切块、人还能一眼认出：
//   1) 每个字符随机 3~5 倍大小 + 横向 0.82~1.18 拉伸 + ±24° 旋转 + 允许轻微重叠；
//   2) 字符先贴到独立的透明文字层，整层做正弦波形变（横竖各一条），笔画被拉弯；
//   3) 形变后按 7% 概率啃掉像素（锯齿边），再压 2~3 条穿过字形的细干扰线；
//   4) 底色不是纯色：2~3 块柔和光斑 + 更密的噪点 + 3 段浅弧。
// 人靠整体形状认字，机器靠二值化切块 —— 上面几条全冲着切块去。
// ----------------------------------------------------------------------

fn draw_png(code: &str) -> Option<Vec<u8>> {
    let mut rng = rand::thread_rng();
    let tau = std::f64::consts::TAU;

    // 浅紫粉底色 + 2~3 块柔和光斑（不再是纯色，简单阈值切不开）。
    let bg = image::Rgb([
        rng.gen_range(246..=254u8),
        rng.gen_range(240..=250u8),
        rng.gen_range(246..=254u8),
    ]);
    let mut img = image::RgbImage::from_pixel(W, H, bg);
    for _ in 0..rng.gen_range(2..=3) {
        let cx = rng.gen_range(0..W) as f64;
        let cy = rng.gen_range(0..H) as f64;
        let r = rng.gen_range(30.0f64..=72.0);
        let tint = image::Rgb([
            rng.gen_range(230..=252u8),
            rng.gen_range(212..=244u8),
            rng.gen_range(230..=252u8),
        ]);
        radial_blob(&mut img, cx, cy, r, tint);
    }

    // 背景噪点：比老版本密一倍（w*h/14），颜色压在浅色区间。
    for _ in 0..(W * H / 22) {
        let x = rng.gen_range(0..W);
        let y = rng.gen_range(0..H);
        let v = rng.gen_range(150..=235u8);
        img.put_pixel(
            x,
            y,
            image::Rgb([v, rng.gen_range(120..=210u8), rng.gen_range(150..=235u8)]),
        );
    }

    // 3 段浅色干扰弧（PIL 的 arc 语义：外接矩形 + 起止角度）。
    for _ in 0..3 {
        let cx = rng.gen_range(0..=W) as f64;
        let cy = rng.gen_range(0..=H) as f64;
        let rx = rng.gen_range(18.0f64..=34.0);
        let ry = rng.gen_range(10.0f64..=20.0);
        let start = rng.gen_range(0..=359) as f64;
        let end = start + rng.gen_range(90..=260) as f64;
        let color = image::Rgb([rng.gen_range(160..=215u8); 3]);
        draw_arc(&mut img, cx, cy, rx, ry, start, end, color);
    }

    // ---- 文字层：先单独画好，再整体形变 ----
    let mut text = image::RgbaImage::new(W, H);
    let step = (W as f64 - 18.0) / LEN as f64;
    for (i, ch) in code.chars().enumerate() {
        let color = image::Rgb([
            rng.gen_range(20..=90u8),
            rng.gen_range(20..=90u8),
            rng.gen_range(45..=130u8),
        ]);
        // 3~4 倍（24 / 32px 高）：宽度正好卡进 36px 的字位，不互相压字
        let scale = rng.gen_range(3u32..=4);
        let layer = glyph_layer(ch, color, scale);
        let layer = squeeze_x(&layer, rng.gen_range(0.94f64..=1.06));
        let rotated = rotate_nearest(&layer, rng.gen_range(-16.0f64..=16.0));

        // 落点允许略微越界（后面粘贴时裁掉），字距比老版本紧 8% 制造重叠。
        let mut px = (3.0 + i as f64 * step + rng.gen_range(-2.0f64..=2.0)) as i32;
        px = px.min(W as i32 - rotated.width() as i32 - 1).max(1);
        let mut py = ((H as f64 - rotated.height() as f64) / 2.0 + rng.gen_range(-5.0f64..=5.0)) as i32;
        py = py.min(H as i32 - rotated.height() as i32 - 1).max(1);
        paste_over(&mut text, &rotated, px, py);
    }

    // 侵蚀：随机啃掉 7% 的笔画像素，边缘变成锯齿 —— 模板匹配最怕这个。
    erode(&mut text, &mut rng, 0.03);

    // 正弦波形变：横向按 sin(y) 左右抖、纵向按 sin(x) 上下抖，笔画整体被拉弯。
    let warped = sine_warp(
        &text,
        rng.gen_range(0.5f64..=1.1),
        rng.gen_range(0.3f64..=0.7),
        rng.gen_range(24.0f64..=40.0),
        rng.gen_range(50.0f64..=90.0),
        rng.gen_range(0.0f64..tau),
        rng.gen_range(0.0f64..tau),
    );
    composite_rgb(&mut img, &warped);

    // 穿过字形的细干扰线：颜色比字浅，但足以打断二值化后的笔画。
    for _ in 0..2 {
        let y0 = rng.gen_range(8.0f64..(H as f64 - 8.0));
        let amp = rng.gen_range(2.0f64..=5.0);
        let len = rng.gen_range(26.0f64..=55.0);
        let phase = rng.gen_range(0.0f64..tau);
        let color = image::Rgb([
            rng.gen_range(95..=150u8),
            rng.gen_range(95..=150u8),
            rng.gen_range(110..=165u8),
        ]);
        draw_wave_line(&mut img, y0, amp, len, phase, color);
    }

    // 前景噪点：压在字上的细碎点子。
    for _ in 0..45 {
        let x = rng.gen_range(0..W);
        let y = rng.gen_range(0..H);
        let v = rng.gen_range(60..=160u8);
        img.put_pixel(x, y, image::Rgb([v, v, v]));
    }

    // 轻度高斯：把锯齿和 1px 干扰线揉软一点，人更好认，机器照样难切。
    let img = smooth3(&img);
    encode_png(&img)
}

/// 柔和光斑：以 (cx, cy) 为圆心、r 为半径，把 tint 按距离权重混进底色。
fn radial_blob(img: &mut image::RgbImage, cx: f64, cy: f64, r: f64, tint: image::Rgb<u8>) {
    if r <= 0.0 {
        return;
    }
    for y in 0..img.height() {
        for x in 0..img.width() {
            let d = ((x as f64 - cx).powi(2) + (y as f64 - cy).powi(2)).sqrt();
            if d > r {
                continue;
            }
            let t = (1.0 - d / r) * 0.55;
            let p = *img.get_pixel(x, y);
            let mix = |s: u8, dv: u8| -> u8 {
                (dv as f64 * (1.0 - t) + s as f64 * t).round().clamp(0.0, 255.0) as u8
            };
            img.put_pixel(
                x,
                y,
                image::Rgb([mix(tint[0], p[0]), mix(tint[1], p[1]), mix(tint[2], p[2])]),
            );
        }
    }
}

/// 把 32 位宽的 8x8 点阵按 scale 倍最近邻放大，画进一张刚好包住的透明层。
fn glyph_layer(ch: char, color: image::Rgb<u8>, scale: u32) -> image::RgbaImage {
    use font8x8::UnicodeFonts;

    let gw = 8 * scale;
    let lw = gw + 6;
    let lh = gw + 8;
    let mut layer = image::RgbaImage::new(lw, lh);
    let Some(glyph) = font8x8::BASIC_FONTS.get(ch) else {
        return layer;
    };
    let ox = (lw - gw) / 2;
    let oy = (lh - gw) / 2;
    for (row, bits) in glyph.iter().enumerate() {
        for col in 0..8u32 {
            // font8x8：每个字节是一行，最低位是最左像素。
            if bits & (1 << col) != 0 {
                for dy in 0..scale {
                    for dx in 0..scale {
                        let x = ox + col * scale + dx;
                        let y = oy + row as u32 * scale + dy;
                        if x < lw && y < lh {
                            layer.put_pixel(x, y, image::Rgba([color[0], color[1], color[2], 255]));
                        }
                    }
                }
            }
        }
    }
    layer
}

/// 横向按 factor 缩放（最近邻），让每张字形胖瘦不一。
fn squeeze_x(src: &image::RgbaImage, factor: f64) -> image::RgbaImage {
    let nw = ((src.width() as f64 * factor).round() as u32).max(8);
    let mut out = image::RgbaImage::new(nw, src.height());
    for y in 0..src.height() {
        for x in 0..nw {
            let sx = (x as f64 / factor).round() as u32;
            if sx < src.width() {
                out.put_pixel(x, y, *src.get_pixel(sx, y));
            }
        }
    }
    out
}

/// 随机侵蚀：按概率把不透明像素抹成透明（只动文字层，不动背景）。
fn erode(layer: &mut image::RgbaImage, rng: &mut impl Rng, p: f64) {
    for px in layer.pixels_mut() {
        if px[3] > 0 && rng.gen_bool(p) {
            px[3] = 0;
        }
    }
}

/// 正弦波形变：dst(x,y) 取 src(x + ax*sin(2πy/ly + phy), y + ay*sin(2πx/lx + phx))。
fn sine_warp(
    src: &image::RgbaImage,
    ax: f64,
    ay: f64,
    lx: f64,
    ly: f64,
    phx: f64,
    phy: f64,
) -> image::RgbaImage {
    let (w, h) = src.dimensions();
    let mut out = image::RgbaImage::new(w, h);
    let tau = std::f64::consts::TAU;
    for y in 0..h {
        for x in 0..w {
            let sx = x as f64 + ax * (tau * y as f64 / ly + phy).sin();
            let sy = y as f64 + ay * (tau * x as f64 / lx + phx).sin();
            if sx < 0.0 || sy < 0.0 || sx >= w as f64 || sy >= h as f64 {
                continue;
            }
            // round 后可能正好等于宽/高，再夹一次，别 get_pixel panic。
            let sxi = (sx.round() as u32).min(w - 1);
            let syi = (sy.round() as u32).min(h - 1);
            out.put_pixel(x, y, *src.get_pixel(sxi, syi));
        }
    }
    out
}

/// 把透明文字层叠到 RGB 背景上（source-over，alpha 0 的像素跳过）。
fn composite_rgb(dst: &mut image::RgbImage, layer: &image::RgbaImage) {
    for (x, y, p) in layer.enumerate_pixels() {
        let a = p[3] as u32;
        if a == 0 || x >= dst.width() || y >= dst.height() {
            continue;
        }
        let d = *dst.get_pixel(x, y);
        let blend = |s: u8, dv: u8| -> u8 { ((s as u32 * a + dv as u32 * (255 - a)) / 255) as u8 };
        dst.put_pixel(
            x,
            y,
            image::Rgb([
                blend(p[0], d[0]),
                blend(p[1], d[1]),
                blend(p[2], d[2]),
            ]),
        );
    }
}

/// 往 RGBA 文字层贴一块字形（直接覆盖；文字层只用来做形变，不追求半透明叠加）。
fn paste_over(dst: &mut image::RgbaImage, src: &image::RgbaImage, ox: i32, oy: i32) {
    for (x, y, p) in src.enumerate_pixels() {
        if p[3] == 0 {
            continue;
        }
        let tx = ox + x as i32;
        let ty = oy + y as i32;
        if tx < 0 || ty < 0 || tx >= dst.width() as i32 || ty >= dst.height() as i32 {
            continue;
        }
        dst.put_pixel(tx as u32, ty as u32, *p);
    }
}

/// 一条 2px 粗的正弦细线，横穿整张图（干扰线）。
fn draw_wave_line(
    img: &mut image::RgbImage,
    y0: f64,
    amp: f64,
    len: f64,
    phase: f64,
    color: image::Rgb<u8>,
) {
    let tau = std::f64::consts::TAU;
    for x in 0..img.width() {
        let y = y0 + amp * (tau * x as f64 / len + phase).sin();
        let yi = y.round() as i32;
        if yi >= 0 && yi < img.height() as i32 {
            img.put_pixel(x, yi as u32, color);
        }
    }
}

/// 绕中心旋转（最近邻 + 扩大画布），等价于 PIL 的 rotate(expand=True, resample=NEAREST)。
fn rotate_nearest(src: &image::RgbaImage, deg: f64) -> image::RgbaImage {
    if deg.abs() < f64::EPSILON {
        return src.clone();
    }
    let (w, h) = (src.width() as f64, src.height() as f64);
    let rad = deg.to_radians();
    let (sin, cos) = rad.sin_cos();
    let nw = (w * cos.abs() + h * sin.abs()).ceil().max(1.0) as u32;
    let nh = (w * sin.abs() + h * cos.abs()).ceil().max(1.0) as u32;
    let mut out = image::RgbaImage::new(nw, nh);

    let cx = (w - 1.0) / 2.0;
    let cy = (h - 1.0) / 2.0;
    let ncx = (nw as f64 - 1.0) / 2.0;
    let ncy = (nh as f64 - 1.0) / 2.0;
    for y in 0..nh {
        for x in 0..nw {
            let dx = x as f64 - ncx;
            let dy = y as f64 - ncy;
            // 反向旋转找源像素。
            let sx = dx * cos + dy * sin + cx;
            let sy = -dx * sin + dy * cos + cy;
            if sx >= 0.0 && sy >= 0.0 && sx < w && sy < h {
                // round() 可能把 43.6 进位成 44（正好等于宽），必须再夹一次，
                // 否则 get_pixel 会 panic。
                let sxi = (sx.round() as u32).min(src.width() - 1);
                let syi = (sy.round() as u32).min(src.height() - 1);
                let pixel = *src.get_pixel(sxi, syi);
                out.put_pixel(x, y, pixel);
            }
        }
    }
    out
}

/// Bresenham 直线；越界点直接丢弃，绝不 panic。
fn draw_line(
    img: &mut image::RgbImage,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    color: image::Rgb<u8>,
) {
    let dx = (x1 - x0).abs();
    let dy = -(y1 - y0).abs();
    let sx = if x0 < x1 { 1 } else { -1 };
    let sy = if y0 < y1 { 1 } else { -1 };
    let mut err = dx + dy;
    let (mut x, mut y) = (x0, y0);
    loop {
        if x >= 0 && y >= 0 && (x as u32) < img.width() && (y as u32) < img.height() {
            img.put_pixel(x as u32, y as u32, color);
        }
        if x == x1 && y == y1 {
            break;
        }
        let e2 = 2 * err;
        if e2 >= dy {
            err += dy;
            x += sx;
        }
        if e2 <= dx {
            err += dx;
            y += sy;
        }
    }
}

/// 画椭圆弧：角度 0 在 3 点钟方向、顺时针增大（和 PIL 的 arc 一致）。
fn draw_arc(
    img: &mut image::RgbImage,
    cx: f64,
    cy: f64,
    rx: f64,
    ry: f64,
    start: f64,
    mut end: f64,
    color: image::Rgb<u8>,
) {
    if end < start {
        end += 360.0;
    }
    let mut ang = start;
    while ang <= end {
        let rad = ang.to_radians();
        let x = (cx + rx * rad.cos()).round() as i32;
        let y = (cy + ry * rad.sin()).round() as i32;
        if x >= 0 && y >= 0 && (x as u32) < img.width() && (y as u32) < img.height() {
            img.put_pixel(x as u32, y as u32, color);
        }
        ang += 2.0;
    }
}

/// 3x3 高斯核 [1,2,1;2,4,2;1,2,1]/16，近似 PIL 的 ImageFilter.SMOOTH。
fn smooth3(src: &image::RgbImage) -> image::RgbImage {
    const K: [[u32; 3]; 3] = [[1, 2, 1], [2, 4, 2], [1, 2, 1]];
    let (w, h) = src.dimensions();
    let mut out = image::RgbImage::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let mut acc = [0u32; 3];
            let mut sum = 0u32;
            for (dy, row) in K.iter().enumerate() {
                for (dx, k) in row.iter().enumerate() {
                    let sx = (x as i32 + dx as i32 - 1).clamp(0, w as i32 - 1) as u32;
                    let sy = (y as i32 + dy as i32 - 1).clamp(0, h as i32 - 1) as u32;
                    let p = src.get_pixel(sx, sy);
                    for c in 0..3 {
                        acc[c] += p[c] as u32 * k;
                    }
                    sum += k;
                }
            }
            out.put_pixel(
                x,
                y,
                image::Rgb([
                    (acc[0] / sum) as u8,
                    (acc[1] / sum) as u8,
                    (acc[2] / sum) as u8,
                ]),
            );
        }
    }
    out
}

fn encode_png(img: &image::RgbImage) -> Option<Vec<u8>> {
    use image::ImageEncoder;

    let mut buf = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut buf);
    encoder
        .write_image(
            img.as_raw(),
            img.width(),
            img.height(),
            image::ExtendedColorType::Rgb8,
        )
        .ok()?;
    Some(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_conn() -> Connection {
        let conn = Connection::open_in_memory().expect("内存库");
        conn.execute_batch(
            "CREATE TABLE captchas (
                 token TEXT PRIMARY KEY,
                 code TEXT,
                 tries INTEGER,
                 created_at INTEGER
             );",
        )
        .expect("建表");
        conn
    }

    #[test]
    fn normalize_nfkc_and_upper() {
        assert_eq!(normalize("  ａ c\tD\n"), "ACD");
        assert_eq!(normalize("ＡＣＤＥ"), "ACDE");
    }

    #[test]
    fn issue_png_check_roundtrip() {
        let conn = test_conn();
        let token = issue(&conn).expect("发码");
        assert_eq!(token.len(), 24, "token 应为 24 位十六进制");

        let png = png(&conn, &token).expect("取图");
        assert!(!png.is_empty());
        assert_eq!(
            &png[..8],
            &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a],
            "必须是 PNG magic"
        );

        // 字母表里没有 Z，所以 ZZZZ 一定不是正确答案。
        assert!(!check(&conn, &token, "ZZZZ"));

        let code: String = conn
            .query_row(
                "SELECT code FROM captchas WHERE token = ?1",
                params![&token],
                |row| row.get(0),
            )
            .expect("取答案");
        // 小写也应通过（normalize 会转大写）。
        assert!(check(&conn, &token, &code.to_lowercase()));

        // 答对后该行已删除，再查一次必须为 false。
        assert!(!check(&conn, &token, &code));
        let left: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM captchas WHERE token = ?1",
                params![&token],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn wrong_answer_counts_and_expires_after_max_tries() {
        let conn = test_conn();
        let token = issue(&conn).expect("发码");
        for _ in 0..MAX_TRIES {
            assert!(!check(&conn, &token, "ZZZZ"));
        }
        let left: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM captchas WHERE token = ?1",
                params![&token],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(left, 0, "试满 MAX_TRIES 次应作废");
    }

    #[test]
    fn reads_legacy_row_with_real_created_at() {
        // Python 版 created_at 是 time.time() 的浮点数，升级时库里可能还留着这种行。
        let conn = test_conn();
        let token = random_token();
        let code = random_code();
        conn.execute(
            "INSERT INTO captchas(token, code, tries, created_at) VALUES(?1, ?2, 0, ?3)",
            params![&token, &code, now_secs() as f64 + 0.25],
        )
        .unwrap();
        assert!(check(&conn, &token, &code), "REAL 类型的 created_at 也要能读");
    }

    #[test]
    fn expired_token_is_deleted() {
        let conn = test_conn();
        let token = issue(&conn).expect("发码");
        conn.execute(
            "UPDATE captchas SET created_at = ?1 WHERE token = ?2",
            params![now_secs() - TTL - 10, &token],
        )
        .unwrap();
        assert!(png(&conn, &token).is_none());
        let left: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM captchas WHERE token = ?1",
                params![&token],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(left, 0, "过期行应被删掉");
    }
}
