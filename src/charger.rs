//! 酷态科 10 号 Ultra 充电器：通过本机「蓝牙直连」服务取实时状态。
//!
//! BLE 协议实现留在 `rea-mihome\pctool\web\c10web.py`（已按真机 HCI 抓包逐字节验证）。
//! App 侧只做客户端：优先直连 8642（充电器页），其次走统一控制台 8648 的 `/api/c` 代理。

use serde_json::{json, Value};
use std::time::Duration;

const CANDIDATES: [(&str, &str); 3] = [
    ("ble", "http://127.0.0.1:8642/api/state"),
    ("hub", "http://127.0.0.1:8648/api/c/state"),
    ("hub2", "http://127.0.0.1:8648/api/charger/state"),
];

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(4))
        .connect_timeout(Duration::from_secs(2))
        .build()
        .unwrap_or_default()
}

async fn try_state(url: &str) -> Option<Value> {
    let res = client().get(url).send().await.ok()?;
    if !res.status().is_success() {
        return None;
    }
    let text = res.text().await.ok()?;
    serde_json::from_str::<Value>(&text).ok()
}

/// 拿充电器实时状态；服务没起时返回 `{ok:false, hint:...}`
pub async fn state() -> Value {
    // 优先走原生 BLE（不再依赖 Python 服务）；失败再退回本地 HTTP 桥
    if let Ok(v) = crate::ble::state(None, false).await {
        if let Some(p) = v.get("total_power").and_then(|x| x.as_f64()) {
            push_sample(p);
        }
        return v;
    }
    for (src, url) in CANDIDATES {
        if let Some(mut v) = try_state(url).await {
            if v.get("ok").and_then(|b| b.as_bool()) == Some(false) {
                continue;
            }
            v["source"] = json!(src);
            v["endpoint"] = json!(url);
            return v;
        }
    }
    json!({
        "ok": false,
        "error": "蓝牙直连失败",
        "hint": "原生 BLE 与本地 HTTP 桥都不可用",
        "tried": CANDIDATES.iter().map(|(s, u)| json!({"source": s, "url": u})).collect::<Vec<_>>(),
    })
}

/// 最近 30 分钟的功率曲线（走 8642 直连端点；失败时返回空）
pub async fn history(minutes: u32, points: u32) -> Value {
    // 先看内建采样
    if let Ok(q) = hist().lock() {
        if q.len() >= 2 {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let from = now - minutes as i64 * 60;
            let pts: Vec<Value> = q
                .iter()
                .filter(|(t, _)| *t >= from)
                .map(|(t, p)| json!([t, p]))
                .collect();
            if pts.len() >= 2 {
                return json!({"total": pts, "source": "ble-rust"});
            }
        }
    }
    let url = format!(
        "http://127.0.0.1:8642/api/history?minutes={}&ports=0,1,2,3&points={}",
        minutes, points
    );
    match client().get(&url).send().await {
        Ok(res) if res.status().is_success() => res
            .text()
            .await
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .unwrap_or_else(|| json!({"total": []})),
        _ => json!({"total": []}),
    }
}

static HIST: std::sync::OnceLock<std::sync::Mutex<std::collections::VecDeque<(i64, f64)>>> =
    std::sync::OnceLock::new();

fn hist() -> &'static std::sync::Mutex<std::collections::VecDeque<(i64, f64)>> {
    HIST.get_or_init(|| std::sync::Mutex::new(std::collections::VecDeque::new()))
}

/// 记录一次总功率采样（原生 BLE 模式下没有外部服务，用内存环形缓冲）
pub fn push_sample(power: f64) {
    let mut q = hist().lock().unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    q.push_back((now, power));
    let cutoff = now - 3 * 3600;
    while q.front().map(|(t, _)| *t < cutoff).unwrap_or(false) {
        q.pop_front();
    }
}
