//! 酷态科桌面充电站显示屏（`njcuk.enstor.ap01`）—— 云端 MIoT 直读。
//!
//! 与 10 号 Ultra（`njcuk.fitting.ad1204`，走本机 BLE）不同，充电站是 **WiFi 设备**，
//! 只能通过 `api.io.mi.com` 的 `/miotspec/prop/get|set` 读写，因此复用 `auth` 里
//! 已签名的云通道即可，不需要蓝牙。
//!
//! 规格来自 `miot-spec.org` 的
//! `urn:miot-spec-v2:device:electric-power:0000A0BA:njcuk-ap01:3`（实测该机型当前版本）：
//!
//! | siid | 服务 | 关键属性 |
//! |---|---|---|
//! | 1 | device-information | 厂商 / 型号 / did / 固件 |
//! | 3 | screen（njcuk 私有） | 3.1 背光、3.2 熄屏、3.3 屏保时间、3.9 提示音、3.10 屏保模式、3.12 轮播时长、3.14 屏幕主题 |
//! | 4 | charger（njcuk 私有） | 4.1 充电场景、4.2/4.5/4.8/4.10 各口开关、4.4/4.7/4.9/4.11 各口状态、4.14/4.17 协议开关、4.16 总功率 |
//!
//! 注意：规格里 siid 3/4 的 `description` 大多是**空的**，所以界面文案不能靠规格，
//! 只能在这里按 `(siid, piid)` 自己补一份中文表。

use serde_json::{json, Value};

use crate::auth;
use crate::App;

/// 充电站产品线（`njcuk.enstor.*`）。`njcuk.fitting.*` 是充电器，别混进来。
pub const MODEL_PREFIX: &str = "njcuk.enstor.";

pub fn is_station(model: &str) -> bool {
    model.trim().to_ascii_lowercase().starts_with(MODEL_PREFIX)
}
// ---------------------------------------------------------------- 解码表

/// 4.x 口状态里的协议码（沿用 10 号 Ultra 的 `PROTOCOL_STR`，真机 HCI 抓包核对过）。
fn protocol_name(code: u64) -> &'static str {
    match code {
        1 | 2 => "5V",
        3 => "QC",
        4 => "AFC",
        5 => "FCP",
        6 => "SCP",
        7 => "PD",
        8 | 9 => "PPS",
        10 => "UFCS",
        _ => "",
    }
}

fn status_name(code: u64) -> &'static str {
    match code {
        0 => "idle",
        1 => "working",
        0x11 => "merged",
        _ => "?",
    }
}

/// 4.1 scene-mode
fn scene_name(v: u64) -> &'static str {
    match v {
        1 => "AI",
        2 => "单口",
        3 => "均衡",
        4 => "自定义",
        _ => "",
    }
}

// 以下显示屏选项的文案与取值取自米家官方插件 `com.cuktech.ap01` v69
// （plugin_id 1034781，Android bundle）的 `ScreenSettingPage` / `ScreenSaverSettingPage`，
// 不是按属性名猜的：插件里每个选项的原始中文串见 `ScreenSettings` 的说明。

/// 3.2 screenoff-while-idle（熄屏时间）：0 常亮；1/2/3 = 无操作 1/10/30 分钟。
fn screen_off_name(v: u64) -> &'static str {
    match v {
        0 => "常亮",
        1 => "无操作 1 分钟",
        2 => "无操作 10 分钟",
        3 => "无操作 30 分钟",
        _ => "",
    }
}

/// 3.3 screen-saver-time（屏幕保护时间）：0 关；1/2/3 = 3/10/30 分钟。
fn saver_time_name(v: u64) -> &'static str {
    match v {
        0 => "关",
        1 => "3 分钟",
        2 => "10 分钟",
        3 => "30 分钟",
        _ => "",
    }
}

/// 3.10 screen-saver-mode（屏幕保护设置）：功率动画 / Coolbot 动画 / 屏幕轮播。
fn screensaver_name(v: u64) -> &'static str {
    match v {
        1 => "功率动画",
        2 => "Coolbot 动画",
        3 => "屏幕轮播",
        _ => "",
    }
}

/// 3.12 slide-time（插件里叫屏幕轮播间隔时间）：3 秒 / 5 秒 / 10 秒 / 30 秒 / 1 分钟。
fn slide_time_name(v: u64) -> &'static str {
    match v {
        1 => "3 秒",
        2 => "5 秒",
        3 => "10 秒",
        4 => "30 秒",
        5 => "1 分钟",
        _ => "",
    }
}

/// 3.14 screen-power-mode（功率界面主题）。
fn theme_name(v: u64) -> &'static str {
    match v {
        0 => "未设置",
        1 => "功率主题 1",
        2 => "功率主题 2",
        _ => "",
    }
}

/// 4.18 model-type
fn model_type_name(v: u64) -> &'static str {
    match v {
        0 => "未识别",
        1 => "TA1208",
        2 => "TA1408",
        _ => "",
    }
}

/// 口状态 u32：`[伏*0.1][安*0.1][协议][状态]`（**大端**，与 10 号 Ultra 同一套编码）。
///
/// 两个实测陷阱：
/// 1. 空闲口（status == 0）里协议字节留的是**上一次用过的协议码**，不是当前值：
///    实测 C3 空闲时报 9（PPS）、C1/C2 空闲时报 23，都会误导用户。所以空闲口
///    只报“空闲”，不报电压 / 电流 / 协议。
/// 2. 状态字节也不总是可信：真机 USB-A（4.11）报 872416001 = 0x3400_0301
///    （status=1、5.2V、0.0A、协议 3(QC)），但同一时刻总功率 4.16 = 0 W、三个 C 口全部空闲。
///    电流为 0 却标 working 的口实际没有输出，不能算“输出中”。
///
/// 因此只有 `status != 0` **且功率 > 0（电流 > 0）** 才认定为正在输出（`on = true`）；
/// 只有状态字节、没有电流的口报 `status_name = "standby"`，不报电压 / 电流 / 协议，
/// 不参与“在输出口”计数，界面按「启用 · 空载」展示。
fn decode_port(v: u64) -> Value {
    let b = (v as u32).to_be_bytes();
    let volt = b[0] as f64 / 10.0;
    let cur = b[1] as f64 / 10.0;
    let proto = b[2] as u64;
    let status = b[3] as u64;
    let idle = status == 0;
    let watts = (volt * cur * 10.0).round() / 10.0;
    let delivering = !idle && watts > 0.0;
    json!({
        "voltage": if delivering { json!(volt) } else { Value::Null },
        "current": if delivering { json!(cur) } else { Value::Null },
        "power": if delivering { json!(watts) } else { json!(0.0) },
        "protocol": if delivering { json!(proto) } else { Value::Null },
        "protocol_name": if delivering { protocol_name(proto) } else { "" },
        "status": status,
        "status_name": if idle {
            "idle"
        } else if delivering {
            status_name(status)
        } else {
            "standby"
        },
        "on": delivering,
    })
}

/// 4.14 protocol-ctl-extend：**小端**字节序 —— byte0=C1、byte1=C2（PD/PPS/UFCS）、
/// byte2=C3、byte3=A（UFCS/SCP）。
///
/// 注意这里和口状态（`decode_port`）的字节序**相反**：口状态是大端，协议位是小端。
/// 两者都以 `rea-mihome\pctool\c10.py`（10 号 Ultra 真机 HCI 抓包逐字节验证过）
/// 的 `decode_protocol_extend` / `decode_port_info` 为准。
///
/// `0x08` 这一位在已知表里没有定义，本机型实测置位（2827 = 0x0B0B）；含义未经验证，
/// 所以不映射成文字，只在 `unknown_bits` 里如实报出来。
fn decode_protocol_extend(v: u64) -> Value {
    let b = (v as u32).to_le_bytes();
    let flags = |byte: u8, c_side: bool| -> Vec<&'static str> {
        let mut out = Vec::new();
        if c_side {
            if byte & 0x01 != 0 {
                out.push("PD");
            }
            if byte & 0x02 != 0 {
                out.push("PPS");
            }
            if byte & 0x04 != 0 {
                out.push("UFCS");
            }
        } else {
            if byte & 0x01 != 0 {
                out.push("UFCS");
            }
            if byte & 0x02 != 0 {
                out.push("SCP");
            }
        }
        out
    };
    let unknown = |byte: u8, known: u8| -> u64 { (byte & !known) as u64 };
    json!({
        "raw": v,
        "c1": flags(b[0], true),
        "c2": flags(b[1], true),
        "c3": flags(b[2], false),
        "a": flags(b[3], false),
        "unknown_bits": {
            "c1": unknown(b[0], 0x07),
            "c2": unknown(b[1], 0x07),
            "c3": unknown(b[2], 0x03),
            "a": unknown(b[3], 0x03),
        },
    })
}

// ---------------------------------------------------------------- 取数

/// 从设备列表里挑出充电站；`did` 给了就用它。
async fn resolve(app: &App, did: Option<&str>) -> Result<Value, String> {
    let list = auth::do_devices(app).await?;
    let devs = list
        .get("devices")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if let Some(want) = did.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(d) = devs
            .iter()
            .find(|d| d.get("did").and_then(|x| x.as_str()) == Some(want))
        {
            return Ok(d.clone());
        }
    }
    devs.iter()
        .find(|d| {
            d.get("model")
                .and_then(|x| x.as_str())
                .map(is_station)
                .unwrap_or(false)
        })
        .cloned()
        .ok_or_else(|| "账号下没有充电站（njcuk.enstor.*）；请先在米家 App 里绑定".to_string())
}

fn key_num(keys: &Value, siid: u32, piid: u32) -> Option<u64> {
    let k = format!("{siid}.{piid}");
    let v = keys.get(&k)?;
    match v {
        Value::Bool(b) => Some(*b as u64),
        Value::Number(n) => n.as_u64().or_else(|| n.as_f64().map(|f| f as u64)),
        Value::String(s) => s.parse::<u64>().ok(),
        _ => None,
    }
}

fn key_bool(keys: &Value, siid: u32, piid: u32) -> Option<bool> {
    let k = format!("{siid}.{piid}");
    match keys.get(&k)? {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => Some(n.as_u64().unwrap_or(0) != 0),
        _ => None,
    }
}

fn key_str(keys: &Value, siid: u32, piid: u32) -> String {
    let k = format!("{siid}.{piid}");
    keys.get(&k)
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

/// 一次读全：siid 3 的 1..14 + siid 4 的 1..19，共 33 项，正好在 `/miotspec/prop/get` 的批量上限内。
fn wanted() -> Vec<Value> {
    let mut items = Vec::new();
    for (siid, max) in [(3u32, 14u32), (4, 19)] {
        for piid in 1..=max {
            items.push(json!({"siid": siid, "piid": piid}));
        }
    }
    items
}

/// 读充电站完整状态。
pub async fn state(app: &App, did: Option<&str>) -> Result<Value, String> {
    let dev = resolve(app, did).await?;
    let did_s = dev
        .get("did")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    if did_s.is_empty() {
        return Err("充电站 did 为空".into());
    }
    let online = dev.get("online").and_then(|v| v.as_bool()).unwrap_or(false);
    let got = auth::do_prop_get(app, &did_s, wanted()).await?;
    let keys = got.get("keys").cloned().unwrap_or_else(|| json!({}));

    let mut ports = Vec::new();
    for (idx, name, sw, s_sw, info) in [
        (0u32, "C1", 2u32, Some(3u32), 4u32),
        (1, "C2", 5, Some(6), 7),
        (2, "C3", 8, None, 9),
        (3, "USB-A", 10, None, 11),
    ] {
        let mut p = decode_port(key_num(&keys, 4, info).unwrap_or(0));
        if let Some(o) = p.as_object_mut() {
            o.insert("index".into(), json!(idx));
            o.insert("name".into(), json!(name));
            o.insert("switch".into(), json!(key_bool(&keys, 4, sw)));
            o.insert(
                "switch_secondary".into(),
                match s_sw {
                    Some(piid) => json!(key_bool(&keys, 4, piid)),
                    None => Value::Null,
                },
            );
        }
        ports.push(p);
    }

    let total = key_num(&keys, 4, 16).map(|v| v as f64).unwrap_or(0.0);
    let scene = key_num(&keys, 4, 1).unwrap_or(0);
    let backlight = key_num(&keys, 3, 1).unwrap_or(0);
    let screen_off = key_num(&keys, 3, 2).unwrap_or(0);
    let saver_time = key_num(&keys, 3, 3).unwrap_or(0);
    let screensaver = key_num(&keys, 3, 10).unwrap_or(0);
    let slide_param = key_num(&keys, 3, 11).unwrap_or(0);
    let slide_time = key_num(&keys, 3, 12).unwrap_or(0);
    let theme = key_num(&keys, 3, 14).unwrap_or(0);
    let model_type = key_num(&keys, 4, 18).unwrap_or(0);
    let extend = key_num(&keys, 4, 14).unwrap_or(0);

    let raw: Vec<Value> = got
        .get("items")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|it| it.get("code").and_then(|c| c.as_i64()) == Some(0))
        .map(|it| {
            json!({
                "siid": it.get("siid").cloned().unwrap_or(Value::Null),
                "piid": it.get("piid").cloned().unwrap_or(Value::Null),
                "value": it.get("value").cloned().unwrap_or(Value::Null),
            })
        })
        .collect();

    Ok(json!({
        "ok": true,
        "source": "cloud-miot",
        "did": did_s,
        "name": dev.get("name").and_then(|v| v.as_str()).unwrap_or(""),
        "model": dev.get("model").and_then(|v| v.as_str()).unwrap_or(""),
        "online": online,
        "firmware": dev.get("firmware").and_then(|v| v.as_str()).unwrap_or(""),
        "total_power": total,
        "scene": {"value": scene, "name": scene_name(scene)},
        "ports": ports,
        "screen": {
            "backlight": backlight,
            "screen_off": screen_off,
            "screen_off_name": screen_off_name(screen_off),
            "saver_time": saver_time,
            "saver_time_name": saver_time_name(saver_time),
            "screensaver": screensaver,
            "screensaver_name": screensaver_name(screensaver),
            "slide_param": slide_param,
            "slide_time": slide_time,
            "slide_time_name": slide_time_name(slide_time),
            "theme": theme,
            "theme_name": theme_name(theme),
            "beep": key_bool(&keys, 3, 9),
            "weather_province": key_str(&keys, 3, 5),
            "weather_city": key_str(&keys, 3, 6),
            "weather_district": key_str(&keys, 3, 7),
            "weather_id": key_num(&keys, 3, 8).unwrap_or(0),
        },
        "protocols": decode_protocol_extend(extend),
        "model_type": {"value": model_type, "name": model_type_name(model_type)},
        "props": raw,
        "updated": crate::store::now_ms(),
    }))
}

/// 写一个属性（开关 / 场景 / 背光 / 熄屏…）。前端只传 `siid`/`piid`，其余交给云端。
pub async fn set(
    app: &App,
    did: &str,
    siid: u32,
    piid: u32,
    value: Value,
) -> Result<Value, String> {
    auth::do_set_prop(app, did, siid, piid, value).await
}

// ---------------------------------------------------------------- 功率曲线

static HIST: std::sync::OnceLock<std::sync::Mutex<std::collections::VecDeque<(i64, f64)>>> =
    std::sync::OnceLock::new();

fn hist() -> &'static std::sync::Mutex<std::collections::VecDeque<(i64, f64)>> {
    HIST.get_or_init(|| std::sync::Mutex::new(std::collections::VecDeque::new()))
}

/// 记一次总功率采样（进程内环形缓冲，保留 3 小时）。
pub fn push_sample(power: f64) {
    let now = crate::store::now_ms() / 1000;
    let mut q = hist().lock().unwrap();
    q.push_back((now, power));
    let cutoff = now - 3 * 3600;
    while q.front().map(|(t, _)| *t < cutoff).unwrap_or(false) {
        q.pop_front();
    }
}

/// 最近 `minutes` 分钟的功率点，`[[秒, W], ...]`。
pub fn history(minutes: u32) -> Vec<Value> {
    let now = crate::store::now_ms() / 1000;
    let from = now - minutes as i64 * 60;
    hist()
        .lock()
        .map(|q| {
            q.iter()
                .filter(|(t, _)| *t >= from)
                .map(|(t, p)| json!([t, p]))
                .collect()
        })
        .unwrap_or_default()
}

// ---------------------------------------------------------------- 测试
//
// 期望值来自对真机（`njcuk.enstor.ap01`，
// fw `1.0.2_0055`）的 `/miotspec/prop/get` 实测返回，不是凭规格猜的。
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_info_idle_drops_bogus_current() {
        // 4.4 / 4.7 实测 5888 = 0x0000_1700：status=0（空闲）。
        // 空闲口剩下的电压/电流/协议字节都是陈旧值，一个都不能报给界面。
        let p = decode_port(5888);
        assert_eq!(p["status"], json!(0));
        assert_eq!(p["on"], json!(false));
        assert_eq!(p["voltage"], Value::Null);
        assert_eq!(p["current"], Value::Null);
        assert_eq!(p["power"], json!(0.0));
        assert_eq!(p["protocol"], Value::Null);
        assert_eq!(p["protocol_name"], json!(""));
    }

    #[test]
    fn port_info_idle_hides_stale_protocol() {
        // 4.9 实测 2304 = 0x0000_0900：空闲，但协议字节是 9（PPS）。
        // 这是上一次用过的协议码，空闲时必须隐藏，否则界面会写「PPS 空闲」。
        let p = decode_port(2304);
        assert_eq!(p["on"], json!(false));
        assert_eq!(p["protocol_name"], json!(""));
    }

    #[test]
    fn port_info_usb_a_zero_current_is_standby_not_working() {
        // 4.11 实测 872416001 = 0x3400_0301：5.2V / 0.0A / 协议 3(QC) / status 1，
        // 但总功率 4.16 = 0 W、三个 C 口全空闲 —— 实际没有输出，不能显示「输出中」。
        let p = decode_port(872416001);
        assert_eq!(p["status"], json!(1));
        assert_eq!(p["on"], json!(false));
        assert_eq!(p["power"], json!(0.0));
        assert_eq!(p["status_name"], json!("standby"));
        assert_eq!(p["voltage"], Value::Null);
        assert_eq!(p["current"], Value::Null);
        assert_eq!(p["protocol"], Value::Null);
        assert_eq!(p["protocol_name"], json!(""));
    }

    #[test]
    fn port_info_delivering_requires_current() {
        // 0x3403_0301 = 5.2V / 0.3A / 协议 3(QC) / status 1 → 真正有输出。
        let p = decode_port(0x3403_0301);
        assert_eq!(p["on"], json!(true));
        assert_eq!(p["status_name"], json!("working"));
        assert_eq!(p["voltage"], json!(5.2));
        assert_eq!(p["current"], json!(0.3));
        assert_eq!(p["power"], json!(1.6));
        assert_eq!(p["protocol_name"], json!("QC"));
    }

    #[test]
    fn protocol_extend_decodes_all_four_ports() {
        // 4.14 / 4.17 实测 2827 = 0x0B0B。
        // 规格里两个属性的上限都是 3855 = 0x0F0F（只用到低两个字节），
        // 说明字节 0 = C1、字节 1 = C2，与 `c10.py` 的 LSB-first 解码一致。
        //
        // 0x0B = PD(0x01) | PPS(0x02) | 0x08。0x08 这一位在 `c10.py` 的表里没有定义，
        // 本机型上它是置位的，含义未经验证 —— 这里**不猜**，只报已知位。
        let p = decode_protocol_extend(2827);
        assert_eq!(p["c1"], json!(["PD", "PPS"]));
        assert_eq!(p["c2"], json!(["PD", "PPS"]));
        assert_eq!(p["c3"], json!([]));
        assert_eq!(p["a"], json!([]));
    }

    #[test]
    fn protocol_extend_a_side_bits() {
        // A 口只有 UFCS(0x01) / SCP(0x02)，没有 PD。第 4 个字节才是 A 口。
        let p = decode_protocol_extend(0x0300_0000);
        assert_eq!(p["a"], json!(["UFCS", "SCP"]));
        assert_eq!(p["c1"], json!([]));
        assert_eq!(p["c2"], json!([]));
        assert_eq!(p["c3"], json!([]));
    }

    #[test]
    fn protocol_extend_c3_side_bits() {
        // 第 3 个字节是 C3（= 0x0002_0000），和 A 口同一套位定义
        let p = decode_protocol_extend(0x0002_0000);
        assert_eq!(p["c3"], json!(["SCP"]));
        assert_eq!(p["a"], json!([]));
        assert_eq!(p["c1"], json!([]));
    }

    #[test]
    fn enum_names_match_device_readings() {
        // 真机实测：3.2=3、3.10=2、3.12=3、3.14=1、4.1=1、4.18=2；
        // 文案对齐官方插件 com.cuktech.ap01 v69 的中文字符串。
        assert_eq!(screen_off_name(0), "常亮");
        assert_eq!(screen_off_name(1), "无操作 1 分钟");
        assert_eq!(screen_off_name(3), "无操作 30 分钟");
        assert_eq!(saver_time_name(0), "关");
        assert_eq!(saver_time_name(1), "3 分钟");
        assert_eq!(saver_time_name(3), "30 分钟");
        assert_eq!(screensaver_name(1), "功率动画");
        assert_eq!(screensaver_name(2), "Coolbot 动画");
        assert_eq!(screensaver_name(3), "屏幕轮播");
        assert_eq!(slide_time_name(1), "3 秒");
        assert_eq!(slide_time_name(3), "10 秒");
        assert_eq!(slide_time_name(5), "1 分钟");
        assert_eq!(theme_name(0), "未设置");
        assert_eq!(theme_name(1), "功率主题 1");
        assert_eq!(theme_name(2), "功率主题 2");
        assert_eq!(scene_name(1), "AI");
        assert_eq!(model_type_name(2), "TA1408");
    }

    #[test]
    fn model_prefix_separates_station_from_charger() {
        // 充电站（WiFi，云端）
        assert!(is_station("njcuk.enstor.ap01"));
        assert!(is_station("NJCUK.ENSTOR.AP01"));
        assert!(is_station(" njcuk.enstor.ap01 "));
        // 10 号 Ultra 是充电器（BLE），不能算充电站
        assert!(!is_station("njcuk.fitting.ad1204"));
        assert!(!is_station("yutai.plug.fsov8w"));
        assert!(!is_station(""));
    }

    #[test]
    fn wanted_covers_every_documented_property() {
        let w = wanted();
        // siid 3 的 1..14 共 14 项 + siid 4 的 1..19 共 19 项
        assert_eq!(w.len(), 33);
        assert!(w.contains(&json!({"siid": 3, "piid": 14})));
        assert!(w.contains(&json!({"siid": 4, "piid": 19})));
        // 不能超过 /miotspec/prop/get 单次批量上限
        assert!(w.len() <= 40);
    }
}
