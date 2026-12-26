//! 设备素材与规格：产品图（IoT 产品中心 CDN）与 MIoT spec（home.miot-spec.com + miot-spec.org）。
//! 都走本机 HTTPS（reqwest native-tls），结果缓存到 `<数据目录>\cache\`，断网也能复用。

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::Duration;

const IMG_CDN: &str = "https://cnbj1.fds.api.xiaomi.com/iotweb-product-center/";
const SPEC_SITE: &str = "https://home.miot-spec.com/spec/";
const SPEC_API: &str = "https://miot-spec.org/miot-spec-v2/instance?type=";

fn cache_dir() -> PathBuf {
    let d = crate::store::dir().join("cache");
    let _ = std::fs::create_dir_all(&d);
    d
}

fn key_of(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_' || *c == '.')
        .collect()
}

/// 产品图地址（按设备列表里的 pd_id）。
pub fn image_url(pd_id: &str) -> String {
    format!("{}{}.png", IMG_CDN, pd_id)
}

/// 产品图：优先读缓存，否则下载后缓存，返回 data URL 给前端（避免 WebView 直连 CDN 的差异）。
pub async fn device_image(client: &reqwest::Client, pd_id: &str) -> Result<Value, String> {
    let pd_id = pd_id.trim();
    if pd_id.is_empty() || !pd_id.chars().all(|c| c.is_ascii_digit()) {
        return Err("没有可用的产品图 ID".into());
    }
    let path = cache_dir().join(format!("img-{}.png", pd_id));
    let bytes = if let Ok(b) = std::fs::read(&path) {
        b
    } else {
        let url = image_url(pd_id);
        let r = client
            .get(&url)
            .timeout(Duration::from_secs(20))
            .send()
            .await
            .map_err(|e| format!("产品图下载失败：{}", e))?;
        if !r.status().is_success() {
            return Err(format!("产品图 HTTP {}", r.status()));
        }
        let b = r.bytes().await.map_err(|e| e.to_string())?.to_vec();
        if b.len() > 4 * 1024 * 1024 {
            return Err("产品图过大".into());
        }
        let _ = std::fs::write(&path, &b);
        b
    };
    Ok(json!({
        "pd_id": pd_id,
        "url": image_url(pd_id),
        "data_url": format!("data:image/png;base64,{}", B64.encode(&bytes)),
        "bytes": bytes.len(),
    }))
}

fn find_urn(html: &str) -> Option<String> {
    let marker = "urn:miot-spec-v2:device:";
    let i = html.find(marker)?;
    let rest = &html[i..];
    let end = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == ':' || c == '-' || c == '_'))
        .unwrap_or(rest.len().min(160));
    let urn = &rest[..end];
    if urn.len() > marker.len() + 4 && urn.matches(':').count() >= 5 {
        Some(urn.to_string())
    } else {
        None
    }
}

/// 从属性 type 里取最后一段做机器可读键，如 `urn:miot-spec-v2:property:on:...` → `on`。
fn tail_key(t: &str) -> String {
    let parts: Vec<&str> = t.split(':').collect();
    // urn:miot-spec-v2:property:on:00000006:model:1 → 取第 4 段
    parts.get(3).copied().unwrap_or("").to_string()
}

fn normalize(inst: &Value, urn: &str, model: &str) -> Value {
    let mut services = Vec::new();
    for svc in inst
        .get("services")
        .and_then(|s| s.as_array())
        .cloned()
        .unwrap_or_default()
    {
        let siid = svc.get("iid").and_then(|v| v.as_u64()).unwrap_or(0);
        let sdesc = svc
            .get("description")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let mut props = Vec::new();
        for p in svc
            .get("properties")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default()
        {
            let piid = p.get("iid").and_then(|v| v.as_u64()).unwrap_or(0);
            let ptype = p.get("type").and_then(|v| v.as_str()).unwrap_or("");
            let access: Vec<String> = p
                .get("access")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            let format = p.get("format").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let unit = p
                .get("unit")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let range = p
                .get("value-range")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            props.push(json!({
                "siid": siid,
                "piid": piid,
                "key": tail_key(ptype),
                "name": p.get("description").and_then(|v| v.as_str()).unwrap_or(""),
                "format": format,
                "unit": unit,
                "range": range,
                "readable": access.iter().any(|a| a == "read"),
                "writable": access.iter().any(|a| a == "write"),
            }));
        }
        let mut acts = Vec::new();
        for a in svc
            .get("actions")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default()
        {
            acts.push(json!({
                "siid": siid,
                "aiid": a.get("iid").and_then(|v| v.as_u64()).unwrap_or(0),
                "key": tail_key(a.get("type").and_then(|v| v.as_str()).unwrap_or("")),
                "name": a.get("description").and_then(|v| v.as_str()).unwrap_or(""),
            }));
        }
        services.push(json!({
            "siid": siid,
            "name": sdesc,
            "props": props,
            "actions": acts,
        }));
    }
    json!({
        "model": model,
        "urn": urn,
        "name": inst.get("description").and_then(|v| v.as_str()).unwrap_or(""),
        "services": services,
        "cached": false,
    })
}

/// 拉取并规范化设备规格（带磁盘缓存）。
pub async fn spec_for(client: &reqwest::Client, model: &str) -> Result<Value, String> {
    let model = model.trim();
    if model.is_empty() {
        return Err("这个设备没有 model".into());
    }
    let cache = cache_dir().join(format!("spec-{}.json", key_of(model)));
    if let Ok(raw) = std::fs::read_to_string(&cache) {
        if let Ok(mut v) = serde_json::from_str::<Value>(&raw) {
            if let Some(o) = v.as_object_mut() {
                o.insert("cached".into(), json!(true));
            }
            return Ok(v);
        }
    }

    let site = format!("{}{}", SPEC_SITE, model);
    let html = client
        .get(&site)
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .map_err(|e| format!("规格站不可达：{}", e))?
        .text()
        .await
        .map_err(|e| e.to_string())?;
    let urn = find_urn(&html)
        .ok_or_else(|| format!("{} 不是标准 MIoT 设备（规格站没有对应条目）", model))?;

    let api = format!("{}{}", SPEC_API, urn);
    let inst: Value = client
        .get(&api)
        .timeout(Duration::from_secs(25))
        .send()
        .await
        .map_err(|e| format!("规格接口不可达：{}", e))?
        .json()
        .await
        .map_err(|e| format!("规格接口返回异常：{}", e))?;

    let mut out = normalize(&inst, &urn, model);
    if let Ok(txt) = serde_json::to_string(&out) {
        let _ = std::fs::write(&cache, txt);
    }
    if let Some(o) = out.as_object_mut() {
        o.insert("cached".into(), json!(false));
    }
    Ok(out)
}
