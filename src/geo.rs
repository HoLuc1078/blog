//! IP 归属地查询（pconline 优先，ip-api 兜底）+ 掩码。
//!
//! 对照 app.py 第 694-830 行（mask_ip / _ip_private / _short_region / _geo_lookup /
//! ip_geo）：
//! - 内网 / 回环 / 链路本地 / 未指定地址一律显示「内网」，解析失败也按私有处理；
//! - 对外只露 60.**.**.67 这类掩码，完整 IP 只留给站长；
//! - 结果进程内缓存：成功 6 小时、失败 10 分钟，最多 2000 条；
//! - 网络请求 3 秒超时，失败快速返回 None，不阻塞请求线程。
#![allow(dead_code)] // 模块内部少量辅助函数只被测试 / 后续扩展用到，先留着

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::str::FromStr;
use std::sync::{LazyLock, OnceLock};
use std::time::Duration;

use parking_lot::Mutex;
use serde_json::Value;

/// 查询成功的结果缓存 6 小时（对齐 _GEO_TTL）。
const GEO_TTL: i64 = 6 * 3600;
/// 查询失败的结果缓存 10 分钟（对齐 _GEO_FAIL_TTL）。
const GEO_FAIL_TTL: i64 = 600;
/// 缓存条数上限（Python 版是 5000 清空，这里收紧到 2000）。
const CACHE_MAX: usize = 2000;
/// 单次 HTTP 超时（Python 是 2.5 秒，这里按要求用 3 秒）。
const HTTP_TIMEOUT: Duration = Duration::from_secs(3);

/// 区域名后缀：展示时去掉「省 / 市 / 自治区」之类的尾巴。
/// 顺序和 app.py 的 _REGION_SUFFIX 一致（先长后短，避免「广西壮族自治区」
/// 被「自治区」先截成「广西壮族」）。
const REGION_SUFFIX: [&str; 7] = [
    "特别行政区",
    "维吾尔自治区",
    "壮族自治区",
    "回族自治区",
    "自治区",
    "省",
    "市",
];

struct CacheEntry {
    at: i64,
    /// None 表示查不到（失败也缓存，避免每次评论都去撞超时）。
    text: Option<String>,
}

static CACHE: LazyLock<Mutex<HashMap<String, CacheEntry>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// 全局复用一个 reqwest Client（连接池 / TLS 会话复用），只建一次。
static CLIENT: OnceLock<Option<reqwest::Client>> = OnceLock::new();

fn now_secs() -> i64 {
    chrono::Utc::now().timestamp()
}

fn client() -> Option<&'static reqwest::Client> {
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .timeout(HTTP_TIMEOUT)
                .connect_timeout(Duration::from_secs(2))
                .user_agent("Mozilla/5.0 (compatible; petal-blog)")
                .build()
                .ok()
        })
        .as_ref()
}

/// IPv4 私有 / 保留地址判断（覆盖 Python 的 is_private/is_loopback/is_reserved/
/// is_link_local 四类）。
fn v4_private(v4: Ipv4Addr) -> bool {
    let o = v4.octets();
    v4.is_private()
        || v4.is_loopback()
        || v4.is_link_local()
        || v4.is_unspecified()
        || v4.is_broadcast()
        || v4.is_documentation()
        || o[0] == 0 // 0.0.0.0/8
        || o[0] >= 240 // 240.0.0.0/4 保留
        || (o[0] == 100 && (16..=31).contains(&o[1])) // 100.64.0.0/10 运营商级 NAT
        || (o[0] == 198 && (o[1] == 18 || o[1] == 19)) // 198.18.0.0/15 基准测试
}

/// 内网 / 回环 / 链路本地 / 未指定地址返回 true；解析失败也按私有处理。
pub fn is_private(ip: &str) -> bool {
    let Ok(addr) = IpAddr::from_str(ip.trim()) else {
        return true;
    };
    match addr {
        IpAddr::V4(v4) => v4_private(v4),
        IpAddr::V6(v6) => {
            // ::ffff:192.168.0.1 这种 IPv4 映射地址按背后的 IPv4 判断。
            if let Some(v4) = v6.to_ipv4_mapped() {
                return v4_private(v4);
            }
            let seg = v6.segments();
            v6.is_loopback()
                || v6.is_unspecified()
                || (seg[0] & 0xfe00) == 0xfc00 // fc00::/7 唯一本地
                || (seg[0] & 0xffc0) == 0xfe80 // fe80::/10 链路本地
                || seg[0] == 0 // ::/8（含 IPv4-compatible 地址）
        }
    }
}

/// 60.**.**.67 / 2001:**:**:**:**:**:**:**1 —— 首尾留着，中间打码。
/// 与 app.py 的 mask_ip 完全一致（IPv6 保留首段和末段）。
pub fn mask(ip: &str) -> String {
    let ip = ip.trim();
    if ip.is_empty() {
        return String::new();
    }
    if ip.contains(':') {
        let parts: Vec<&str> = ip.split(':').filter(|p| !p.is_empty()).collect();
        if parts.len() < 2 {
            return "***".to_string();
        }
        return format!(
            "{}:**:**:**:**:**:**:**{}",
            parts[0],
            parts[parts.len() - 1]
        );
    }
    let parts: Vec<&str> = ip.split('.').collect();
    if parts.len() != 4 {
        return "***".to_string();
    }
    format!("{}.**.**.{}", parts[0], parts[3])
}

/// 去掉「省 / 市 / 自治区 / 特别行政区」后缀（对齐 _short_region）。
fn short_region(name: &str) -> String {
    let name = name.trim();
    for suffix in REGION_SUFFIX {
        if let Some(stripped) = name.strip_suffix(suffix) {
            return stripped.to_string();
        }
    }
    name.to_string()
}

/// 读缓存：Some(Some(文本)) 命中成功；Some(None) 命中失败；None 未命中或已过期。
fn cache_get(ip: &str) -> Option<Option<String>> {
    let now = now_secs();
    let cache = CACHE.lock();
    let hit = cache.get(ip)?;
    let ttl = if hit.text.is_some() {
        GEO_TTL
    } else {
        GEO_FAIL_TTL
    };
    if now - hit.at < ttl {
        Some(hit.text.clone())
    } else {
        None
    }
}

/// 写缓存；满了先清过期项，仍满就整体清空（避免内存被随机 IP 撑爆）。
fn cache_put(ip: &str, text: Option<String>) {
    let now = now_secs();
    let mut cache = CACHE.lock();
    if cache.len() >= CACHE_MAX {
        cache.retain(|_, entry| {
            let ttl = if entry.text.is_some() {
                GEO_TTL
            } else {
                GEO_FAIL_TTL
            };
            now - entry.at < ttl
        });
        if cache.len() >= CACHE_MAX {
            cache.clear();
        }
    }
    cache.insert(ip.to_string(), CacheEntry { at: now, text });
}

/// ip -> 「中国 山东济南联通」。内网返回 Some("内网")，查不到返回 None。
pub async fn lookup(ip: &str) -> Option<String> {
    let ip = ip.trim();
    if ip.is_empty() {
        return None;
    }
    if is_private(ip) {
        return Some("内网".to_string());
    }
    if let Some(hit) = cache_get(ip) {
        return hit;
    }
    let text = lookup_remote(ip).await;
    cache_put(ip, text.clone());
    text
}

async fn lookup_remote(ip: &str) -> Option<String> {
    let client = client()?;
    // 主源 pconline：中文省市 + 中文运营商（「中国 山东济南联通」）。
    // 响应通常是 GBK 编码，先按 UTF-8 严格解、失败再按 GBK 解（对齐 _http_json）。
    if let Some(text) = pconline(client, ip).await {
        return Some(text);
    }
    // 主源失败 / 字段缺失才回退 ip-api（省市中文、运营商英文）。
    ip_api(client, ip).await
}

/// 只把 IPv6 的冒号转义（Python 的 quote(ip) 也会把 : 编成 %3A），
/// IPv4 点分地址保持原样。
fn encode_ip(ip: &str) -> String {
    ip.replace(':', "%3A")
}

/// 把响应字节解成 JSON：先严格 UTF-8，失败再 GBK。
///
/// 对齐 app.py 的 _http_json：raw.decode(enc) 后再 json.loads，
/// utf-8 与 gbk 各试一次，都失败才返回 None。
fn decode_json(bytes: &[u8]) -> Option<Value> {
    if let Ok(text) = std::str::from_utf8(bytes) {
        if let Ok(v) = serde_json::from_str::<Value>(text) {
            return Some(v);
        }
    }
    let (text, _, _) = encoding_rs::GBK.decode(bytes);
    serde_json::from_str::<Value>(&text).ok()
}

/// 字段按字符串取：null / 缺失当空串，其余类型按 Python str() 的风格转一下。
fn value_string(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

/// pconline 返回体 → 「中国 浙江杭州联通」；没有 pro 视为主源失败（对齐
/// _geo_lookup 里 `if d and d.get("pro")` 的判断）。
///
/// 拼装规则照抄 Python：
/// - pro / city 各去掉「省 / 市 / 自治区」后缀；
/// - addr 先去掉空格，再去掉原始的 pro、city 和「中国」，剩下的就是运营商；
/// - city 为空或等于 pro 时 place 只留 pro，否则 pro + city；
/// - 结果 = 「中国 」+ place + isp，最后 strip。
fn pconline_from_json(v: &Value) -> Option<String> {
    let pro_raw = value_string(v.get("pro"));
    if pro_raw.is_empty() {
        return None;
    }
    let city_raw = value_string(v.get("city"));
    let pro = short_region(&pro_raw);
    let city = short_region(&city_raw);

    // addr 形如「浙江省杭州市 联通」：去掉省市名和「中国」后剩下的就是运营商。
    let mut isp = value_string(v.get("addr")).replace(' ', "");
    for piece in [pro_raw.as_str(), city_raw.as_str(), "中国"] {
        isp = isp.replace(piece, "");
    }
    let place = if city.is_empty() || city == pro {
        pro
    } else {
        format!("{pro}{city}")
    };
    Some(format!("中国 {place}{isp}").trim().to_string())
}

/// 主源：pconline 返回中文省市 + 运营商，例如「中国 山东济南联通」。
async fn pconline(client: &reqwest::Client, ip: &str) -> Option<String> {
    let url = format!(
        "https://whois.pconline.com.cn/ipJson.jsp?json=true&ip={}",
        encode_ip(ip)
    );
    let resp = client.get(url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let bytes = resp.bytes().await.ok()?;
    let v = decode_json(&bytes)?;
    pconline_from_json(&v)
}

/// 备用源：省 / 市是中文，运营商是英文（对齐 _geo_lookup 的第二个分支）。
async fn ip_api(client: &reqwest::Client, ip: &str) -> Option<String> {
    let url = format!(
        "http://ip-api.com/json/{}?lang=zh-CN&fields=status,country,regionName,city,isp",
        encode_ip(ip)
    );
    let resp = client.get(url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let bytes = resp.bytes().await.ok()?;
    let v: Value = serde_json::from_slice(&bytes).ok()?;
    if v.get("status").and_then(Value::as_str) != Some("success") {
        return None;
    }

    let pro = short_region(v.get("regionName").and_then(Value::as_str).unwrap_or(""));
    let city = short_region(v.get("city").and_then(Value::as_str).unwrap_or(""));
    let place = if city.is_empty() || city == pro {
        pro
    } else {
        format!("{pro}{city}")
    };
    let country = v
        .get("country")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    let country = if country.is_empty() { "中国" } else { country };
    let isp = v.get("isp").and_then(Value::as_str).unwrap_or("");
    Some(format!("{country} {place}{isp}").trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_addresses() {
        for ip in [
            "127.0.0.1",
            "10.0.0.1",
            "10.255.255.254",
            "172.16.0.1",
            "192.168.1.20",
            "169.254.10.10",
            "0.0.0.0",
            "::1",
            "::",
            "fe80::1",
            "fd00::1",
            "::ffff:192.168.0.1",
            "::ffff:10.1.2.3",
            "",
            "not-an-ip",
        ] {
            assert!(is_private(ip), "{ip} 应判为私有");
        }
        for ip in ["60.12.34.67", "8.8.8.8", "2001:4860:4860::8888"] {
            assert!(!is_private(ip), "{ip} 应判为公网");
        }
    }

    #[test]
    fn mask_ip() {
        assert_eq!(mask("60.12.34.67"), "60.**.**.67");
        assert_eq!(mask("  60.12.34.67  "), "60.**.**.67");
        assert_eq!(mask(""), "");
        assert_eq!(mask("1.2.3"), "***");
        // IPv6：首段 + 末段，和 app.py 的 mask_ip 一致。
        assert_eq!(mask("2001:db8::1"), "2001:**:**:**:**:**:**:**1");
        assert_eq!(mask("::1"), "***");
    }

    #[test]
    fn short_region_suffixes() {
        assert_eq!(short_region("山东省"), "山东");
        assert_eq!(short_region("济南市"), "济南");
        assert_eq!(short_region("广西壮族自治区"), "广西");
        assert_eq!(short_region("内蒙古自治区"), "内蒙古");
        assert_eq!(short_region("香港特别行政区"), "香港");
        assert_eq!(short_region(""), "");
    }

    /// 真实 pconline 响应（60.12.34.67，GBK 编码，JSON 前后带换行）。
    const PCONLINE_GBK_HEX: &str = "0a0a0a0a0a7b226970223a2236302e31322e33342e3637222c2270726f223a22d5e3bdadcaa1222c2270726f436f6465223a22333330303030222c2263697479223a22cec2d6ddcad0222c2263697479436f6465223a22333330333030222c22726567696f6e223a22222c22726567696f6e436f6465223a2230222c2261646472223a22d5e3bdadcaa1cec2d6ddcad020c1aacda8222c22726567696f6e4e616d6573223a22222c22657272223a22227d0a0a0a0a";

    #[test]
    fn gbk_bytes_decode_to_chinese() {
        let bytes = hex::decode(PCONLINE_GBK_HEX).expect("hex 常量");
        // 这段字节不是合法 UTF-8，必须走 GBK 分支（否则测试没意义）。
        assert!(std::str::from_utf8(&bytes).is_err(), "样本应不是 UTF-8");
        let v = decode_json(&bytes).expect("GBK JSON 应能解出");
        assert_eq!(v["pro"], "浙江省");
        assert_eq!(v["city"], "温州市");
        assert_eq!(v["addr"], "浙江省温州市 联通");
    }

    #[test]
    fn pconline_assembly_matches_python() {
        let v: Value = serde_json::from_str(
            r#"{"pro":"浙江省","city":"杭州市","addr":"浙江省杭州市 联通"}"#,
        )
        .unwrap();
        assert_eq!(
            pconline_from_json(&v).as_deref(),
            Some("中国 浙江杭州联通")
        );

        // 直辖市的 city 与 pro 相同：place 只留一个，运营商里把省市名抹掉。
        let v: Value = serde_json::from_str(
            r#"{"pro":"北京市","city":"北京市","addr":"北京市 联通"}"#,
        )
        .unwrap();
        assert_eq!(pconline_from_json(&v).as_deref(), Some("中国 北京联通"));

        // 没有 pro：主源算失败，交给 ip-api。
        let v: Value = serde_json::from_str(r#"{"city":"杭州市"}"#).unwrap();
        assert_eq!(pconline_from_json(&v), None);
    }

    #[test]
    fn cache_respects_ttl_and_failure_ttl() {
        let ip = "203.0.113.250";
        cache_put(ip, Some("中国 测试".to_string()));
        assert_eq!(cache_get(ip), Some(Some("中国 测试".to_string())));

        let ip2 = "203.0.113.251";
        cache_put(ip2, None);
        assert_eq!(cache_get(ip2), Some(None));

        // 手动改旧时间，验证过期后不再命中。
        {
            let mut cache = CACHE.lock();
            if let Some(entry) = cache.get_mut(ip) {
                entry.at = now_secs() - GEO_TTL - 1;
            }
            if let Some(entry) = cache.get_mut(ip2) {
                entry.at = now_secs() - GEO_FAIL_TTL - 1;
            }
        }
        assert_eq!(cache_get(ip), None);
        assert_eq!(cache_get(ip2), None);
    }

    #[tokio::test]
    async fn private_lookup_is_local_and_fast() {
        assert_eq!(lookup("127.0.0.1").await.as_deref(), Some("内网"));
        assert_eq!(lookup("192.168.1.1").await.as_deref(), Some("内网"));
        assert_eq!(lookup("bad-ip").await.as_deref(), Some("内网"));
        assert_eq!(lookup("").await, None);
    }
}
