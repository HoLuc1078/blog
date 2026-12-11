//! 从 static/bg.jpg 提取主色，生成 CSS 变量块（对齐 theme.py）。
//!
//! 做法与 theme.py 一致：缩图 -> 逐像素 HSV -> 以「饱和度^1.6 × 亮度^0.7」为权重
//! 投票找主色相族 -> 在该色相族内加权平均饱和度 -> 按固定明度档位生成整套深色
//! UI 配色（--accent / --accent-2 / --solid-* / --bg-grad ...）。
//! 文件不存在或解码失败返回空串，调用方继续用内置默认配色。
#![allow(dead_code)] // 模块内部少量辅助函数只被测试 / 后续扩展用到，先留着

use std::path::Path;

use image::imageops::FilterType;

/// 色相分桶数（对齐 theme.py 的 bins=24）。
const BINS: usize = 24;
/// 缩图上限（theme.py 是 thumbnail((96, 96))）。
const THUMB: u32 = 96;

fn clamp(x: f64, lo: f64, hi: f64) -> f64 {
    if x < lo {
        lo
    } else if x > hi {
        hi
    } else {
        x
    }
}

/// colorsys.rgb_to_hsv 的逐行移植：输入 0..255，输出 h/s/v 都在 0..1。
fn rgb_to_hsv(r: u8, g: u8, b: u8) -> (f64, f64, f64) {
    let r = r as f64 / 255.0;
    let g = g as f64 / 255.0;
    let b = b as f64 / 255.0;
    let maxc = r.max(g).max(b);
    let minc = r.min(g).min(b);
    let v = maxc;
    if (minc - maxc).abs() < f64::EPSILON {
        return (0.0, 0.0, v);
    }
    let s = (maxc - minc) / maxc;
    let denom = maxc - minc;
    let rc = (maxc - r) / denom;
    let gc = (maxc - g) / denom;
    let bc = (maxc - b) / denom;
    let mut h = if (r - maxc).abs() < f64::EPSILON {
        bc - gc
    } else if (g - maxc).abs() < f64::EPSILON {
        2.0 + rc - bc
    } else {
        4.0 + gc - rc
    };
    h = (h / 6.0).rem_euclid(1.0);
    (h, s, v)
}

/// colorsys._v：HLS -> RGB 的单通道辅助函数。
fn hue_channel(m1: f64, m2: f64, hue: f64) -> f64 {
    let hue = hue.rem_euclid(1.0);
    if hue < 1.0 / 6.0 {
        m1 + (m2 - m1) * hue * 6.0
    } else if hue < 0.5 {
        m2
    } else if hue < 2.0 / 3.0 {
        m1 + (m2 - m1) * (2.0 / 3.0 - hue) * 6.0
    } else {
        m1
    }
}

/// colorsys.hls_to_rgb：注意参数顺序是 (h, l, s)，和 Python 一致。
fn hls_to_rgb(h: f64, l: f64, s: f64) -> (f64, f64, f64) {
    if s <= 0.0 {
        return (l, l, l);
    }
    let m2 = if l <= 0.5 {
        l * (1.0 + s)
    } else {
        l + s - l * s
    };
    let m1 = 2.0 * l - m2;
    (
        hue_channel(m1, m2, h + 1.0 / 3.0),
        hue_channel(m1, m2, h),
        hue_channel(m1, m2, h - 1.0 / 3.0),
    )
}

/// theme.py 的 _hex(h, s, l)：HLS -> #rrggbb。
fn to_hex(h: f64, s: f64, l: f64) -> String {
    let (r, g, b) = hls_to_rgb(
        h.rem_euclid(1.0),
        clamp(l, 0.0, 1.0),
        clamp(s, 0.0, 1.0),
    );
    let byte = |x: f64| -> u8 { (x * 255.0).round().clamp(0.0, 255.0) as u8 };
    format!("#{:02x}{:02x}{:02x}", byte(r), byte(g), byte(b))
}

/// theme.py 的 _hsla：hsla(角度, 百分比, 百分比, alpha)。
fn to_hsla(h: f64, s: f64, l: f64, a: &str) -> String {
    format!(
        "hsla({}, {}%, {}%, {})",
        (h.rem_euclid(1.0) * 360.0).round() as i64,
        (clamp(s, 0.0, 1.0) * 100.0).round() as i64,
        (clamp(l, 0.0, 1.0) * 100.0).round() as i64,
        a
    )
}

/// 主色相族：hue/sat/light 都是 0..1。
struct Info {
    hue: f64,
    sat: f64,
    light: f64,
}

/// 与 theme.py 的 analyse(path)：缩图后按权重投票找主色相族。
fn analyse(path: &Path) -> Option<Info> {
    let rgb = image::open(path).ok()?.to_rgb8();
    let (w, h) = rgb.dimensions();
    // 对齐 PIL 的 thumbnail((96, 96))：保持长宽比、只缩不放。
    let scale = (THUMB as f64 / w as f64)
        .min(THUMB as f64 / h as f64)
        .min(1.0);
    let small = if scale < 1.0 {
        let nw = ((w as f64 * scale).round() as u32).max(1);
        let nh = ((h as f64 * scale).round() as u32).max(1);
        image::imageops::resize(&rgb, nw, nh, FilterType::CatmullRom)
    } else {
        rgb
    };

    let mut hist = [0.0f64; BINS];
    let mut sum_s = [0.0f64; BINS];
    let mut sum_v = 0.0f64;
    let mut n = 0u64;

    for p in small.pixels() {
        let (hue, s, v) = rgb_to_hsv(p[0], p[1], p[2]);
        sum_v += v;
        n += 1;
        if s < 0.14 || v < 0.12 {
            // 跳过灰白黑：看着有颜色其实没有。
            continue;
        }
        let weight = s.powf(1.6) * v.powf(0.7);
        let i = ((hue * BINS as f64) as usize).min(BINS - 1);
        hist[i] += weight;
        sum_s[i] += s * weight;
    }
    if n == 0 {
        return None;
    }

    let light = sum_v / n as f64;
    if hist.iter().sum::<f64>() <= 0.0 {
        // 整张图接近灰：给一套低饱和中性紫。
        return Some(Info {
            hue: 0.72,
            sat: 0.12,
            light,
        });
    }

    // 峰值桶（并列取第一个，和 Python 的 max(range(bins)) 一致）。
    let peak = hist
        .iter()
        .enumerate()
        .fold(0usize, |best, (i, &v)| if v > hist[best] { i } else { best });

    // 峰值附近 3 个桶按圆周平均，色相更稳。
    let mut hx = 0.0f64;
    let mut hy = 0.0f64;
    let mut wsum = 0.0f64;
    let mut ssum = 0.0f64;
    for off in [-1i32, 0, 1] {
        let j = ((peak as i32 + off).rem_euclid(BINS as i32)) as usize;
        if hist[j] <= 0.0 {
            continue;
        }
        let ang = (j as f64 + 0.5) / BINS as f64 * std::f64::consts::TAU;
        hx += ang.cos() * hist[j];
        hy += ang.sin() * hist[j];
        wsum += hist[j];
        ssum += sum_s[j];
    }
    let hue = hy.atan2(hx) / std::f64::consts::TAU;
    Some(Info {
        hue: hue.rem_euclid(1.0),
        sat: if wsum > 0.0 { ssum / wsum } else { 0.3 },
        light,
    })
}

/// 整套配色（对齐 theme.py 的 palette）。
struct Palette {
    accent: String,
    accent2: String,
    accent_deep: String,
    deep: String,
    side: String,
    board: String,
    card: String,
    card_hover: String,
    bg: String,
    topbar: String,
    grad: String,
}

fn palette(path: &Path) -> Option<Palette> {
    let info = analyse(path)?;
    let h = info.hue;
    let acc_s = clamp((0.55f64).max(info.sat * 1.9), 0.45, 0.90); // 主体色（强调色）
    let base_s = clamp(info.sat * 1.35, 0.16, 0.42); // 深色块
    let lift = clamp((info.light - 0.45) * 0.25, -0.03, 0.05); // 底图亮则深色块略提亮

    Some(Palette {
        accent: to_hex(h, acc_s, 0.63 + lift * 0.4),
        accent2: to_hex(h, acc_s * 0.95, 0.78 + lift * 0.3),
        accent_deep: to_hex(h, acc_s, 0.49 + lift * 0.4),
        deep: to_hex(h, base_s, 0.16 + lift),
        side: to_hex(h, base_s, 0.20 + lift),
        board: to_hex(h, base_s, 0.23 + lift),
        card: to_hex(h, base_s, 0.28 + lift),
        card_hover: to_hex(h, base_s * 0.95, 0.36 + lift),
        bg: to_hex(h, base_s, 0.18 + lift),
        topbar: to_hsla(h, base_s, 0.20 + lift, "0.72"),
        grad: format!(
            "linear-gradient(160deg, {} 0%, {} 58%, {} 100%)",
            to_hex(h, base_s, 0.21 + lift),
            to_hex(h, base_s, 0.27 + lift),
            to_hex(h + 0.03, base_s, 0.37 + lift)
        ),
    })
}

/// 返回 ":root{...}" 形式的 CSS 变量；取色失败返回空串（用内置默认配色）。
pub fn css(bg: &std::path::Path) -> String {
    let Some(p) = palette(bg) else {
        return String::new();
    };
    let vals = [
        ("--accent", p.accent.as_str()),
        ("--accent-2", p.accent2.as_str()),
        ("--accent-deep", p.accent_deep.as_str()),
        ("--solid-deep", p.deep.as_str()),
        ("--solid-side", p.side.as_str()),
        ("--solid-board", p.board.as_str()),
        ("--solid-card", p.card.as_str()),
        ("--card-hover", p.card_hover.as_str()),
        ("--bg-base", p.bg.as_str()),
        ("--topbar-bg", p.topbar.as_str()),
        ("--bg-grad", p.grad.as_str()),
    ];
    let mut out = String::from(":root{");
    for (key, value) in vals {
        out.push_str(key);
        out.push(':');
        out.push_str(value);
        out.push(';');
    }
    out.push('}');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bg_jpg_generates_css() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("static")
            .join("bg.jpg");
        assert!(path.is_file(), "测试依赖仓库里的 static/bg.jpg");
        let out = css(&path);
        assert!(out.contains(":root"), "缺少 :root：{out}");
        assert!(out.contains("--accent"), "缺少 --accent：{out}");
        assert!(out.starts_with(":root{") && out.ends_with('}'));
        assert!(out.contains("--bg-grad:linear-gradient(160deg, "));
        // 每个变量都必须以分号结束。
        assert!(out.contains("--accent-2:#"));
        assert!(out.contains("--topbar-bg:hsla("));
    }

    #[test]
    fn missing_or_broken_file_returns_empty() {
        assert_eq!(css(Path::new("static/__no_such_bg__.jpg")), "");
        let dir = std::env::temp_dir().join("petal-theme-broken.jpg");
        std::fs::write(&dir, b"not a jpeg").expect("写临时文件");
        assert_eq!(css(&dir), "");
        let _ = std::fs::remove_file(&dir);
    }

    #[test]
    fn gray_image_uses_neutral_fallback() {
        // 整张图接近灰：走 theme.py 的「低饱和中性紫」分支（hue=0.72）。
        let path = std::env::temp_dir().join("petal-theme-gray.png");
        let mut img = image::RgbImage::new(12, 8);
        for px in img.pixels_mut() {
            *px = image::Rgb([128, 128, 128]);
        }
        img.save(&path).expect("写灰度测试图");
        let out = css(&path);
        let _ = std::fs::remove_file(&path);
        assert!(out.starts_with(":root{"), "{out}");
        // 0.72 * 360 = 259.2 → 259
        assert!(out.contains("--topbar-bg:hsla(259, "), "{out}");
        assert!(out.contains("--accent:#"), "{out}");
    }

    #[test]
    fn hsv_known_values() {
        // 纯红：h=0, s=1, v=1。
        let (h, s, v) = rgb_to_hsv(255, 0, 0);
        assert!(h.abs() < 1e-9 && (s - 1.0).abs() < 1e-9 && (v - 1.0).abs() < 1e-9);
        // 纯绿：h=1/3。
        let (h, _, _) = rgb_to_hsv(0, 255, 0);
        assert!((h - 1.0 / 3.0).abs() < 1e-9);
        // 灰：s=0。
        let (_, s, _) = rgb_to_hsv(128, 128, 128);
        assert!(s.abs() < 1e-9);
    }
}
