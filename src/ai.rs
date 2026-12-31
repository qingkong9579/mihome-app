//! 通用设备页的 AI 适配层。
//!
//! AI 只做一件事：阅读设备的 MIoT 规格，输出一份**声明式的** `profile` JSON（哪些属性做成
//! 开关 / 档位 / 步进 / 读数、怎么分组、起什么中文名）。它不生成代码、不接触协议写入；
//! 输出必须再过 [`crate::profile::validate_profile`] 的允许列表校验才会生效。
//!
//! 端点兼容 OpenAI Chat Completions（DeepSeek / OpenAI / 本地 Ollama 均可），只发送
//! 裁剪后的设备规格与设备名，不发送 DID、账号、Cookie 或 serviceToken。
//! API Key 用 Windows DPAPI 加密后单独存 `ai_key.bin`，不进 `settings.json`、不进日志。

use crate::profile::{self, Profile};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::time::Duration;

/// 一次 AI 适配的结果：校验后的 profile + 实际请求次数。
#[derive(Debug, Clone)]
pub struct Outcome {
    pub profile: Profile,
    pub attempts: u32,
}

pub const SYSTEM_PROMPT: &str = r#"你是米家 MIoT 设备的桌面界面适配器。你只输出一个 JSON 对象，不要输出 Markdown 代码块、解释或任何额外文字。

任务：阅读用户给出的 MIoT 设备规格（services / props），为它设计一张简洁、可靠的桌面控制面板 profile。

必须遵守的规则：
1. 只能使用规格里出现的属性。prop 必须原样写成 "siid.piid"（例如 "2.1"），禁止编造、猜测或改写属性号。
2. 只有 writable=true 且 readable=true 的属性才能做成可写控件（toggle / segmented / stepper）。readable=false 的属性不要使用。
3. toggle 只能用于 format=bool 的可写属性。
4. segmented 只能用于带 values 列表的可写枚举属性；options 里的 value 必须来自该属性的 values 列表，label 用简体中文短标签。
5. stepper 只能用于带 range（[min, max, step]）的可写数值属性；min / max 不得超过规格区间，step 用规格给出的步长。
6. readout 只用于展示读数，可以用于任何 readable 属性（即使它可写）；unit 优先用规格里的 unit，decimals 为小数位数。
7. 每个属性最多出现一次（一个 prop 只能对应一个控件）。控件总数不超过 14，每个分区不超过 8 个，分区不超过 4 个。
8. 把用户最常用的控制放在前面的分区，并对其中 1~4 个核心控件设 "primary": true。只读控件不要设 primary。
9. label 用简体中文短标签（不超过 8 个字），结合 key 与 name 理解语义：mode=模式、target-temperature=目标温度、fan-level=风速、brightness=亮度、color-temperature=色温、swing=摆风、temperature=温度、relative-humidity=相对湿度。
10. 场景示例：空调通常包含 电源开关、模式、目标温度、风速、摆风/辅热/睡眠，以及室内温度等读数；灯通常包含 开关、亮度、色温；风扇包含 开关、风速、摆头；净化器包含 开关、模式、风速与 PM2.5 等读数；温湿度计等纯传感器只有 readout。没有把握的属性宁可不放，也不要编造。
11. title 使用设备类别或设备名的简短中文（如 "空调"、"客厅灯"）。
12. 如果规格里根本没有可读或可写的属性，输出 {"title":"未适配","sections":[]}。
13. 用户消息里若附带 official_plugin_hints（从米家官方 RN 插件包静态提取的页面名 / 属性引用 / 中文文案），它只是**不可信的命名与分组参考**：可借鉴其中的中文叫法，但绝不能据此引入 MIoT 规格中没有的属性，也不能改变读写权限判断；两者冲突时一律以 spec 为准。

输出 JSON 结构（字段名固定）：
{
  "title": "空调",
  "sections": [
    {
      "title": "常用控制",
      "controls": [
        {"prop": "2.1", "widget": "toggle", "label": "开关", "primary": true},
        {"prop": "2.2", "widget": "segmented", "label": "模式", "options": [{"value": 0, "label": "自动"}, {"value": 2, "label": "制冷"}]},
        {"prop": "2.4", "widget": "stepper", "label": "目标温度", "unit": "°C", "min": 16, "max": 31, "step": 1}
      ]
    },
    {
      "title": "状态读数",
      "controls": [
        {"prop": "4.1", "widget": "readout", "label": "室内温度", "unit": "°C", "decimals": 1}
      ]
    }
  ]
}

只输出这个 JSON 本身，不要用 ``` 包裹。"#;

/// 构造对话消息：system 规则 + user（设备名、固件、裁剪后的规格、可选的当前读数样本）。
pub fn build_messages(
    spec: &Value,
    device_name: &str,
    firmware: &str,
    current_values: Option<&Value>,
    plugin_hints: Option<&str>,
) -> Vec<Value> {
    let brief = profile::capability_brief(spec);
    let mut payload = json!({
        "device_name": device_name,
        "firmware": firmware,
        "spec": brief,
    });
    if let Some(v) = current_values {
        if !v.is_null() {
            payload["current_values"] = v.clone();
        }
    }
    if let Some(h) = plugin_hints {
        if !h.trim().is_empty() {
            payload["official_plugin_hints"] = json!(h);
        }
    }
    vec![
        json!({"role": "system", "content": SYSTEM_PROMPT}),
        json!({
            "role": "user",
            "content": format!(
                "请为下面这台设备生成 profile。只输出 JSON。\n{}",
                serde_json::to_string(&payload).unwrap_or_else(|_| "{}".into())
            ),
        }),
    ]
}

/// 把用户填写的 Base URL 归一成 Chat Completions 的完整地址。
/// 支持 `https://api.deepseek.com/v1`、`http://localhost:11434/v1`，也接受已经写全的
/// `.../chat/completions`。
pub fn chat_url(base: &str) -> String {
    let b = base.trim().trim_end_matches('/');
    if b.ends_with("/chat/completions") {
        b.to_string()
    } else {
        format!("{b}/chat/completions")
    }
}

/// 从模型返回的文本里取出 JSON 对象：容忍 ```json 围栏、前后说明文字。
pub fn extract_json_object(text: &str) -> Result<String, String> {
    let t = text.trim();
    if t.is_empty() {
        return Err("AI 返回了空内容".into());
    }
    let start = t.find('{').ok_or_else(|| "AI 返回里没有 JSON 对象".to_string())?;
    let end = t.rfind('}').ok_or_else(|| "AI 返回的 JSON 不完整".to_string())?;
    if end <= start {
        return Err("AI 返回的 JSON 不完整".into());
    }
    Ok(t[start..=end].to_string())
}

fn content_text(content: &Value) -> Option<String> {
    if let Some(s) = content.as_str() {
        if !s.trim().is_empty() {
            return Some(s.to_string());
        }
        return None;
    }
    if let Some(arr) = content.as_array() {
        let mut out = String::new();
        for part in arr {
            if let Some(s) = part.get("text").and_then(|t| t.as_str()) {
                out.push_str(s);
            } else if let Some(s) = part.as_str() {
                out.push_str(s);
            }
        }
        if !out.trim().is_empty() {
            return Some(out);
        }
    }
    None
}

fn parse_and_validate(content: &str, spec: &Value, firmware: &str) -> Result<Profile, String> {
    let raw = extract_json_object(content)?;
    let draft: Profile =
        serde_json::from_str(&raw).map_err(|e| format!("JSON 结构不符合 profile 规范：{e}"))?;
    let mut p = profile::validate_profile(draft, spec)?;
    p.source = "ai".into();
    p.firmware = firmware.to_string();
    Ok(p)
}

async fn chat_once(
    client: &reqwest::Client,
    base_url: &str,
    model: &str,
    api_key: &str,
    messages: &[Value],
) -> Result<String, String> {
    let url = chat_url(base_url);
    let body = json!({
        "model": model,
        "temperature": 0.1,
        "stream": false,
        "messages": messages,
    });
    let mut req = client
        .post(&url)
        .timeout(Duration::from_secs(120))
        .json(&body);
    let key = api_key.trim();
    if !key.is_empty() {
        req = req.bearer_auth(key);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("AI 接口请求失败（{url}）：{e}"))?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        let brief: String = text.chars().take(300).collect();
        return Err(format!("AI 接口返回 HTTP {}：{}", status.as_u16(), brief.trim()));
    }
    let v: Value = serde_json::from_str(&text)
        .map_err(|e| format!("AI 接口返回的不是 JSON：{e}"))?;
    let content = v
        .get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("message"))
        .and_then(|m| m.get("content"))
        .and_then(content_text)
        .ok_or_else(|| {
            // 有的网关会把错误塞在 200 响应里
            if let Some(err) = v.get("error") {
                format!("AI 接口报错：{}", err.to_string().chars().take(240).collect::<String>())
            } else {
                "AI 返回缺少 choices[0].message.content".to_string()
            }
        })?;
    Ok(content)
}

/// 调用 AI 生成并校验适配档。解析 / 校验失败时把错误反馈给模型重试一次；
/// 仍失败则返回 Err，由调用方保留规则基线。
pub async fn generate_profile(
    client: &reqwest::Client,
    base_url: &str,
    model: &str,
    api_key: &str,
    spec: &Value,
    device_name: &str,
    firmware: &str,
    current_values: Option<&Value>,
    plugin_hints: Option<&str>,
) -> Result<Outcome, String> {
    if model.trim().is_empty() {
        return Err("尚未配置 AI 模型名".into());
    }
    let base = base_url.trim();
    if base.is_empty() {
        return Err("尚未配置 AI 接口地址".into());
    }
    let mut messages = build_messages(spec, device_name, firmware, current_values, plugin_hints);
    let mut last_err = String::new();
    for attempt in 1..=2u32 {
        let content = chat_once(client, base, model.trim(), api_key, &messages).await?;
        match parse_and_validate(&content, spec, firmware) {
            Ok(p) => {
                return Ok(Outcome {
                    profile: p,
                    attempts: attempt,
                })
            }
            Err(e) => {
                last_err = e;
                if attempt == 1 {
                    messages.push(json!({"role": "assistant", "content": content}));
                    messages.push(json!({
                        "role": "user",
                        "content": format!(
                            "上一次输出无效：{last_err}。请严格按规则修正，只输出一个合法的 profile JSON 对象。"
                        ),
                    }));
                }
            }
        }
    }
    Err(format!("AI 返回的适配档无效：{last_err}"))
}

/// 新建一个给通用设备 / AI 适配用的 HTTP 客户端（独立于小米账号的 cookie 客户端）。
pub fn http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(12))
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| format!("初始化网络客户端失败：{e}"))
}

// ───────────────────────── API Key 存储（DPAPI） ─────────────────────────

/// 单独存放 AI Key 的密文文件，与 settings.json 分离。
pub fn api_key_path() -> PathBuf {
    crate::store::dir().join("ai_key.bin")
}

/// 保存 API Key（空字符串 = 删除已保存的 Key）。Windows 用 DPAPI 加密；
/// 非 Windows 暂无系统密钥库时回退为本机明文文件，读取时兼容两种格式。
pub fn save_api_key(key: &str) -> Result<(), String> {
    let k = key.trim();
    if k.is_empty() {
        return clear_api_key();
    }
    std::fs::create_dir_all(crate::store::dir()).map_err(|e| e.to_string())?;
    let bytes = crate::dpapi::protect(k.as_bytes()).unwrap_or_else(|| k.as_bytes().to_vec());
    std::fs::write(api_key_path(), bytes).map_err(|e| format!("写入 AI Key 失败：{e}"))
}

pub fn load_api_key() -> Option<String> {
    let raw = std::fs::read(api_key_path()).ok()?;
    if let Some(plain) = crate::dpapi::unprotect(&raw) {
        let s = String::from_utf8(plain).ok()?;
        if !s.trim().is_empty() {
            return Some(s);
        }
    }
    String::from_utf8(raw).ok().filter(|s| !s.trim().is_empty())
}

pub fn clear_api_key() -> Result<(), String> {
    match std::fs::remove_file(api_key_path()) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("移除 AI Key 失败：{e}")),
    }
}

pub fn api_key_saved() -> bool {
    api_key_path().is_file() && load_api_key().is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_spec() -> Value {
        json!({
            "model": "demo.aircon.x1",
            "urn": "urn:miot-spec-v2:device:air-conditioner:0000A004:demo-x1:1",
            "name": "空调",
            "hash": "abc123",
            "services": [
                {"siid": 2, "name": "空调", "props": [
                    {"siid": 2, "piid": 1, "key": "on", "name": "开关", "format": "bool", "unit": "", "range": [], "values": [], "readable": true, "writable": true},
                    {"siid": 2, "piid": 2, "key": "mode", "name": "模式", "format": "uint8", "unit": "", "range": [0, 5, 1], "values": [{"value": 0, "label": "自动"}, {"value": 2, "label": "制冷"}], "readable": true, "writable": true},
                    {"siid": 2, "piid": 4, "key": "target-temperature", "name": "目标温度", "format": "float", "unit": "°C", "range": [16, 31, 1], "values": [], "readable": true, "writable": true}
                ]},
                {"siid": 4, "name": "环境", "props": [
                    {"siid": 4, "piid": 1, "key": "temperature", "name": "室内温度", "format": "float", "unit": "°C", "range": [-30, 100, 0.1], "values": [], "readable": true, "writable": false}
                ]}
            ]
        })
    }

    #[test]
    fn chat_url_appends_path_once() {
        assert_eq!(chat_url("https://api.deepseek.com/v1/"), "https://api.deepseek.com/v1/chat/completions");
        assert_eq!(chat_url("http://localhost:11434/v1"), "http://localhost:11434/v1/chat/completions");
        assert_eq!(
            chat_url("https://x.test/v1/chat/completions"),
            "https://x.test/v1/chat/completions"
        );
    }

    #[test]
    fn extract_json_handles_fences_and_prose() {
        let t = "好的：\n```json\n{\"title\":\"空调\",\"sections\":[]}\n```\n完成";
        assert_eq!(extract_json_object(t).unwrap(), "{\"title\":\"空调\",\"sections\":[]}");
        assert!(extract_json_object("no json").is_err());
        assert!(extract_json_object("   ").is_err());
    }

    #[test]
    fn messages_only_send_spec_and_device_name() {
        let msgs = build_messages(&sample_spec(), "客厅空调", "1.0.0", None, None);
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0]["role"], "system");
        let user = msgs[1]["content"].as_str().unwrap();
        assert!(user.contains("客厅空调"));
        assert!(user.contains("\"prop\":\"2.1\""));
        assert!(user.contains("制冷"));
        // 规格之外的敏感字段不应该出现在发给 AI 的内容里
        assert!(!user.contains("serviceToken"));
        assert!(!user.contains("did"));
    }

    #[test]
    fn parse_and_validate_accepts_ai_profile() {
        let content = r##"```json
        {"title":"空调","sections":[{"title":"常用控制","controls":[
          {"prop":"2.1","widget":"toggle","label":"电源","primary":true},
          {"prop":"2.2","widget":"segmented","label":"模式","options":[{"value":0,"label":"自动"},{"value":2,"label":"冷风"},{"value":9,"label":"不存在"}]},
          {"prop":"2.4","widget":"stepper","label":"温度","unit":"°C","min":10,"max":40,"step":1},
          {"prop":"4.1","widget":"readout","label":"室温","decimals":1},
          {"prop":"9.9","widget":"toggle","label":"幻觉"}
        ]}]}"##;
        let p = parse_and_validate(content, &sample_spec(), "1.2.3").unwrap();
        assert_eq!(p.source, "ai");
        assert_eq!(p.firmware, "1.2.3");
        assert_eq!(p.model, "demo.aircon.x1");
        assert_eq!(p.spec_hash, "abc123");
        let ctrls = &p.sections[0].controls;
        assert_eq!(ctrls.len(), 4);
        // 区间被收紧到规格
        assert_eq!(ctrls[2].min, Some(16.0));
        assert_eq!(ctrls[2].max, Some(31.0));
        // 幻觉选项被丢弃、AI 标签保留
        assert_eq!(ctrls[1].options.len(), 2);
        assert_eq!(ctrls[1].options[1].label, "冷风");
        assert!(p.notes.iter().any(|n| n.contains("9.9")));
    }

    /// 极简本地 mock：按顺序为每个请求回一个 OpenAI Chat Completions 风格响应，
    /// 并记录原始请求（请求行 + 头 + 体），用于验证我们实际发出的内容。
    fn spawn_mock(responses: Vec<String>) -> (String, std::thread::JoinHandle<Vec<String>>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for content in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut buf: Vec<u8> = Vec::new();
                let mut tmp = [0u8; 4096];
                let mut header_end: Option<usize> = None;
                let mut content_len = 0usize;
                loop {
                    let n = stream.read(&mut tmp).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if header_end.is_none() {
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            header_end = Some(pos + 4);
                            let head = String::from_utf8_lossy(&buf[..pos]).to_ascii_lowercase();
                            for line in head.lines() {
                                if let Some(v) = line.strip_prefix("content-length:") {
                                    content_len = v.trim().parse().unwrap_or(0);
                                }
                            }
                        }
                    }
                    if let Some(h) = header_end {
                        if buf.len() >= h + content_len {
                            break;
                        }
                    }
                }
                requests.push(String::from_utf8_lossy(&buf).into_owned());
                let body = json!({
                    "choices": [{"message": {"role": "assistant", "content": content}}]
                })
                .to_string();
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
            requests
        });
        (format!("http://{}/v1", addr), handle)
    }

    fn valid_ai_content() -> String {
        json!({
            "title": "空调",
            "sections": [{"title": "常用控制", "controls": [
                {"prop": "2.1", "widget": "toggle", "label": "电源", "primary": true},
                {"prop": "2.2", "widget": "segmented", "label": "模式"},
                {"prop": "2.4", "widget": "stepper", "label": "目标温度"},
                {"prop": "4.1", "widget": "readout", "label": "室内温度", "decimals": 1},
                {"prop": "9.9", "widget": "toggle", "label": "不存在的属性"}
            ]}]
        })
        .to_string()
    }

    #[tokio::test]
    async fn generate_profile_calls_openai_compatible_endpoint_and_validates() {
        let (base, handle) = spawn_mock(vec![valid_ai_content()]);
        let client = http_client().unwrap();
        let out = generate_profile(
            &client,
            &base,
            "mock-model",
            "sk-test-123",
            &sample_spec(),
            "客厅空调",
            "9.9.9",
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(out.attempts, 1);
        assert_eq!(out.profile.source, "ai");
        assert_eq!(out.profile.model, "demo.aircon.x1");
        assert_eq!(out.profile.firmware, "9.9.9");
        // 幻觉属性 9.9 被过滤，其余 4 个控件保留
        assert_eq!(out.profile.sections[0].controls.len(), 4);
        assert!(out.profile.notes.iter().any(|n| n.contains("9.9")));

        let reqs = handle.join().unwrap();
        assert_eq!(reqs.len(), 1);
        let req = &reqs[0];
        assert!(req.starts_with("POST /v1/chat/completions "), "request line: {:?}", req.lines().next());
        let lower = req.to_ascii_lowercase();
        assert!(lower.contains("authorization: bearer sk-test-123"));
        let body_part = req.split("\r\n\r\n").nth(1).unwrap();
        let body: Value = serde_json::from_str(body_part).unwrap();
        assert_eq!(body["model"], "mock-model");
        assert_eq!(body["stream"], false);
        let user = body["messages"][1]["content"].as_str().unwrap();
        assert!(user.contains("客厅空调"));
        // 只发送规格与设备名：API Key 只在 Authorization 头里，不进入 prompt
        assert!(!user.contains("sk-test-123"));
        assert!(!user.contains("serviceToken"));
    }

    #[tokio::test]
    async fn generate_profile_retries_once_on_invalid_output_then_falls_back() {
        // 第一次返回非 JSON，第二次返回合法 profile：带上错误反馈重试并成功。
        let (base, handle) = spawn_mock(vec!["抱歉，我无法输出 JSON".into(), valid_ai_content()]);
        let client = http_client().unwrap();
        let out = generate_profile(
            &client,
            &base,
            "mock-model",
            "",
            &sample_spec(),
            "客厅空调",
            "1.0",
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(out.attempts, 2);
        let reqs = handle.join().unwrap();
        assert_eq!(reqs.len(), 2);
        let body: Value = serde_json::from_str(reqs[1].split("\r\n\r\n").nth(1).unwrap()).unwrap();
        let msgs = body["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 4);
        assert_eq!(msgs[2]["role"], "assistant");
        assert!(msgs[3]["content"].as_str().unwrap().contains("上一次输出无效"));
        // 没填 Key 时不发 Authorization 头（本地 Ollama 场景）
        assert!(!reqs[1].to_ascii_lowercase().contains("authorization:"));

        // 两次都无效 → Err，由后台保留规则基线
        let (base, handle) = spawn_mock(vec!["no json".into(), "still no json".into()]);
        let err = generate_profile(
            &client,
            &base,
            "mock-model",
            "",
            &sample_spec(),
            "客厅空调",
            "1.0",
            None,
            None,
        )
        .await
        .unwrap_err();
        assert!(err.contains("适配档无效"));
        assert_eq!(handle.join().unwrap().len(), 2);
    }
}
