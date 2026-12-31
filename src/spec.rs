//! 设备素材与规格：产品图（IoT 产品中心 CDN）与 MIoT spec（home.miot-spec.com + miot-spec.org）。
//! 都走本机 HTTPS（reqwest native-tls），结果缓存到 `<数据目录>\cache\`，断网也能复用。

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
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

/// 已缓存的设备产品图路径（只有成功调用过 `device_image` 后才存在）。
pub fn cached_image_path(pd_id: &str) -> PathBuf {
    cache_dir().join(format!("img-{}.png", key_of(pd_id)))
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
            // 枚举属性（模式 / 风速档等）的可选值与文案；通用设备页和 AI 适配都要用。
            let values: Vec<Value> = p
                .get("value-list")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .map(|it| {
                            json!({
                                "value": it.get("value").cloned().unwrap_or(Value::Null),
                                "label": it
                                    .get("description")
                                    .and_then(|d| d.as_str())
                                    .unwrap_or(""),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            props.push(json!({
                "siid": siid,
                "piid": piid,
                "key": tail_key(ptype),
                "name": p.get("description").and_then(|v| v.as_str()).unwrap_or(""),
                "format": format,
                "unit": unit,
                "range": range,
                "values": values,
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
    let hash = hash_of(&urn, model, &services);
    json!({
        "model": model,
        "urn": urn,
        "hash": hash,
        "name": inst.get("description").and_then(|v| v.as_str()).unwrap_or(""),
        "services": services,
        "cached": false,
    })
}

/// 规格内容指纹：urn + model + 规范化 services 的 SHA-256 前 16 位十六进制。
/// 适配档（profile）按它判断缓存是否仍然对应当前规格。
pub fn hash_of(urn: &str, model: &str, services: &[Value]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(urn.as_bytes());
    hasher.update(b"\n");
    hasher.update(model.as_bytes());
    hasher.update(b"\n");
    if let Ok(raw) = serde_json::to_string(services) {
        hasher.update(raw.as_bytes());
    }
    let digest = hasher.finalize();
    digest.iter().take(8).map(|b| format!("{:02x}", b)).collect()
}

/// 拉取并规范化设备规格（带磁盘缓存）。
pub async fn spec_for(client: &reqwest::Client, model: &str) -> Result<Value, String> {
    let model = model.trim();
    if model.is_empty() {
        return Err("这个设备没有 model".into());
    }
    let cache = cache_dir().join(format!("spec-{}.json", key_of(model)));
    // 0.4.x 的旧缓存没有 `values`（枚举可选值）：联网刷新一次；网络失败时仍可退回旧缓存。
    let mut stale_cache: Option<Value> = None;
    if let Ok(raw) = std::fs::read_to_string(&cache) {
        if let Ok(mut v) = serde_json::from_str::<Value>(&raw) {
            let missing_values = v
                .get("services")
                .and_then(|s| s.as_array())
                .map(|arr| {
                    arr.iter().any(|svc| {
                        svc.get("props")
                            .and_then(|p| p.as_array())
                            .map(|ps| ps.iter().any(|p| p.get("values").is_none()))
                            .unwrap_or(false)
                    })
                })
                .unwrap_or(true);
            if missing_values {
                let urn = v.get("urn").and_then(|u| u.as_str()).unwrap_or("").to_string();
                let m = v.get("model").and_then(|u| u.as_str()).unwrap_or(model).to_string();
                let services = v
                    .get("services")
                    .and_then(|s| s.as_array())
                    .cloned()
                    .unwrap_or_default();
                let h = hash_of(&urn, &m, &services);
                if let Some(o) = v.as_object_mut() {
                    o.insert("hash".into(), json!(h));
                }
                stale_cache = Some(v);
            } else {
                // 旧缓存缺少 hash 时补算指纹并回写，避免缓存永远不匹配新适配档。
                let missing_hash = v
                    .get("hash")
                    .and_then(|h| h.as_str())
                    .map(|h| h.is_empty())
                    .unwrap_or(true);
                if missing_hash {
                    let urn = v.get("urn").and_then(|u| u.as_str()).unwrap_or("").to_string();
                    let m = v
                        .get("model")
                        .and_then(|u| u.as_str())
                        .unwrap_or(model)
                        .to_string();
                    let services = v
                        .get("services")
                        .and_then(|s| s.as_array())
                        .cloned()
                        .unwrap_or_default();
                    let h = hash_of(&urn, &m, &services);
                    if let Some(o) = v.as_object_mut() {
                        o.insert("hash".into(), json!(h));
                    }
                    if let Ok(txt) = serde_json::to_string(&v) {
                        let _ = std::fs::write(&cache, txt);
                    }
                }
                if let Some(o) = v.as_object_mut() {
                    o.insert("cached".into(), json!(true));
                }
                return Ok(v);
            }
        }
    }

    let fetched: Result<Value, String> = async {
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
        Ok(normalize(&inst, &urn, model))
    }
    .await;

    match fetched {
        Ok(mut out) => {
            if let Ok(txt) = serde_json::to_string(&out) {
                let _ = std::fs::write(&cache, txt);
            }
            if let Some(o) = out.as_object_mut() {
                o.insert("cached".into(), json!(false));
            }
            Ok(out)
        }
        Err(e) => match stale_cache {
            Some(mut v) => {
                if let Some(o) = v.as_object_mut() {
                    o.insert("cached".into(), json!(true));
                }
                Ok(v)
            }
            None => Err(e),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_extracts_value_list_and_stable_hash() {
        let inst = json!({
            "description": "演示空调",
            "services": [{
                "iid": 2, "description": "空调", "properties": [
                    {"iid": 1, "type": "urn:miot-spec-v2:property:on:00000006:demo:1", "description": "开关", "format": "bool", "access": ["read", "write"]},
                    {"iid": 2, "type": "urn:miot-spec-v2:property:mode:00000008:demo:1", "description": "模式", "format": "uint8", "access": ["read", "write"], "value-list": [{"value": 0, "description": "自动"}, {"value": 2, "description": "制冷"}], "value-range": [0, 8, 1]}
                ],
                "actions": []
            }]
        });
        let urn = "urn:miot-spec-v2:device:air-conditioner:0000A004:demo:1";
        let a = normalize(&inst, urn, "demo.ac");
        let props = a["services"][0]["props"].as_array().unwrap();
        assert_eq!(props[1]["key"], "mode");
        assert_eq!(props[1]["values"][1]["value"], json!(2));
        assert_eq!(props[1]["values"][1]["label"], "制冷");
        assert_eq!(props[1]["readable"], true);
        assert_eq!(props[1]["writable"], true);
        assert_eq!(props[1]["range"], json!([0, 8, 1]));
        let h = a["hash"].as_str().unwrap();
        assert_eq!(h.len(), 16);
        // 同样输入指纹稳定；换 model 指纹变化
        let b = normalize(&inst, urn, "demo.ac");
        assert_eq!(a["hash"], b["hash"]);
        assert_eq!(hash_of(urn, "demo.ac", a["services"].as_array().unwrap()), h);
        let c = normalize(&inst, urn, "demo.other");
        assert_ne!(a["hash"], c["hash"]);
    }
}
