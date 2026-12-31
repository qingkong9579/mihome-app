//! 米家官方设备图片解析（未适配的「其他设备」不再一律显示 MI 图标）。
//!
//! 解析优先级（与米家 App 的设备封面逻辑一致，全部来自小米官方接口 / 官方 CDN）：
//! 1. 设备列表原始条目自带的封面：`devPicInfo.logo`（用户上传的封面）→ `icon` / `icon_real` /
//!    `deviceIcon` / `iconUrl`；
//! 2. 设备列表的 `subclass_id` → 米家内置「更换图标」目录 `/v2/device/switch_subclass`
//!    的 `proxy_category_icon`；
//! 3. 型号 → 米家产品配置 `/v2/productconfig/single_pull` 的 `icon_real`（开发者上传的拟物图）；
//! 4. 设备列表的 `pd_id` → 既有公开产品图 CDN（`spec::device_image`，兜底）。
//!
//! 2 / 3 走与 miotspec 相同的已签名小米会话；下载后按来源缓存到 `cache/artwork/`，
//! 离线时可直接复用。只接受 http/https 图片、校验文件头魔数并限制大小，不执行任何内容。

use crate::{auth, spec, App};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
const SUBCLASS_TTL: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArtworkRequest {
    pub did: String,
    pub model: String,
    /// 设备列表原始条目里的官方封面地址（可能为相对路径）。
    pub icon_url: String,
    /// 米家 App 内置「更换图标」目录 id（通常是数字，0 / 空表示没有）。
    pub subclass_id: String,
    /// 旧公开产品图 CDN 的显式产品编号（兜底）。
    pub pd_id: String,
}

/// 把设备列表里的封面地址归一化为绝对 http(s) URL。
///
/// - `//cdn...` → `https://cdn...`
/// - `/iotweb-product-center/...` → `https://cdn.fds.api.xiaomi.com/iotweb-product-center/...`
/// - 无前导斜杠的 CDN 相对路径（`iotweb-product-center/x.png`）补 https CDN 前缀
/// - 其他协议（data: / file: / ftp:）一律拒绝
pub fn normalize_artwork_url(raw: &str) -> Option<String> {
    let mut url = raw.trim().to_string();
    if url.is_empty() {
        return None;
    }
    if url.starts_with("//") {
        url = format!("https:{url}");
    } else if url.starts_with('/') {
        url = format!("https://cdn.fds.api.xiaomi.com{url}");
    } else if !url.starts_with("http://") && !url.starts_with("https://") {
        // 见过不带前导斜杠的 CDN 路径：至少要有路径分隔符和扩展名，避免把任意文本拼成 URL。
        // 带 scheme（file: / data: / javascript: / ftp: 等）的一律拒绝，不能再拼成 https 路径。
        if url.split('/').next().unwrap_or("").contains(':') {
            return None;
        }
        if !url.contains('/') || !url.contains('.') {
            return None;
        }
        url = format!("https://cdn.fds.api.xiaomi.com/{}", url.trim_start_matches('/'));
    }
    if url.starts_with("http://") || url.starts_with("https://") {
        Some(url)
    } else {
        None
    }
}

fn non_empty_str(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(|x| x.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn dev_pic_logo(d: &Value) -> Option<String> {
    match d.get("devPicInfo") {
        Some(Value::Object(pic)) => pic
            .get("logo")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        Some(Value::String(s)) => {
            let t = s.trim();
            if t.is_empty() {
                None
            } else if t.starts_with('{') {
                serde_json::from_str::<Value>(t)
                    .ok()
                    .and_then(|v| non_empty_str(&v, "logo"))
            } else {
                Some(t.to_string())
            }
        }
        _ => None,
    }
}

fn subclass_id_of(d: &Value) -> String {
    let pick = |v: &Value| -> Option<String> {
        match v {
            Value::Number(n) => {
                let s = n.to_string();
                if s != "0" { Some(s) } else { None }
            }
            Value::String(s) => {
                let t = s.trim();
                if !t.is_empty() && t != "0" { Some(t.to_string()) } else { None }
            }
            _ => None,
        }
    };
    d.get("subclass_id")
        .or_else(|| d.get("subclassId"))
        .and_then(pick)
        .or_else(|| {
            d.get("extra")
                .and_then(|e| e.get("subclass_id"))
                .and_then(pick)
        })
        .unwrap_or_default()
}

/// 从 `/home/device_list` 的单个原始条目提取官方封面地址与 subclass_id。
/// 返回 `(icon_url, subclass_id)`，没有时为空字符串。
pub fn extract_device_artwork(d: &Value) -> (String, String) {
    let mut icon = String::new();
    if let Some(logo) = dev_pic_logo(d) {
        if let Some(u) = normalize_artwork_url(&logo) {
            icon = u;
        }
    }
    if icon.is_empty() {
        for key in ["icon", "icon_real", "deviceIcon", "iconUrl"] {
            if let Some(raw) = non_empty_str(d, key) {
                if let Some(u) = normalize_artwork_url(&raw) {
                    icon = u;
                    break;
                }
            }
        }
    }
    (icon, subclass_id_of(d))
}

/// 解析 `/v2/productconfig/single_pull` 返回里的 `icon_real`（兼容 result 数组 / data / list 包装）。
pub fn parse_icon_real(v: &Value, model: &str) -> Option<String> {
    let rows = if let Some(arr) = v.as_array() {
        arr.as_slice()
    } else {
        for key in ["data", "list", "items", "result"] {
            if let Some(arr) = v.get(key).and_then(|x| x.as_array()) {
                return parse_icon_real(&Value::Array(arr.clone()), model);
            }
        }
        return None;
    };
    let model = model.trim();
    if rows.is_empty() {
        return None;
    }
    let mut first_any: Option<String> = None;
    for row in rows {
        let icon = non_empty_str(row, "icon_real").or_else(|| non_empty_str(row, "icon"));
        let Some(icon) = icon else { continue };
        let row_model = non_empty_str(row, "model").unwrap_or_default();
        if row_model.is_empty() || row_model.eq_ignore_ascii_case(model) {
            if row_model.eq_ignore_ascii_case(model) {
                return Some(icon);
            }
            if first_any.is_none() {
                first_any = Some(icon);
            }
        }
    }
    // 单型号查询时米家可能不返回 model 字段；仅有一个条目时接受它。
    if rows.len() == 1 {
        first_any
    } else {
        None
    }
}

/// 解析 `/v2/device/switch_subclass` 的图标目录：id → proxy_category_icon（绝对 URL）。
pub fn parse_subclass_icons(v: &Value) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let arr = v
        .as_array()
        .or_else(|| v.get("list").and_then(|x| x.as_array()))
        .or_else(|| v.get("result").and_then(|x| x.as_array()))
        .or_else(|| v.get("data").and_then(|x| x.as_array()));
    let Some(arr) = arr else {
        return out;
    };
    for row in arr {
        let id = match row.get("id") {
            Some(Value::Number(n)) => n.to_string(),
            Some(Value::String(s)) => s.trim().to_string(),
            _ => continue,
        };
        if id.is_empty() || id == "0" {
            continue;
        }
        let Some(url) = non_empty_str(row, "proxy_category_icon")
            .and_then(|u| normalize_artwork_url(&u))
        else {
            continue;
        };
        out.insert(id, url);
    }
    out
}

fn fnv1a(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// 缓存键只保留安全 ASCII，避免路径穿越 / 非法文件名字符。
pub fn cache_key(raw: &str) -> String {
    let s: String = raw
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .take(96)
        .collect();
    if s.is_empty() {
        format!("img-{:016x}", fnv1a(raw))
    } else {
        s
    }
}

fn cache_dir() -> PathBuf {
    crate::store::dir().join("cache").join("artwork")
}

fn existing_cached(key: &str) -> Option<PathBuf> {
    let dir = cache_dir();
    for ext in ["png", "jpg", "webp", "gif"] {
        let p = dir.join(format!("{key}.{ext}"));
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// 按文件头魔数判断图片格式，返回扩展名；不是支持的位图返回 None。
pub fn image_ext(bytes: &[u8]) -> Option<&'static str> {
    if bytes.len() >= 8 && &bytes[..8] == b"\x89PNG\r\n\x1a\n" {
        Some("png")
    } else if bytes.len() >= 3 && &bytes[..3] == b"\xFF\xD8\xFF" {
        Some("jpg")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else if bytes.len() >= 6 && (&bytes[..6] == b"GIF87a" || &bytes[..6] == b"GIF89a") {
        Some("gif")
    } else {
        None
    }
}

/// 下载官方图片到 `cache/artwork/<key>.<ext>`（已有缓存直接返回）。
pub async fn download_cached(
    client: &reqwest::Client,
    url: &str,
    key: &str,
) -> Result<PathBuf, String> {
    let key = cache_key(key);
    if let Some(p) = existing_cached(&key) {
        return Ok(p);
    }
    let Some(url) = normalize_artwork_url(url) else {
        return Err("图片地址不是合法的 http(s) URL".into());
    };
    let resp = client
        .get(&url)
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| format!("下载失败：{e}"))?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status().as_u16()));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("读取图片失败：{e}"))?;
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err(format!("图片过大（{} 字节）", bytes.len()));
    }
    if bytes.len() < 32 {
        return Err("图片内容为空或过小".into());
    }
    let Some(ext) = image_ext(&bytes) else {
        return Err("返回内容不是可识别的 PNG / JPEG / WebP / GIF 图片".into());
    };
    let dir = cache_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建图片缓存目录失败：{e}"))?;
    let path = dir.join(format!("{key}.{ext}"));
    std::fs::write(&path, &bytes).map_err(|e| format!("写入图片缓存失败：{e}"))?;
    Ok(path)
}

fn subclass_cache() -> &'static Mutex<Option<(Instant, HashMap<String, String>)>> {
    static CACHE: OnceLock<Mutex<Option<(Instant, HashMap<String, String>)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

async fn signed_call(app: &App, path: &str, body: Value) -> Result<Value, String> {
    let (client, sess) = {
        let st = app
            .0
            .lock()
            .map_err(|_| "账号状态不可用".to_string())?;
        let s = st
            .session
            .clone()
            .ok_or_else(|| "请先登录小米账号，再获取官方设备图片".to_string())?;
        (st.client.clone(), s)
    };
    let v = auth::api_call(&client, &sess, path, body).await?;
    let code = v.get("code").and_then(|c| c.as_i64()).unwrap_or(0);
    if code != 0 {
        let msg = v.get("message").and_then(|x| x.as_str()).unwrap_or("");
        return Err(format!("{path} 返回 code={code} {msg}"));
    }
    Ok(v.get("result").cloned().unwrap_or(v))
}

async fn subclass_icon_url(app: &App, id: &str) -> Result<String, String> {
    if let Ok(guard) = subclass_cache().lock() {
        if let Some((at, map)) = guard.as_ref() {
            if at.elapsed() < SUBCLASS_TTL {
                return map
                    .get(id)
                    .cloned()
                    .ok_or_else(|| format!("米家图标目录没有 id={id}"));
            }
        }
    }
    let result = signed_call(app, "/v2/device/switch_subclass", json!({})).await?;
    let map = parse_subclass_icons(&result);
    let found = map
        .get(id)
        .cloned()
        .ok_or_else(|| format!("米家图标目录没有 id={id}"));
    if let Ok(mut guard) = subclass_cache().lock() {
        *guard = Some((Instant::now(), map));
    }
    found
}

/// 解析并缓存官方设备图片。依次尝试：设备列表自带封面 → 替换图标目录 → 产品配置 icon_real
/// → pd_id 公开产品图 CDN。全部失败时返回聚合后的中文错误。
pub async fn resolve_official_artwork(
    app: &App,
    req: &ArtworkRequest,
) -> Result<PathBuf, String> {
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(8))
        .timeout(Duration::from_secs(25))
        .build()
        .map_err(|e| format!("初始化图片下载客户端失败：{e}"))?;
    resolve_with_client(app, req, &client).await
}

pub async fn resolve_with_client(
    app: &App,
    req: &ArtworkRequest,
    client: &reqwest::Client,
) -> Result<PathBuf, String> {
    let mut errors: Vec<String> = Vec::new();

    // 1) 设备列表自带封面（devPicInfo.logo / icon / icon_real / deviceIcon / iconUrl）
    if let Some(url) = normalize_artwork_url(&req.icon_url) {
        let key = format!(
            "direct-{:016x}",
            fnv1a(&format!("{}|{}", req.did.trim(), url))
        );
        match download_cached(client, &url, &key).await {
            Ok(p) => return Ok(p),
            Err(e) => errors.push(format!("设备列表封面下载失败：{e}")),
        }
    }

    // 2) 米家内置「更换图标」目录（subclass_id → proxy_category_icon）
    let sub = req.subclass_id.trim();
    if !sub.is_empty() && sub != "0" {
        let key = format!("subclass-{}", cache_key(sub));
        if let Some(p) = existing_cached(&key) {
            return Ok(p);
        }
        match subclass_icon_url(app, sub).await {
            Ok(url) => match download_cached(client, &url, &key).await {
                Ok(p) => return Ok(p),
                Err(e) => errors.push(format!("替换图标下载失败：{e}")),
            },
            Err(e) => errors.push(format!("查询米家替换图标失败：{e}")),
        }
    }

    // 3) 产品配置 icon_real（开发者 / 官方为型号上传的拟物图）
    let model = req.model.trim();
    if !model.is_empty() {
        let key = format!("model-{}", cache_key(model));
        if let Some(p) = existing_cached(&key) {
            return Ok(p);
        }
        match signed_call(
            app,
            "/v2/productconfig/single_pull",
            json!({"models": [model], "keys": ["model", "name", "icon_real"]}),
        )
        .await
        {
            Ok(result) => match parse_icon_real(&result, model)
                .and_then(|raw| normalize_artwork_url(&raw))
            {
                Some(url) => match download_cached(client, &url, &key).await {
                    Ok(p) => return Ok(p),
                    Err(e) => errors.push(format!("产品配置 icon_real 下载失败：{e}")),
                },
                None => errors.push(format!("官方产品配置没有 {model} 的 icon_real")),
            },
            Err(e) => errors.push(format!("查询官方产品配置失败：{e}")),
        }
    }

    // 4) 旧 pd_id 公开产品图 CDN 兜底
    let pd = req.pd_id.trim();
    if !pd.is_empty() {
        match spec::device_image(client, pd).await {
            Ok(_) => {
                let p = spec::cached_image_path(pd);
                if p.is_file() {
                    return Ok(p);
                }
                errors.push("公开产品图缓存文件不存在".into());
            }
            Err(e) => errors.push(format!("公开产品图 CDN 失败：{e}")),
        }
    }

    Err(if errors.is_empty() {
        "没有可用的官方设备图来源（设备列表未提供 icon_url / subclass_id / model / pd_id）".into()
    } else {
        errors.join("；")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_official_artwork_urls_and_rejects_unsafe_schemes() {
        assert_eq!(
            normalize_artwork_url("//cdn.fds.api.xiaomi.com/a.png").unwrap(),
            "https://cdn.fds.api.xiaomi.com/a.png"
        );
        assert_eq!(
            normalize_artwork_url("/iotweb-product-center/123.png").unwrap(),
            "https://cdn.fds.api.xiaomi.com/iotweb-product-center/123.png"
        );
        assert_eq!(
            normalize_artwork_url("iotweb-product-center/123.png").unwrap(),
            "https://cdn.fds.api.xiaomi.com/iotweb-product-center/123.png"
        );
        assert_eq!(
            normalize_artwork_url(" https://example.com/x.webp ").unwrap(),
            "https://example.com/x.webp"
        );
        assert!(normalize_artwork_url("").is_none());
        assert!(normalize_artwork_url("data:image/png;base64,AAAA").is_none());
        assert!(normalize_artwork_url("file:///C:/Windows/a.png").is_none());
        assert!(normalize_artwork_url("javascript:alert(1)").is_none());
        assert!(normalize_artwork_url("not-a-url").is_none());
    }

    #[test]
    fn extracts_device_list_artwork_logo_icon_and_subclass_id() {
        let raw = json!({
            "did": "1", "model": "zhimi.airpurifier.mb3", "pd_id": "123",
            "devPicInfo": r#"{"logo":"/custom/logo/abc.png"}"#,
            "icon": "https://cdn.example/icon.png",
            "subclass_id": 42
        });
        let (icon, sub) = extract_device_artwork(&raw);
        assert_eq!(icon, "https://cdn.fds.api.xiaomi.com/custom/logo/abc.png");
        assert_eq!(sub, "42");

        let raw2 = json!({
            "devPicInfo": {"logo": "//cdn.fds.api.xiaomi.com/pic.jpg"},
            "icon": "https://cdn.example/fallback.png",
            "subclassId": "0"
        });
        assert_eq!(extract_device_artwork(&raw2), ("https://cdn.fds.api.xiaomi.com/pic.jpg".to_string(), String::new()));

        let raw3 = json!({"icon": "data:image/png;base64,x", "icon_real": "iotweb-product-center/9.png", "extra": {"subclass_id": "7"}});
        assert_eq!(extract_device_artwork(&raw3), ("https://cdn.fds.api.xiaomi.com/iotweb-product-center/9.png".to_string(), "7".to_string()));

        let raw4 = json!({"subclass_id": 0});
        assert_eq!(extract_device_artwork(&raw4), (String::new(), String::new()));
        let raw5 = json!({"devPicInfo": {"logo": "https://cdn.example/custom.png"}, "icon": "https://cdn.example/default.png"});
        assert_eq!(extract_device_artwork(&raw5).0, "https://cdn.example/custom.png");
    }

    #[test]
    fn parses_product_config_icon_real_and_subclass_catalog() {
        let cfg = json!([
            {"model": "other.model", "icon_real": "https://cdn.example/other.png"},
            {"model": "zhimi.airpurifier.mb3", "name": "空气净化器", "icon_real": "//cdn.fds.api.xiaomi.com/iotweb-product-center/p.png"}
        ]);
        assert_eq!(
            parse_icon_real(&cfg, "zhimi.airpurifier.mb3").unwrap(),
            "//cdn.fds.api.xiaomi.com/iotweb-product-center/p.png"
        );
        assert!(parse_icon_real(&cfg, "missing.model").is_none());
        let wrapped = json!({"data": [{"model": "m", "icon_real": "https://cdn.example/m.png"}]});
        assert_eq!(parse_icon_real(&wrapped, "m").unwrap(), "https://cdn.example/m.png");
        let singleton = json!([{"icon_real": "https://cdn.example/only.png"}]);
        assert_eq!(parse_icon_real(&singleton, "m").unwrap(), "https://cdn.example/only.png");
        assert!(parse_icon_real(&json!({"code": 1}), "m").is_none());

        let cat = json!({"result": [
            {"id": 12, "proxy_category_icon": "/a/b.png"},
            {"id": "13", "proxy_category_icon": "https://cdn.example/13.png"},
            {"id": 0, "proxy_category_icon": "https://cdn.example/zero.png"},
            {"id": 14, "proxy_category_icon": "data:image/png;base64,xx"}
        ]});
        let map = parse_subclass_icons(&cat);
        assert_eq!(map.len(), 2);
        assert_eq!(map.get("12").unwrap(), "https://cdn.fds.api.xiaomi.com/a/b.png");
        assert_eq!(map.get("13").unwrap(), "https://cdn.example/13.png");
        assert!(!map.contains_key("0") && !map.contains_key("14"));
    }

    #[test]
    fn detects_image_magic_cache_keys_and_rejects_unknown_content() {
        assert_eq!(image_ext(b"\x89PNG\r\n\x1a\n0000"), Some("png"));
        assert_eq!(image_ext(b"\xFF\xD8\xFF\xE0xxxx"), Some("jpg"));
        assert_eq!(image_ext(b"RIFF1234WEBPxxxx"), Some("webp"));
        assert_eq!(image_ext(b"GIF89axxxx"), Some("gif"));
        assert_eq!(image_ext(b"<html>not image</html>"), None);
        assert_eq!(image_ext(b"\x89PNG short"), None);

        assert_eq!(cache_key("model-a/b.c d"), "model-a_b.c_d");
        assert_eq!(cache_key("../../evil"), ".._.._evil");
        let empty = cache_key("");
        assert!(empty.starts_with("img-") && empty.len() == 20);
        assert_ne!(cache_key("model-zhimi.airpurifier.mb3"), cache_key("model-yunmi.waterpuri.lx9"));
    }
}
