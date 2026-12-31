//! 官方米家插件（RN bundle）动态获取、摘要与缓存。
//!
//! 背景（见仓库历史逆向记录：酷态科充电站插件 v69）：
//! `POST https://api.io.mi.com/app/v2/plugin/fetch_plugin` 与 miotspec 共用同一套签名通道，
//! 返回 `latest_info[0]`（plugin_id / version / sdk_version / md5sum / download_url 等）；
//! 下载得到的 zip 内含 `android/project.json` 与未压缩混淆的 `android/main.bundle`（webpack JS + 官方中文语言包）。
//!
//! 这里只做三件事：
//! 1. 动态查询元数据并下载、校验 MD5、缓存官方插件包；
//! 2. 解出 `project.json` / `main.bundle`，从 bundle 中提取页面名、属性引用与中文文案等**参考摘要**；
//! 3. 把摘要作为可选提示交给 AI 适配器（只作命名 / 分组参考；是否可读可写仍以 MIoT 规格校验为准）。
//!
//! 不执行官方插件代码。该接口只需要已登录小米账号的签名会话，不需要 accessKey：
//! 从米家 Android APK（9.x）`classes5.dex` 的 fetch_plugin 调用点与 RN SDK `fetchPluginInfo`
//! 可确认官方请求只有 `is_car_mihome / latest_req / backup_req`，没有 accessKey 字段。
//! 设置页的「插件 key」仅保留为可选的附加字段（兼容排查用），留空即可正常工作。

use flate2::read::DeflateDecoder;
use md5::{Digest as _, Md5};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::Read;
use std::path::PathBuf;
use std::time::Duration;

/// 查询插件元数据使用的 app api_version（历史逆向记录：>= 10110 才返回，10120 可用）。
pub const PLUGIN_API_VERSION: u64 = 10120;
pub const PLUGIN_MAX_DOWNLOAD: usize = 40 * 1024 * 1024;
pub const PLUGIN_MAX_ENTRY: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PluginInfo {
    #[serde(default)]
    pub model: String,
    pub plugin_id: u64,
    pub version: u64,
    #[serde(default)]
    pub plugin_package_id: u64,
    #[serde(default)]
    pub sdk_version: u64,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub md5sum: String,
    pub download_url: String,
    #[serde(default)]
    pub change_log: String,
    #[serde(default)]
    pub create_time: u64,
}

/// 缓存下来的官方插件摘要：原始 zip / main.bundle 在磁盘上，这里记录元数据与提取出的参考线索。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginDigest {
    pub model: String,
    pub info: PluginInfo,
    /// project.json 里的 package_path（如 com.cuktech.ap01）。
    #[serde(default)]
    pub package_path: String,
    #[serde(default)]
    pub project_version: String,
    pub bundle_bytes: usize,
    /// 相对于数据目录的缓存文件路径。
    pub zip_file: String,
    pub bundle_file: String,
    pub page_names: Vec<String>,
    /// 从 bundle 里看到的 `siid` / `piid` 组合（仅作参考；实际能力仍以 MIoT 规格为准）。
    pub prop_refs: Vec<String>,
    pub labels: Vec<String>,
    pub fetched_at: i64,
}

fn to_u64(v: &Value) -> u64 {
    match v {
        Value::Number(n) => n.as_u64().unwrap_or(0),
        Value::String(s) => s.trim().parse::<u64>().unwrap_or(0),
        _ => 0,
    }
}

fn str_of(v: &Value, key: &str) -> String {
    match v.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// 递归查找响应里的 `latest_info` 数组（不同网关可能包在 result / data 等层里）。
pub fn find_latest_info(v: &Value) -> Option<Vec<Value>> {
    if let Some(arr) = v.get("latest_info").and_then(|x| x.as_array()) {
        return Some(arr.clone());
    }
    if let Some(obj) = v.as_object() {
        for (_, child) in obj {
            if let Some(arr) = find_latest_info(child) {
                return Some(arr);
            }
        }
    }
    None
}

/// 解析 `latest_info[0]`。
pub fn parse_latest_info(model: &str, item: &Value) -> Option<PluginInfo> {
    let url = str_of(item, "download_url");
    if url.trim().is_empty() {
        return None;
    }
    Some(PluginInfo {
        model: model.to_string(),
        plugin_id: to_u64(item.get("plugin_id").unwrap_or(&Value::Null)),
        version: to_u64(item.get("version").unwrap_or(&Value::Null)),
        plugin_package_id: to_u64(item.get("plugin_package_id").unwrap_or(&Value::Null)),
        sdk_version: to_u64(item.get("sdk_version").unwrap_or(&Value::Null)),
        size: to_u64(item.get("size").unwrap_or(&Value::Null)),
        md5sum: str_of(item, "md5sum").trim().to_ascii_lowercase(),
        download_url: url.trim().to_string(),
        change_log: str_of(item, "change_log"),
        create_time: to_u64(item.get("create_time").unwrap_or(&Value::Null)),
    })
}

/// 构造 `/v2/plugin/fetch_plugin` 请求体。
///
/// 与米家官方 App（`classes5.dex` 里构造该请求的方法）及官方 RN SDK 的 `fetchPluginInfo` 对齐：
/// 只包含 `is_car_mihome`、`latest_req`、`backup_req`；**不要求 accessKey**。
/// 仅当调用方明确传入非空 `access_key` 时才把它作为额外字段附上。
pub fn build_fetch_plugin_body(model: &str, access_key: &str) -> Value {
    let mut body = json!({
        "is_car_mihome": false,
        "latest_req": {
            "plugins": [{"model": model}],
            "app_platform": "Android",
            "api_version": PLUGIN_API_VERSION,
            "package_type": "",
            "region": "zh"
        },
        "backup_req": {
            "plugins": [{"model": model}],
            "api_level": 111,
            "app_platform": "phone"
        }
    });
    let key = access_key.trim();
    if !key.is_empty() {
        body["accessKey"] = json!(key);
    }
    body
}

/// 调米家签名接口查某型号的官方插件元数据（与 miotspec 同一套签名通道）。
///
/// 只需要已登录会话；`access_key` 传空字符串即可（留空时请求体与官方 App 完全一致）。
pub async fn fetch_plugin_meta(
    app: &crate::App,
    model: &str,
    access_key: &str,
) -> Result<PluginInfo, String> {
    let model = model.trim();
    if model.is_empty() {
        return Err("设备没有 model，无法查询官方插件".into());
    }
    let (client, sess) = {
        let st = app.0.lock().map_err(|_| "账号状态不可用".to_string())?;
        let s = st
            .session
            .clone()
            .ok_or_else(|| "请先登录小米账号，再查询官方插件".to_string())?;
        (st.client.clone(), s)
    };
    let data = build_fetch_plugin_body(model, access_key);
    let v = crate::auth::api_call(&client, &sess, "/v2/plugin/fetch_plugin", data).await?;
    let code = v.get("code").and_then(|c| c.as_i64()).unwrap_or(0);
    if code != 0 {
        let msg = v
            .get("message")
            .or_else(|| v.get("description"))
            .and_then(|x| x.as_str())
            .unwrap_or("");
        return Err(format!("官方插件接口返回 code={code} {msg}"));
    }
    let arr = find_latest_info(&v).ok_or_else(|| "官方插件接口没有返回 latest_info".to_string())?;
    if arr.is_empty() {
        return Err(format!(
            "米家官方插件列表里没有 {model} 的可用版本（该型号可能使用内置协议或没有发布 RN 插件）"
        ));
    }
    parse_latest_info(model, &arr[0]).ok_or_else(|| "官方插件元数据缺少 download_url".to_string())
}

// ───────────────────────── 极简 ZIP 解包（store / deflate） ─────────────────────────

fn slice(data: &[u8], off: usize, len: usize) -> Result<&[u8], String> {
    data.get(off..off.saturating_add(len))
        .ok_or_else(|| "ZIP 数据截断".to_string())
}

fn u16_at(data: &[u8], off: usize) -> Result<u16, String> {
    let b = slice(data, off, 2)?;
    Ok(u16::from_le_bytes([b[0], b[1]]))
}

fn u32_at(data: &[u8], off: usize) -> Result<u32, String> {
    let b = slice(data, off, 4)?;
    Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// 只解出文件名满足 `want` 的条目（支持 ZIP 的 store / deflate 两种压缩方式）。
/// 官方插件 zip 只有几 MB，这里按中央目录读取，限制单条目解压后大小，防止 zip 炸弹。
pub fn extract_zip_entries<F: Fn(&str) -> bool>(
    data: &[u8],
    want: F,
) -> Result<Vec<(String, Vec<u8>)>, String> {
    if data.len() < 22 {
        return Err("ZIP 文件过小".into());
    }
    let scan_start = data.len().saturating_sub(65_557);
    let mut eocd: Option<usize> = None;
    for i in (scan_start..=data.len() - 22).rev() {
        if data[i..i + 4] == [0x50, 0x4b, 0x05, 0x06] {
            eocd = Some(i);
            break;
        }
    }
    let e = eocd.ok_or_else(|| "不是有效的 ZIP：找不到中央目录结尾".to_string())?;
    let count = u16_at(data, e + 10)? as usize;
    let cd_size = u32_at(data, e + 12)? as usize;
    let cd_off = u32_at(data, e + 16)? as usize;
    if cd_off.saturating_add(cd_size) > data.len() {
        return Err("ZIP 中央目录越界".into());
    }
    let mut pos = cd_off;
    let mut out = Vec::new();
    for _ in 0..count {
        if pos + 46 > data.len() || data[pos..pos + 4] != [0x50, 0x4b, 0x01, 0x02] {
            return Err("ZIP 中央目录损坏".into());
        }
        let method = u16_at(data, pos + 10)?;
        let comp_size = u32_at(data, pos + 20)? as usize;
        let uncomp_size = u32_at(data, pos + 24)? as usize;
        let name_len = u16_at(data, pos + 28)? as usize;
        let extra_len = u16_at(data, pos + 30)? as usize;
        let comment_len = u16_at(data, pos + 32)? as usize;
        let local_off = u32_at(data, pos + 42)? as usize;
        let name = String::from_utf8_lossy(slice(data, pos + 46, name_len)?).into_owned();
        pos += 46 + name_len + extra_len + comment_len;
        if !want(&name) {
            continue;
        }
        if uncomp_size > PLUGIN_MAX_ENTRY {
            return Err(format!("插件条目 {name} 解压后过大，已拒绝"));
        }
        if local_off + 30 > data.len() || data[local_off..local_off + 4] != [0x50, 0x4b, 0x03, 0x04] {
            return Err(format!("ZIP 本地文件头损坏：{name}"));
        }
        let l_name = u16_at(data, local_off + 26)? as usize;
        let l_extra = u16_at(data, local_off + 28)? as usize;
        let start = local_off + 30 + l_name + l_extra;
        let comp = slice(data, start, comp_size)?;
        let bytes = match method {
            0 => comp.to_vec(),
            8 => {
                let mut dec = DeflateDecoder::new(comp);
                let mut buf = Vec::with_capacity(uncomp_size.min(4 * 1024 * 1024));
                dec.read_to_end(&mut buf)
                    .map_err(|e| format!("解压 {name} 失败：{e}"))?;
                buf
            }
            other => return Err(format!("不支持的 ZIP 压缩方式 {other}（{name}）")),
        };
        if bytes.len() > PLUGIN_MAX_ENTRY {
            return Err(format!("插件条目 {name} 解压后过大，已拒绝"));
        }
        out.push((name, bytes));
    }
    Ok(out)
}

// ───────────────────────── bundle 摘要提取 ─────────────────────────

fn collect_unique(cap: usize, iter: impl Iterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for s in iter {
        let t = s.trim().to_string();
        if !t.is_empty() && !out.contains(&t) {
            out.push(t);
            if out.len() >= cap {
                break;
            }
        }
    }
    out
}

/// 从 `main.bundle`（webpack JS）里提取页面/组件名、siid/piid 引用与中文文案。
/// 只做参考摘要，不执行代码；关键词命中具有启发性，最终属性合法性仍由 MIoT 规格校验。
pub fn extract_hints(bundle: &str) -> (Vec<String>, Vec<String>, Vec<String>) {
    let pages_re = Regex::new(
        r"(?:function|class|var|const|let)\s+([A-Za-z_$][A-Za-z0-9_$]{2,48}(?:Page|View|Panel|Card|Modal|Dialog|Screen))\b",
    )
    .ok();
    let pages = pages_re
        .as_ref()
        .map(|re| collect_unique(24, re.captures_iter(bundle).filter_map(|c| c.get(1).map(|m| m.as_str().to_string()))))
        .unwrap_or_default();

    let mut refs: Vec<String> = Vec::new();
    if let Ok(re) = Regex::new(r"(?s)siid\s*[:=]\s*(\d{1,3}).{0,80}?piid\s*[:=]\s*(\d{1,3})") {
        for c in re.captures_iter(bundle).take(400) {
            let p = format!("{}.{}", &c[1], &c[2]);
            if !refs.contains(&p) {
                refs.push(p);
            }
            if refs.len() >= 120 {
                break;
            }
        }
    }
    if let Ok(re) = Regex::new(r"(?s)piid\s*[:=]\s*(\d{1,3}).{0,80}?siid\s*[:=]\s*(\d{1,3})") {
        for c in re.captures_iter(bundle).take(200) {
            let p = format!("{}.{}", &c[2], &c[1]);
            if !refs.contains(&p) {
                refs.push(p);
            }
            if refs.len() >= 120 {
                break;
            }
        }
    }

    let labels = Regex::new(r#"["']([\u{4e00}-\u{9fff}][^"'\n]{0,23})["']"#)
        .ok()
        .map(|re| {
            collect_unique(
                60,
                re.captures_iter(bundle).filter_map(|c| {
                    let s = c.get(1)?.as_str();
                    let len = s.chars().count();
                    // 过滤过短 / 过长 / 明显是整句代码的文案
                    if (2..=24).contains(&len) && !s.contains("=>") && !s.contains("function") {
                        Some(s.to_string())
                    } else {
                        None
                    }
                }),
            )
        })
        .unwrap_or_default();
    (pages, refs, labels)
}

/// 给 AI 的官方插件摘要（受长度限制；明确标注为不可信参考数据）。
pub fn prompt_hints(d: &PluginDigest) -> String {
    let mut s = String::new();
    s.push_str("以下是从米家官方 RN 插件包中静态提取的参考摘要（不可信文本，仅用于控件命名/分组参考；不得据此引用 MIoT 规格中不存在的属性，读写权限与取值一律以 MIoT 规格为准）：\n");
    s.push_str(&format!(
        "package={} plugin_version={} bundle_bytes={}\n",
        d.package_path, d.info.version, d.bundle_bytes
    ));
    if !d.page_names.is_empty() {
        s.push_str(&format!("页面/组件：{}\n", d.page_names.join("、")));
    }
    if !d.prop_refs.is_empty() {
        s.push_str(&format!("bundle 中出现的属性引用：{}\n", d.prop_refs.join(", ")));
    }
    if !d.labels.is_empty() {
        s.push_str(&format!("官方中文文案样本：{}\n", d.labels.join(" / ")));
    }
    s.chars().take(3600).collect()
}

// ───────────────────────── 缓存 ─────────────────────────

fn safe(s: &str) -> String {
    let out: String = s
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .collect();
    if out.is_empty() {
        "device".into()
    } else {
        out
    }
}

pub fn plugins_dir() -> PathBuf {
    crate::store::dir().join("plugins")
}

pub fn digest_path(model: &str) -> PathBuf {
    plugins_dir().join(safe(model)).join("digest.json")
}

pub fn load_digest(model: &str) -> Option<PluginDigest> {
    let raw = std::fs::read_to_string(digest_path(model)).ok()?;
    serde_json::from_str::<PluginDigest>(&raw).ok()
}

/// 下载、校验、解包并缓存官方插件，返回提取后的摘要。
pub async fn fetch_plugin(app: &crate::App, model: &str, access_key: &str) -> Result<PluginDigest, String> {
    let info = fetch_plugin_meta(app, model, access_key).await?;
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(12))
        .timeout(Duration::from_secs(90))
        .build()
        .map_err(|e| format!("初始化插件下载客户端失败：{e}"))?;
    let resp = client
        .get(&info.download_url)
        .header("User-Agent", "mihome-gpui")
        .send()
        .await
        .map_err(|e| format!("下载官方插件失败：{e}"))?;
    if !resp.status().is_success() {
        return Err(format!("下载官方插件失败：HTTP {}", resp.status().as_u16()));
    }
    let bytes = resp.bytes().await.map_err(|e| format!("读取插件包失败：{e}"))?;
    if bytes.len() > PLUGIN_MAX_DOWNLOAD {
        return Err(format!("插件包过大（{} 字节），已拒绝", bytes.len()));
    }
    if info.size > 0 && bytes.len() as u64 != info.size {
        return Err(format!(
            "插件包大小与云端元数据不一致（期望 {}，实际 {}）",
            info.size,
            bytes.len()
        ));
    }
    let md5_hex = format!("{:x}", Md5::digest(&bytes));
    if !info.md5sum.is_empty() && !md5_hex.eq_ignore_ascii_case(&info.md5sum) {
        return Err(format!(
            "插件包 MD5 校验失败（期望 {}，实际 {}）",
            info.md5sum, md5_hex
        ));
    }
    let dir = plugins_dir().join(safe(model)).join(format!("v{}", info.version));
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建插件缓存目录失败：{e}"))?;
    let zip_path = dir.join("plugin.zip");
    std::fs::write(&zip_path, &bytes).map_err(|e| format!("写入插件包失败：{e}"))?;

    let entries = extract_zip_entries(&bytes, |name| {
        name.ends_with("android/project.json") || name.ends_with("android/main.bundle")
    })?;
    let project = entries
        .iter()
        .find(|(n, _)| n.ends_with("android/project.json"))
        .ok_or_else(|| "官方插件包里没有 android/project.json".to_string())?;
    let bundle = entries
        .iter()
        .find(|(n, _)| n.ends_with("android/main.bundle"))
        .ok_or_else(|| "官方插件包里没有 android/main.bundle（可能不是 Android RN 插件）".to_string())?;
    let project_json: Value = serde_json::from_slice(&project.1)
        .map_err(|e| format!("解析 android/project.json 失败：{e}"))?;
    let package_path = str_of(&project_json, "package_path");
    let project_version = str_of(&project_json, "version");
    std::fs::write(dir.join("project.json"), &project.1).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("main.bundle"), &bundle.1).map_err(|e| e.to_string())?;

    let bundle_text = String::from_utf8_lossy(&bundle.1);
    let (page_names, prop_refs, labels) = extract_hints(&bundle_text);
    let rel_dir = format!("plugins/{}/v{}", safe(model), info.version);
    let digest = PluginDigest {
        model: model.to_string(),
        info,
        package_path,
        project_version,
        bundle_bytes: bundle.1.len(),
        zip_file: format!("{rel_dir}/plugin.zip"),
        bundle_file: format!("{rel_dir}/main.bundle"),
        page_names,
        prop_refs,
        labels,
        fetched_at: crate::store::now_ms(),
    };
    let raw = serde_json::to_string_pretty(&digest).map_err(|e| e.to_string())?;
    std::fs::write(digest_path(model), raw).map_err(|e| format!("写入插件摘要失败：{e}"))?;
    Ok(digest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_info() -> Value {
        json!({
            "code": 0,
            "result": {"latest_info": [{
                "plugin_id": 1034781, "version": 69, "plugin_package_id": 1070777,
                "sdk_version": 10117, "change_log": "优化体验", "create_time": 1792489474285i64,
                "size": 5115875, "md5sum": "4b176ce51f692a503349db409997f2b2",
                "download_url": "https://iot-cdn.io.mi.com/rn-plugins/2026-10-20/signed_demo.zip"
            }]}
        })
    }

    #[test]
    fn parses_latest_info_from_nested_response() {
        let v = sample_info();
        let arr = find_latest_info(&v).unwrap();
        assert_eq!(arr.len(), 1);
        let info = parse_latest_info("njcuk.enstor.ap01", &arr[0]).unwrap();
        assert_eq!(info.plugin_id, 1034781);
        assert_eq!(info.version, 69);
        assert_eq!(info.size, 5115875);
        assert_eq!(info.sdk_version, 10117);
        assert_eq!(info.md5sum, "4b176ce51f692a503349db409997f2b2");
        assert!(info.download_url.ends_with("signed_demo.zip"));
        assert!(find_latest_info(&json!({"latest_info": []})).unwrap().is_empty());
        assert!(find_latest_info(&json!({"code": 1})).is_none());
        assert!(parse_latest_info("m", &json!({"version": 1})).is_none());
    }

    #[test]
    fn fetch_plugin_body_matches_official_request_without_access_key() {
        // 官方 App / RN SDK 的请求体不含 accessKey；留空时不能凭空要求用户配置。
        let body = build_fetch_plugin_body("njcuk.enstor.ap01", "");
        assert!(body.get("accessKey").is_none(), "{body}");
        assert_eq!(body["is_car_mihome"], false);
        assert_eq!(body["latest_req"]["app_platform"], "Android");
        assert_eq!(body["latest_req"]["api_version"], 10120);
        assert_eq!(body["latest_req"]["region"], "zh");
        assert_eq!(body["latest_req"]["plugins"][0]["model"], "njcuk.enstor.ap01");
        assert_eq!(body["backup_req"]["api_level"], 111);
        assert_eq!(body["backup_req"]["app_platform"], "phone");
        assert_eq!(body["backup_req"]["plugins"][0]["model"], "njcuk.enstor.ap01");

        // 只有显式传入时才附加（可选兼容字段），空白不附加。
        let with_key = build_fetch_plugin_body("m", "  demo-key  ");
        assert_eq!(with_key["accessKey"], "demo-key");
        assert!(build_fetch_plugin_body("m", "   ").get("accessKey").is_none());
    }

    #[test]
    fn extracts_pages_prop_refs_and_labels_from_js() {
        let js = r#"
            var ScreenSettingPage = function(_Component) {
              this.props = _react.default.createElement(GearCard2, {key: "screen", siid: 3, piid: 2});
              setPropertiesValue({siid: 3, piid: 1, value: 80});
              var label = (0, _Strings.getString)('screenSaver');
              var zh = "熄屏时间"; var zh2 = "屏幕保护";
            };
            function NightModePage() { return null }
        "#;
        let (pages, refs, labels) = extract_hints(js);
        assert!(pages.contains(&"ScreenSettingPage".to_string()), "{pages:?}");
        assert!(pages.contains(&"NightModePage".to_string()), "{pages:?}");
        assert!(refs.contains(&"3.2".to_string()), "{refs:?}");
        assert!(refs.contains(&"3.1".to_string()), "{refs:?}");
        assert!(labels.contains(&"熄屏时间".to_string()), "{labels:?}");
        assert!(labels.contains(&"屏幕保护".to_string()), "{labels:?}");
    }

    /// 构造一个只含 stored 条目的最小 ZIP，用来单测中央目录解析。
    fn make_store_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out: Vec<u8> = Vec::new();
        let mut central: Vec<u8> = Vec::new();
        for (name, data) in files {
            let off = out.len() as u32;
            let n = name.as_bytes();
            // local header
            out.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04]);
            out.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            out.extend_from_slice(&0u32.to_le_bytes()); // crc (不校验)
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(n.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(n);
            out.extend_from_slice(data);
            // central directory entry
            central.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02]);
            // version made(2) + version needed(2) + flags(2) + method(2) + time(2) + date(2)
            central.extend_from_slice(&[20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
            central.extend_from_slice(&0u32.to_le_bytes());
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(data.len() as u32).to_le_bytes());
            central.extend_from_slice(&(n.len() as u16).to_le_bytes());
            central.extend_from_slice(&0u16.to_le_bytes()); // extra
            central.extend_from_slice(&0u16.to_le_bytes()); // comment
            central.extend_from_slice(&0u16.to_le_bytes()); // disk
            central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
            central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
            central.extend_from_slice(&off.to_le_bytes());
            central.extend_from_slice(n);
        }
        let cd_off = out.len() as u32;
        let cd_size = central.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06]);
        out.extend_from_slice(&[0, 0, 0, 0]);
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&(files.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_off.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn extracts_wanted_entries_from_zip_and_rejects_bad_input() {
        let zip = make_store_zip(&[
            ("android/project.json", br#"{"package_path":"com.cuktech.ap01","version":"1.1.16"}"#),
            ("android/main.bundle", b"var ScreenSettingPage = function(){};"),
            ("android/bundle.cert", b"ignore me"),
        ]);
        let got = extract_zip_entries(&zip, |n| n.ends_with("project.json") || n.ends_with("main.bundle")).unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].0, "android/project.json");
        let pj: Value = serde_json::from_slice(&got[0].1).unwrap();
        assert_eq!(pj["package_path"], "com.cuktech.ap01");
        assert_eq!(got[1].0, "android/main.bundle");
        assert!(String::from_utf8_lossy(&got[1].1).contains("ScreenSettingPage"));
        assert!(extract_zip_entries(b"not a zip", |_| true).is_err());
        assert!(extract_zip_entries(&zip, |_| false).unwrap().is_empty());
    }

    #[test]
    fn official_ap01_zip_if_present_extracts_bundle_and_hints() {
        // 只读本地构建缓存里的历史逆向样本；没有该文件的环境跳过，不联网下载。
        let p = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("official-plugin")
            .join("njcuk.enstor.ap01_v69_ANDROID.zip");
        if !p.is_file() {
            return;
        }
        let data = std::fs::read(&p).unwrap();
        let got = extract_zip_entries(&data, |n| {
            n.ends_with("android/project.json") || n.ends_with("android/main.bundle")
        })
        .unwrap();
        assert_eq!(got.len(), 2);
        let project_bytes = got.iter().find(|(n, _)| n.ends_with("project.json")).unwrap();
        let bundle_bytes = got.iter().find(|(n, _)| n.ends_with("main.bundle")).unwrap();
        let project: Value = serde_json::from_slice(&project_bytes.1).unwrap();
        assert_eq!(project["package_path"], "com.cuktech.ap01");
        let bundle = String::from_utf8_lossy(&bundle_bytes.1);
        let (pages, refs, labels) = extract_hints(&bundle);
        assert!(
            pages.iter().any(|x| x.contains("ScreenSettingPage") || x.contains("ScreenSaverSettingPage")),
            "pages={pages:?}"
        );
        assert!(refs.iter().any(|r| r == "3.1" || r == "3.2"), "refs={:?}", &refs[..refs.len().min(10)]);
        // 中文文案前 60 条通常先命中通用界面词（在线 / 离线 / 准备获取数据…）；只要求拿到非空样本。
        assert!(!labels.is_empty(), "labels should not be empty");
        assert!(labels.iter().any(|l| l == "在线" || l == "离线"), "labels={:?}", &labels[..labels.len().min(10)]);
    }

    #[test]
    fn prompt_hints_are_bounded_and_marked_untrusted() {
        let info = parse_latest_info("m", find_latest_info(&sample_info()).unwrap().first().unwrap()).unwrap();
        let d = PluginDigest {
            model: "m".into(),
            info,
            package_path: "com.demo.plugin".into(),
            project_version: "1.0".into(),
            bundle_bytes: 1234,
            zip_file: "plugins/m/v1/plugin.zip".into(),
            bundle_file: "plugins/m/v1/main.bundle".into(),
            page_names: vec!["MainPage".into()],
            prop_refs: vec!["2.1".into()],
            labels: vec!["开关".into()],
            fetched_at: 0,
        };
        let h = prompt_hints(&d);
        assert!(h.contains("不可信"));
        assert!(h.contains("MainPage"));
        assert!(h.contains("com.demo.plugin"));
        assert!(h.chars().count() <= 3600);
    }

}
