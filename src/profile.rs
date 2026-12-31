//! 通用设备适配档（profile）：把任意 MIoT 规格变成一张声明式的界面描述。
//!
//! - [`rule_profile`]：不依赖网络的确定性基线，按属性 key / 格式 / 读写权限启发式映射；
//! - [`validate_profile`]：清洗并校验 AI 或外部来源的 profile —— 只允许规格里真实存在的属性、
//!   枚举值与数值范围，不可写 / 不可读的属性一律丢弃或降级为只读；
//! - [`load_cached`] / [`save_profile`]：按 model + firmware 缓存到 `<数据目录>/profiles/`。
//!
//! 本模块是纯逻辑（除缓存读写外不碰网络 / 账号），所有规则都可以用固定 JSON 单测。

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

pub const PROFILE_VERSION: u32 = 1;
/// 每个分区最多控件数（AI 超出部分会被截断）。
pub const MAX_CONTROLS_PER_SECTION: usize = 8;
/// 整个适配档最多控件数。
pub const MAX_CONTROLS_TOTAL: usize = 14;
/// 最多分区数。
pub const MAX_SECTIONS: usize = 4;

fn default_version() -> u32 {
    PROFILE_VERSION
}

fn default_source() -> String {
    "rule".into()
}

/// 控件类型。v1 故意只有四种：足以覆盖开关、档位、数值与只读读数。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Widget {
    #[serde(alias = "switch", alias = "bool", alias = "boolean", alias = "button")]
    Toggle,
    #[serde(alias = "select", alias = "enum", alias = "options", alias = "choice")]
    Segmented,
    #[serde(alias = "number", alias = "slider", alias = "numeric", alias = "input")]
    Stepper,
    #[serde(alias = "sensor", alias = "text", alias = "display", alias = "readonly")]
    Readout,
}

impl Widget {
    pub fn as_str(self) -> &'static str {
        match self {
            Widget::Toggle => "toggle",
            Widget::Segmented => "segmented",
            Widget::Stepper => "stepper",
            Widget::Readout => "readout",
        }
    }

    pub fn is_writable(self) -> bool {
        !matches!(self, Widget::Readout)
    }
}

/// 枚举控件的一个选项：`value` 始终取自设备规格，`label` 可以是 AI 生成的中文短标签。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OptionItem {
    pub value: Value,
    #[serde(default)]
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Control {
    /// `"siid.piid"`，例如 `"2.1"`。
    pub prop: String,
    pub widget: Widget,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub primary: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decimals: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<OptionItem>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Section {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub controls: Vec<Control>,
}

/// 一份设备适配档。`source`: `rule`（规则基线）| `ai`（AI 生成）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub firmware: String,
    #[serde(default)]
    pub spec_hash: String,
    #[serde(default = "default_source")]
    pub source: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub sections: Vec<Section>,
    /// 校验时被丢弃 / 降级的项（如实告知，不静默）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

impl Profile {
    /// 是否由 AI 生成（界面据此显示「未在真机验证」）。
    pub fn is_ai(&self) -> bool {
        self.source == "ai"
    }
}

/// 从规范化规格里摊平出来的属性信息。
#[derive(Debug, Clone)]
pub struct PropInfo {
    pub prop: String,
    pub siid: u32,
    pub piid: u32,
    /// 所属服务名（规格里的 description，如「左键开关」「窗帘」），用于重名控件消歧。
    pub service: String,
    pub key: String,
    pub name: String,
    pub format: String,
    pub unit: String,
    pub range: Vec<f64>,
    pub values: Vec<OptionItem>,
    pub readable: bool,
    pub writable: bool,
}

impl PropInfo {
    pub fn is_bool(&self) -> bool {
        self.format == "bool"
    }

    pub fn is_numeric(&self) -> bool {
        let f = self.format.as_str();
        f.starts_with("uint") || f.starts_with("int") || f == "float" || f == "double"
    }

    /// 规格里的 `[min, max, step]`；缺少合法上下界时返回 None。
    pub fn range_triplet(&self) -> Option<(f64, f64, f64)> {
        if self.range.len() < 2 {
            return None;
        }
        let min = self.range[0];
        let max = self.range[1];
        if !min.is_finite() || !max.is_finite() || max <= min {
            return None;
        }
        let step = self
            .range
            .get(2)
            .copied()
            .filter(|s| s.is_finite() && *s > 0.0)
            .unwrap_or(1.0);
        Some((min, max, step))
    }
}

fn norm_key(k: &str) -> String {
    k.trim().to_ascii_lowercase().replace('_', "-")
}

fn value_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn values_equal(a: &Value, b: &Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) => (x - y).abs() < 1e-9,
        _ => a == b,
    }
}

/// 摊平规范化规格里的全部可读 / 可写属性。
pub fn spec_props(spec: &Value) -> Vec<PropInfo> {
    let mut out = Vec::new();
    let Some(services) = spec.get("services").and_then(|s| s.as_array()) else {
        return out;
    };
    for svc in services {
        let siid = svc.get("siid").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        if siid == 0 {
            continue;
        }
        let service = svc.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let Some(list) = svc.get("props").and_then(|p| p.as_array()) else {
            continue;
        };
        for p in list {
            let piid = p.get("piid").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            if piid == 0 {
                continue;
            }
            let values = p
                .get("values")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|it| {
                            let value = it.get("value")?.clone();
                            if value.is_null() {
                                return None;
                            }
                            let label = it
                                .get("label")
                                .or_else(|| it.get("name"))
                                .and_then(|x| x.as_str())
                                .unwrap_or("")
                                .to_string();
                            Some(OptionItem { value, label })
                        })
                        .collect()
                })
                .unwrap_or_default();
            let range = p
                .get("range")
                .and_then(|v| v.as_array())
                .map(|arr| arr.iter().filter_map(|x| x.as_f64()).collect())
                .unwrap_or_default();
            out.push(PropInfo {
                prop: format!("{siid}.{piid}"),
                siid,
                piid,
                service: service.clone(),
                key: p.get("key").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                name: p.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                format: p.get("format").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                unit: p.get("unit").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                range,
                values,
                readable: p.get("readable").and_then(|v| v.as_bool()).unwrap_or(false),
                writable: p.get("writable").and_then(|v| v.as_bool()).unwrap_or(false),
            });
        }
    }
    out
}

/// 常见 MIoT 属性 key 的中文短标签；未命中时退回规格里的描述或 key 本身。
pub fn known_label(key: &str) -> Option<&'static str> {
    Some(match norm_key(key).as_str() {
        "on" | "on-off" | "power-switch" | "switch" => "开关",
        "brightness" | "light-level" => "亮度",
        "color-temperature" => "色温",
        "color" => "颜色",
        "mode" => "模式",
        "target-temperature" => "目标温度",
        "fan-level" | "fan-speed" | "wind-level" => "风速",
        "swing" => "摆风",
        "horizontal-swing" => "左右摆风",
        "vertical-swing" => "上下摆风",
        "temperature" => "温度",
        "indoor-temperature" => "室内温度",
        "relative-humidity" | "humidity" => "相对湿度",
        "target-humidity" => "目标湿度",
        "pm2.5" => "PM2.5",
        "pm10" => "PM10",
        "tvoc" => "TVOC",
        "co2" => "CO₂",
        "battery-level" => "电池电量",
        "electric-power" | "power" => "功率",
        "voltage" => "电压",
        "current" => "电流",
        "filter-life-level" => "滤芯剩余",
        "filter-used-time" => "滤芯已用",
        "water-level" => "水位",
        "heater" => "辅热",
        "dry" => "除湿",
        "sleep" => "睡眠模式",
        "child-lock" => "童锁",
        "screen-brightness" => "屏幕亮度",
        "volume" => "音量",
        "speed" => "转速",
        "speed-level" => "无级调速",
        "target-position" => "目标开合度",
        "current-position" => "当前开合度",
        "motor-control" => "开合控制",
        "percentage" => "百分比",
        "angle" => "角度",
        "illuminance" => "光照度",
        "formaldehyde" => "甲醛",
        "voc" => "VOC",
        "soil-moisture" => "土壤湿度",
        "soil-temperature" => "土壤温度",
        "pressure" => "气压",
        "noise" => "噪音",
        "identify" => "定位提示",
        _ => return None,
    })
}

pub fn label_for(p: &PropInfo) -> String {
    if let Some(l) = known_label(&p.key) {
        return l.to_string();
    }
    let name = p.name.trim();
    if !name.is_empty() {
        return name.to_string();
    }
    if p.key.trim().is_empty() {
        p.prop.clone()
    } else {
        p.key.clone()
    }
}

/// 按规格的设备类别（或设备名）给出中文标题。
pub fn device_title(spec: &Value, device_name: &str) -> String {
    let urn = spec.get("urn").and_then(|v| v.as_str()).unwrap_or("").to_ascii_lowercase();
    let model = spec.get("model").and_then(|v| v.as_str()).unwrap_or("").to_ascii_lowercase();
    let by_urn = if urn.contains(":air-conditioner:") {
        "空调"
    } else if urn.contains(":light:") {
        "灯具"
    } else if urn.contains(":fan:") {
        "风扇"
    } else if urn.contains(":air-purifier:") {
        "空气净化器"
    } else if urn.contains(":humidifier:") {
        "加湿器"
    } else if urn.contains(":dehumidifier:") {
        "除湿机"
    } else if urn.contains(":airer:") {
        "晾衣架"
    } else if urn.contains(":bath-heater:") {
        "浴霸"
    } else if urn.contains(":curtain:") {
        "窗帘"
    } else if urn.contains(":vacuum:") || urn.contains("sweeper") {
        "扫地机器人"
    } else if urn.contains(":temperature-humidity-sensor:") {
        "温湿度计"
    } else if urn.contains(":water-heater:") {
        "热水器"
    } else if urn.contains(":kettle:") {
        "热水壶"
    } else if urn.contains(":cooker:") {
        "电饭煲"
    } else if urn.contains(":camera:") || urn.contains("video-doorbell") {
        "摄像头"
    } else if urn.contains(":speaker:") {
        "音箱"
    } else if urn.contains(":switch:") || urn.contains(":outlet:") {
        "开关"
    } else {
        ""
    };
    if !by_urn.is_empty() {
        return by_urn.to_string();
    }
    if model.contains("sensor_ht") {
        return "温湿度计".into();
    }
    let name = device_name.trim();
    if !name.is_empty() {
        return name.to_string();
    }
    let spec_name = spec.get("name").and_then(|v| v.as_str()).unwrap_or("").trim();
    if !spec_name.is_empty() {
        return spec_name.to_string();
    }
    "通用设备".into()
}

const PRIMARY_KEYS: &[&str] = &["on", "power", "switch", "on-off", "enable"];

const CONTROL_NUM_KEYS: &[&str] = &[
    "brightness",
    "light-level",
    "color-temperature",
    "target-temperature",
    "target-humidity",
    "target-position",
    "fan-level",
    "fan-speed",
    "speed-level",
    "speed",
    "volume",
    "angle",
    "percentage",
    "screen-brightness",
];

const PRIMARY_NUM_KEYS: &[&str] = &[
    "brightness",
    "light-level",
    "color-temperature",
    "target-temperature",
    "target-humidity",
    "target-position",
];

const PRIMARY_ENUM_KEYS: &[&str] = &["mode", "fan-level", "fan-speed", "wind-level", "motor-control"];

const SENSOR_KEYS: &[&str] = &[
    "temperature",
    "indoor-temperature",
    "relative-humidity",
    "humidity",
    "pm2.5",
    "pm10",
    "tvoc",
    "co2",
    "battery-level",
    "electric-power",
    "power",
    "voltage",
    "current",
    "filter-life-level",
    "filter-used-time",
    "water-level",
    "illuminance",
    "formaldehyde",
    "voc",
    "soil-moisture",
    "soil-temperature",
    "pressure",
    "noise",
    "current-position",
];

fn base_control(prop: &str, widget: Widget, label: String) -> Control {
    Control {
        prop: prop.to_string(),
        widget,
        label,
        primary: false,
        unit: None,
        decimals: None,
        min: None,
        max: None,
        step: None,
        options: Vec::new(),
    }
}

fn default_decimals(p: &PropInfo) -> u8 {
    if p.is_bool() {
        return 0;
    }
    if let Some((_, _, step)) = p.range_triplet() {
        if step >= 1.0 {
            0
        } else if step >= 0.1 {
            1
        } else {
            2
        }
    } else if p.format == "float" || p.format == "double" {
        1
    } else {
        0
    }
}

fn spec_unit(p: &PropInfo) -> Option<String> {
    let u = p.unit.trim();
    if u.is_empty() {
        None
    } else {
        Some(u.to_string())
    }
}

fn readout_from(ctl: &Control, p: &PropInfo) -> Control {
    let label = label_of(ctl, p);
    let unit = match spec_unit(p) {
        Some(u) => Some(u),
        None => ctl
            .unit
            .as_ref()
            .map(|u| u.trim().to_string())
            .filter(|u| !u.is_empty() && u.chars().count() <= 12),
    };
    let decimals = ctl.decimals.unwrap_or_else(|| default_decimals(p)).min(4);
    let mut r = base_control(&p.prop, Widget::Readout, label);
    r.unit = unit;
    r.decimals = Some(decimals);
    r
}

fn label_of(ctl: &Control, p: &PropInfo) -> String {
    let t = ctl.label.trim();
    if t.is_empty() {
        label_for(p)
    } else {
        t.chars().take(24).collect()
    }
}

/// 确定性基线：不需要 AI / 网络也能给任意有规格的设备生成一张可用的控制面板。
pub fn rule_profile(spec: &Value, firmware: &str, device_name: &str) -> Profile {
    let all = spec_props(spec);
    let mut primary: Vec<Control> = Vec::new();
    let mut more: Vec<Control> = Vec::new();
    let mut sensors: Vec<Control> = Vec::new();
    let mut generic_reads: Vec<Control> = Vec::new();
    let mut read_seen: HashSet<String> = HashSet::new();

    for p in &all {
        if !p.readable {
            continue;
        }
        let key = norm_key(&p.key);
        let label = label_for(p);
        // 只读传感器候选
        let sensorish = p.is_numeric() || p.is_bool();
        if sensorish && SENSOR_KEYS.contains(&key.as_str()) && read_seen.insert(p.prop.clone()) {
            let r = readout_from(&base_control(&p.prop, Widget::Readout, label.clone()), p);
            sensors.push(r);
        } else if sensorish && !p.writable && read_seen.insert(p.prop.clone()) {
            let r = readout_from(&base_control(&p.prop, Widget::Readout, label.clone()), p);
            generic_reads.push(r);
        }

        if !p.writable {
            continue;
        }
        // 可写布尔 → toggle
        if p.is_bool() {
            let mut c = base_control(&p.prop, Widget::Toggle, label);
            c.primary = PRIMARY_KEYS.contains(&key.as_str());
            if c.primary {
                primary.push(c);
            } else {
                more.push(c);
            }
            continue;
        }
        // 可写枚举 → segmented（选项过多时不猜，留给 AI）
        if !p.values.is_empty() && p.values.len() <= 8 {
            let mut c = base_control(&p.prop, Widget::Segmented, label);
            c.primary = PRIMARY_ENUM_KEYS.contains(&key.as_str());
            c.options = p
                .values
                .iter()
                .map(|v| OptionItem {
                    value: v.value.clone(),
                    label: if v.label.trim().is_empty() {
                        value_text(&v.value)
                    } else {
                        v.label.trim().to_string()
                    },
                })
                .collect();
            if c.primary {
                primary.push(c);
            } else {
                more.push(c);
            }
            continue;
        }
        // 可写数值 → stepper（只挑常见“控制型”属性，避免把内部配置项摆到面板上）
        if p.is_numeric() && CONTROL_NUM_KEYS.contains(&key.as_str()) {
            if let Some((min, max, step)) = p.range_triplet() {
                let mut c = base_control(&p.prop, Widget::Stepper, label);
                c.primary = PRIMARY_NUM_KEYS.contains(&key.as_str());
                c.unit = spec_unit(p);
                c.decimals = Some(default_decimals(p));
                c.min = Some(min);
                c.max = Some(max);
                c.step = Some(step);
                if c.primary {
                    primary.push(c);
                } else {
                    more.push(c);
                }
            }
        }
    }

    // 没有已知传感器时，从其余只读数值里补几个，保证“只读设备”也有东西可看。
    for r in generic_reads {
        if sensors.len() >= 4 {
            break;
        }
        sensors.push(r);
    }
    sensors.truncate(6);

    let mut sections = Vec::new();
    if !primary.is_empty() {
        sections.push(Section {
            title: "常用控制".into(),
            controls: primary,
        });
    }
    if !more.is_empty() {
        sections.push(Section {
            title: "更多设置".into(),
            controls: more,
        });
    }
    if !sensors.is_empty() {
        sections.push(Section {
            title: "状态读数".into(),
            controls: sensors,
        });
    }

    let profile = Profile {
        version: PROFILE_VERSION,
        model: spec.get("model").and_then(|v| v.as_str()).unwrap_or("").to_string(),
        firmware: firmware.to_string(),
        spec_hash: crate::profile::spec_hash(spec),
        source: "rule".into(),
        title: device_title(spec, device_name),
        sections,
        notes: Vec::new(),
    };
    match validate_profile(profile.clone(), spec) {
        Ok(p) => p,
        Err(e) => Profile {
            notes: vec![e],
            ..profile
        },
    }
}

pub fn spec_hash(spec: &Value) -> String {
    spec.get("hash").and_then(|v| v.as_str()).unwrap_or("").to_string()
}

/// 校验并清洗适配档。Err 只用于「一个可用控件都没有」或输入结构不可用；
/// 单个控件的非法项被丢弃 / 降级并记入 `notes`，不会让整份结果失败。
pub fn validate_profile(mut profile: Profile, spec: &Value) -> Result<Profile, String> {
    let props = spec_props(spec);
    let by_id: HashMap<&str, &PropInfo> = props.iter().map(|p| (p.prop.as_str(), p)).collect();
    let mut notes: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut out_sections: Vec<Section> = Vec::new();
    let mut total = 0usize;

    'outer: for (si, sec) in profile.sections.iter().enumerate() {
        if si >= MAX_SECTIONS {
            notes.push(format!("分区超过 {MAX_SECTIONS} 个，其余已忽略"));
            break;
        }
        let mut controls: Vec<Control> = Vec::new();
        for raw in &sec.controls {
            if total >= MAX_CONTROLS_TOTAL {
                notes.push(format!("控件总数超过 {MAX_CONTROLS_TOTAL} 个，其余已截断"));
                break 'outer;
            }
            if controls.len() >= MAX_CONTROLS_PER_SECTION {
                notes.push(format!("分区「{}」超过 {MAX_CONTROLS_PER_SECTION} 个控件，其余已截断", sec.title.trim()));
                break;
            }
            let mut ctl = raw.clone();
            let pid = ctl.prop.trim().to_string();
            let Some(p) = by_id.get(pid.as_str()).copied() else {
                notes.push(format!("忽略规格中不存在的属性「{}」", ctl.prop));
                continue;
            };
            if !p.readable {
                notes.push(format!("属性 {} 不可读，已忽略", p.prop));
                continue;
            }
            if !seen.insert(p.prop.clone()) {
                notes.push(format!("属性 {} 重复出现，已去重", p.prop));
                continue;
            }
            ctl.prop = p.prop.clone();

            let final_ctl = match ctl.widget {
                Widget::Toggle => {
                    if p.writable && p.is_bool() {
                        let mut t = base_control(&p.prop, Widget::Toggle, label_of(&ctl, p));
                        t.primary = ctl.primary;
                        t
                    } else {
                        notes.push(format!("属性 {} 不是可写布尔量，toggle 已降级为只读", p.prop));
                        readout_from(&ctl, p)
                    }
                }
                Widget::Segmented => {
                    if p.writable && !p.values.is_empty() {
                        let opts = segmented_options(&ctl, p, &mut notes);
                        if opts.is_empty() {
                            notes.push(format!("属性 {} 没有可用的枚举值，已降级为只读", p.prop));
                            readout_from(&ctl, p)
                        } else {
                            let mut s = base_control(&p.prop, Widget::Segmented, label_of(&ctl, p));
                            s.primary = ctl.primary;
                            s.options = opts;
                            s.unit = spec_unit(p);
                            s
                        }
                    } else {
                        notes.push(format!("属性 {} 不是可写枚举量，segmented 已降级为只读", p.prop));
                        readout_from(&ctl, p)
                    }
                }
                Widget::Stepper => {
                    if p.writable && p.is_numeric() {
                        if let Some((smin, smax, sstep)) = p.range_triplet() {
                            let mut lo = smin;
                            let mut hi = smax;
                            if let Some(v) = ctl.min.filter(|v| v.is_finite()) {
                                lo = v.clamp(smin, smax);
                            }
                            if let Some(v) = ctl.max.filter(|v| v.is_finite()) {
                                hi = v.clamp(smin, smax);
                            }
                            if hi <= lo {
                                lo = smin;
                                hi = smax;
                                notes.push(format!("属性 {} 的上下界无效，已改用规格区间", p.prop));
                            }
                            if (lo - smin).abs() > 1e-9 || (hi - smax).abs() > 1e-9 {
                                notes.push(format!("属性 {} 的区间已收紧到规格范围", p.prop));
                            }
                            let step = sstep;
                            let mut s = base_control(&p.prop, Widget::Stepper, label_of(&ctl, p));
                            s.primary = ctl.primary;
                            s.unit = spec_unit(p).or_else(|| {
                                ctl.unit
                                    .as_ref()
                                    .map(|u| u.trim().to_string())
                                    .filter(|u| !u.is_empty() && u.chars().count() <= 12)
                            });
                            s.decimals = Some(ctl.decimals.unwrap_or_else(|| default_decimals(p)).min(4));
                            s.min = Some(lo);
                            s.max = Some(hi);
                            s.step = Some(step);
                            s
                        } else {
                            notes.push(format!("属性 {} 在规格里没有数值区间，stepper 已降级为只读", p.prop));
                            readout_from(&ctl, p)
                        }
                    } else {
                        notes.push(format!("属性 {} 不是可写数值量，stepper 已降级为只读", p.prop));
                        readout_from(&ctl, p)
                    }
                }
                Widget::Readout => readout_from(&ctl, p),
            };

            // 只读控件不保留 primary 高亮
            let mut final_ctl = final_ctl;
            if final_ctl.widget == Widget::Readout {
                final_ctl.primary = false;
            }
            controls.push(final_ctl);
            total += 1;
        }
        if !controls.is_empty() {
            let title = if sec.title.trim().is_empty() {
                "控制".to_string()
            } else {
                sec.title.trim().chars().take(16).collect()
            };
            out_sections.push(Section { title, controls });
        }
    }

    if out_sections.is_empty() {
        let detail = if notes.is_empty() {
            String::new()
        } else {
            format!("（{}）", notes.iter().take(3).cloned().collect::<Vec<_>>().join("；"))
        };
        return Err(format!("适配结果没有任何可用控件{detail}"));
    }

    // 去掉空分区后再检查数量
    profile.version = PROFILE_VERSION;
    profile.model = spec.get("model").and_then(|v| v.as_str()).unwrap_or("").to_string();
    profile.spec_hash = spec_hash(spec);
    if profile.title.trim().is_empty() {
        profile.title = device_title(spec, "");
    } else {
        profile.title = profile.title.trim().chars().take(24).collect();
    }
    for n in notes {
        if !profile.notes.contains(&n) {
            profile.notes.push(n);
        }
    }
    profile.notes.truncate(14);
    disambiguate_labels(&mut out_sections, &props);
    profile.sections = out_sections;
    Ok(profile)
}

/// 同一份适配档里出现多个同名控件时（多路开关全是「开关」、多个服务都有「模式」）：
/// 先用规格里该属性的 description，仍重名再追加所属服务名或序号，避免多路设备分不清是哪一路。
fn disambiguate_labels(sections: &mut [Section], props: &[PropInfo]) {
    let by_id: HashMap<&str, &PropInfo> = props.iter().map(|p| (p.prop.as_str(), p)).collect();
    let mut counts: HashMap<String, usize> = HashMap::new();
    for c in sections.iter().flat_map(|s| s.controls.iter()) {
        *counts.entry(c.label.clone()).or_insert(0) += 1;
    }
    if counts.values().all(|n| *n <= 1) {
        return;
    }
    for c in sections.iter_mut().flat_map(|s| s.controls.iter_mut()) {
        if counts.get(&c.label).copied().unwrap_or(0) > 1 {
            if let Some(p) = by_id.get(c.prop.as_str()) {
                let name = p.name.trim();
                if !name.is_empty() && name != c.label {
                    c.label = name.chars().take(24).collect();
                }
            }
        }
    }
    let mut counts2: HashMap<String, usize> = HashMap::new();
    for c in sections.iter().flat_map(|s| s.controls.iter()) {
        *counts2.entry(c.label.clone()).or_insert(0) += 1;
    }
    let mut seen: HashMap<String, usize> = HashMap::new();
    for c in sections.iter_mut().flat_map(|s| s.controls.iter_mut()) {
        let still_dup = counts2.get(&c.label).copied().unwrap_or(0) > 1
            || counts.get(&c.label).copied().unwrap_or(0) > 1;
        if still_dup {
            let n = *seen.entry(c.label.clone()).or_insert(0);
            seen.insert(c.label.clone(), n + 1);
            let base = c.label.clone();
            let service = by_id
                .get(c.prop.as_str())
                .map(|p| p.service.trim())
                .filter(|s| !s.is_empty() && !base.contains(s))
                .unwrap_or("");
            c.label = if !service.is_empty() {
                format!("{base}·{service}").chars().take(24).collect()
            } else {
                format!("{base} {}", n + 1).chars().take(24).collect()
            };
        }
    }
}

fn segmented_options(ctl: &Control, p: &PropInfo, notes: &mut Vec<String>) -> Vec<OptionItem> {
    let fallback_label = |v: &OptionItem| -> String {
        if v.label.trim().is_empty() {
            value_text(&v.value)
        } else {
            v.label.trim().to_string()
        }
    };
    if ctl.options.is_empty() {
        return p.values.iter().take(12).map(|v| OptionItem {
            value: v.value.clone(),
            label: fallback_label(v),
        }).collect();
    }
    let mut dropped = 0usize;
    let mut out = Vec::new();
    for v in &p.values {
        if out.len() >= 12 {
            break;
        }
        if let Some(ai) = ctl.options.iter().find(|o| values_equal(&o.value, &v.value)) {
            let label = if ai.label.trim().is_empty() {
                fallback_label(v)
            } else {
                ai.label.trim().chars().take(16).collect()
            };
            out.push(OptionItem { value: v.value.clone(), label });
        }
    }
    for o in &ctl.options {
        if !p.values.iter().any(|v| values_equal(&v.value, &o.value)) {
            dropped += 1;
        }
    }
    if dropped > 0 {
        notes.push(format!("属性 {} 的 {} 个选项值不在规格枚举内，已丢弃", p.prop, dropped));
    }
    // AI 给的选项一个都没匹配上：退回规格原始枚举，而不是让控件消失。
    if out.is_empty() {
        notes.push(format!("属性 {} 的选项与规格不匹配，已改用规格原始枚举", p.prop));
        return p.values.iter().take(12).map(|v| OptionItem {
            value: v.value.clone(),
            label: fallback_label(v),
        }).collect();
    }
    out
}

/// 写入前的值校验：只接受与控件类型 / 枚举选项 / 区间与步长一致的值。
/// 界面按控件约束取值，后台在真正调用 `do_set_prop` 前再用它把关一次。
pub fn accepts_value(c: &Control, value: &Value) -> bool {
    match c.widget {
        Widget::Toggle => value.is_boolean(),
        Widget::Segmented => c.options.iter().any(|o| values_equal(&o.value, value)),
        Widget::Stepper => {
            let Some(v) = value.as_f64() else {
                return false;
            };
            let (Some(lo), Some(hi)) = (c.min, c.max) else {
                return false;
            };
            if !v.is_finite() || v < lo - 1e-9 || v > hi + 1e-9 {
                return false;
            }
            if let Some(step) = c.step.filter(|s| *s > 0.0) {
                let n = ((v - lo) / step).round();
                if ((v - lo) - n * step).abs() > 1e-4 {
                    return false;
                }
            }
            true
        }
        Widget::Readout => false,
    }
}

// ───────────────────────── 缓存 ─────────────────────────

fn safe_name(s: &str) -> String {
    let out: String = s
        .trim()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' })
        .collect();
    if out.is_empty() { "unknown".into() } else { out }
}

pub fn profiles_dir() -> PathBuf {
    crate::store::dir().join("profiles")
}

pub fn profile_path(model: &str, firmware: &str) -> PathBuf {
    let fw = if firmware.trim().is_empty() { "unknown" } else { firmware.trim() };
    profiles_dir().join(format!("{}-{}.json", safe_name(model), safe_name(fw)))
}

pub fn save_profile(p: &Profile) -> Result<(), String> {
    let dir = profiles_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建适配档目录失败：{e}"))?;
    let raw = serde_json::to_string_pretty(p).map_err(|e| e.to_string())?;
    std::fs::write(profile_path(&p.model, &p.firmware), raw).map_err(|e| format!("写入适配档失败：{e}"))
}

pub fn load_profile(model: &str, firmware: &str) -> Option<Profile> {
    let raw = std::fs::read_to_string(profile_path(model, firmware)).ok()?;
    serde_json::from_str::<Profile>(&raw).ok()
}

pub fn remove_profile(model: &str, firmware: &str) -> Result<(), String> {
    match std::fs::remove_file(profile_path(model, firmware)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

/// 读取缓存并校验：只有 spec_hash 与 model 都对得上、且仍能通过校验的档才复用。
pub fn load_cached(spec: &Value, firmware: &str) -> Option<Profile> {
    let model = spec.get("model").and_then(|v| v.as_str())?;
    let p = load_profile(model, firmware)?;
    if p.spec_hash != spec_hash(spec) || p.model != model {
        return None;
    }
    validate_profile(p, spec).ok()
}

/// 发给 AI 的精简能力说明：只含规格里真实存在的属性，不含 DID / 账号 / Cookie。
pub fn capability_brief(spec: &Value) -> Value {
    let mut services = Vec::new();
    let mut count = 0usize;
    let empty = Vec::new();
    for svc in spec.get("services").and_then(|s| s.as_array()).map(|v| v.as_slice()).unwrap_or(&empty) {
        let siid = svc.get("siid").and_then(|v| v.as_u64()).unwrap_or(0);
        let mut props = Vec::new();
        for p in svc.get("props").and_then(|p| p.as_array()).map(|v| v.as_slice()).unwrap_or(&empty) {
            if count >= 160 {
                break;
            }
            let piid = p.get("piid").and_then(|v| v.as_u64()).unwrap_or(0);
            if piid == 0 {
                continue;
            }
            let vals: Vec<Value> = p
                .get("values")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|it| {
                            let value = it.get("value")?.clone();
                            if value.is_null() {
                                return None;
                            }
                            let label = it.get("label").or_else(|| it.get("name")).and_then(|x| x.as_str()).unwrap_or("");
                            Some(json!({"value": value, "label": label}))
                        })
                        .collect()
                })
                .unwrap_or_default();
            props.push(json!({
                "prop": format!("{siid}.{piid}"),
                "key": p.get("key").and_then(|v| v.as_str()).unwrap_or(""),
                "name": p.get("name").and_then(|v| v.as_str()).unwrap_or(""),
                "format": p.get("format").and_then(|v| v.as_str()).unwrap_or(""),
                "unit": p.get("unit").and_then(|v| v.as_str()).unwrap_or(""),
                "range": p.get("range").cloned().unwrap_or(json!([])),
                "values": vals,
                "readable": p.get("readable").and_then(|v| v.as_bool()).unwrap_or(false),
                "writable": p.get("writable").and_then(|v| v.as_bool()).unwrap_or(false),
            }));
            count += 1;
        }
        if !props.is_empty() {
            services.push(json!({
                "siid": siid,
                "name": svc.get("name").and_then(|v| v.as_str()).unwrap_or(""),
                "props": props,
            }));
        }
    }
    json!({
        "model": spec.get("model").cloned().unwrap_or(json!("")),
        "urn": spec.get("urn").cloned().unwrap_or(json!("")),
        "name": spec.get("name").cloned().unwrap_or(json!("")),
        "hash": spec.get("hash").cloned().unwrap_or(json!("")),
        "services": services,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ac_spec() -> Value {
        json!({
            "model": "xiaomi.aircondition.demo",
            "urn": "urn:miot-spec-v2:device:air-conditioner:0000A004:demo-ac:1",
            "hash": "hash-ac",
            "services": [
                {"siid": 2, "name": "空调", "props": [
                    {"siid": 2, "piid": 1, "key": "on", "name": "开关", "format": "bool", "unit": "", "range": [], "values": [], "readable": true, "writable": true},
                    {"siid": 2, "piid": 2, "key": "mode", "name": "模式", "format": "uint8", "unit": "", "range": [0, 5, 1], "values": [{"value": 0, "label": "自动"}, {"value": 2, "label": "制冷"}, {"value": 4, "label": "制热"}], "readable": true, "writable": true},
                    {"siid": 2, "piid": 4, "key": "target-temperature", "name": "目标温度", "format": "float", "unit": "°C", "range": [16, 31, 1], "values": [], "readable": true, "writable": true},
                    {"siid": 2, "piid": 5, "key": "fan-level", "name": "风速", "format": "uint8", "unit": "", "range": [0, 3, 1], "values": [{"value": 0, "label": "自动"}, {"value": 1, "label": "低"}, {"value": 2, "label": "中"}, {"value": 3, "label": "高"}], "readable": true, "writable": true},
                    {"siid": 2, "piid": 8, "key": "swing", "name": "摆风", "format": "bool", "unit": "", "range": [], "values": [], "readable": true, "writable": true},
                    {"siid": 2, "piid": 9, "key": "internal-flag", "name": "内部配置", "format": "uint32", "unit": "", "range": [0, 1000, 1], "values": [], "readable": true, "writable": true},
                    {"siid": 2, "piid": 10, "key": "write-only", "name": "只写", "format": "bool", "unit": "", "range": [], "values": [], "readable": false, "writable": true}
                ]},
                {"siid": 4, "name": "环境", "props": [
                    {"siid": 4, "piid": 1, "key": "temperature", "name": "室内温度", "format": "float", "unit": "°C", "range": [-30, 100, 0.1], "values": [], "readable": true, "writable": false},
                    {"siid": 4, "piid": 2, "key": "relative-humidity", "name": "湿度", "format": "float", "unit": "%", "range": [0, 100, 0.1], "values": [], "readable": true, "writable": false}
                ]}
            ]
        })
    }

    #[test]
    fn rule_profile_covers_common_air_conditioner() {
        let p = rule_profile(&ac_spec(), "1.0.0", "客厅空调");
        assert_eq!(p.source, "rule");
        assert_eq!(p.title, "空调");
        assert_eq!(p.spec_hash, "hash-ac");
        let all: Vec<&Control> = p.sections.iter().flat_map(|s| s.controls.iter()).collect();
        let find = |prop: &str| all.iter().find(|c| c.prop == prop).copied();

        let on = find("2.1").expect("电源开关");
        assert_eq!(on.widget, Widget::Toggle);
        assert!(on.primary);
        let mode = find("2.2").expect("模式");
        assert_eq!(mode.widget, Widget::Segmented);
        assert_eq!(mode.options.len(), 3);
        let temp = find("2.4").expect("目标温度");
        assert_eq!(temp.widget, Widget::Stepper);
        assert_eq!(temp.unit.as_deref(), Some("°C"));
        assert_eq!((temp.min, temp.max, temp.step), (Some(16.0), Some(31.0), Some(1.0)));
        assert_eq!(find("2.5").unwrap().widget, Widget::Segmented);
        let swing = find("2.8").expect("摆风");
        assert_eq!(swing.widget, Widget::Toggle);
        assert!(!swing.primary);
        // 未知的数值型可写属性不擅自做成控件
        assert!(find("2.9").is_none());
        // 只写属性完全忽略
        assert!(find("2.10").is_none());
        // 传感器读数
        assert_eq!(find("4.1").unwrap().widget, Widget::Readout);
        assert_eq!(find("4.1").unwrap().unit.as_deref(), Some("°C"));
        assert_eq!(find("4.2").unwrap().widget, Widget::Readout);
    }

    #[test]
    fn rule_profile_sensor_only_device_has_readouts() {
        let spec = json!({
            "model": "miaomiaoce.sensor_ht.demo", "urn": "", "hash": "h",
            "services": [{"siid": 4, "name": "环境", "props": [
                {"siid": 4, "piid": 1, "key": "temperature", "name": "", "format": "float", "unit": "°C", "range": [-20, 60, 0.1], "values": [], "readable": true, "writable": false},
                {"siid": 4, "piid": 2, "key": "relative-humidity", "name": "", "format": "float", "unit": "%", "range": [0, 100, 1], "values": [], "readable": true, "writable": false}
            ]}]
        });
        let p = rule_profile(&spec, "", "主卧温湿度计");
        assert_eq!(p.title, "温湿度计");
        assert_eq!(p.sections.len(), 1);
        assert!(p.sections[0].controls.iter().all(|c| c.widget == Widget::Readout));
        assert_eq!(p.sections[0].controls.len(), 2);
    }

    #[test]
    fn validate_downgrades_illegal_writable_controls() {
        let spec = ac_spec();
        let draft: Profile = serde_json::from_value(json!({
            "title": "",
            "sections": [{"title": "控制", "controls": [
                // 传感器不可写，却要求 toggle → 降级 readout
                {"prop": "4.1", "widget": "toggle", "label": "", "primary": true},
                // 只写属性 → 丢弃
                {"prop": "2.10", "widget": "toggle", "label": "只写"},
                // 不存在的属性 → 丢弃
                {"prop": "7.7", "widget": "toggle", "label": "幻觉"},
                // 重复属性 → 去重
                {"prop": "2.1", "widget": "toggle", "label": "电源", "primary": true},
                {"prop": "2.1", "widget": "readout", "label": "重复"},
                // 枚举给了别名
                {"prop": "2.2", "widget": "select", "label": "模式"},
                // 数值区间超界 → 收紧
                {"prop": "2.4", "widget": "slider", "label": "温度", "min": 0, "max": 99, "step": 0.5}
            ]}]
        })).unwrap();
        let p = validate_profile(draft, &spec).unwrap();
        let ctrls = &p.sections[0].controls;
        assert_eq!(ctrls.len(), 4);
        assert_eq!(ctrls[0].widget, Widget::Readout);
        assert!(!ctrls[0].primary);
        // 空 label 先回退到中文映射「温度」；与 2.4 的温度重名，再用规格描述消歧为「室内温度」
        assert_eq!(ctrls[0].label, "室内温度");
        assert_eq!(ctrls[3].label, "目标温度");
        assert_eq!(ctrls[1].label, "电源");
        assert_eq!(ctrls[2].widget, Widget::Segmented);
        assert_eq!(ctrls[2].options.len(), 3);
        assert_eq!((ctrls[3].min, ctrls[3].max, ctrls[3].step), (Some(16.0), Some(31.0), Some(1.0)));
        assert_eq!(p.title, "空调");
        assert!(p.notes.iter().any(|n| n.contains("7.7")));
        assert!(p.notes.iter().any(|n| n.contains("2.10")));
        assert!(p.notes.iter().any(|n| n.contains("重复")));
    }

    #[test]
    fn validate_rejects_empty_or_all_invalid() {
        let spec = ac_spec();
        let draft: Profile = serde_json::from_value(json!({"sections": []})).unwrap();
        assert!(validate_profile(draft, &spec).is_err());
        let draft: Profile = serde_json::from_value(json!({
            "sections": [{"title": "x", "controls": [{"prop": "99.99", "widget": "toggle"}]}]
        })).unwrap();
        assert!(validate_profile(draft, &spec).is_err());
    }

    #[test]
    fn validate_drops_hallucinated_enum_options_and_keeps_spec_values() {
        let spec = ac_spec();
        let draft: Profile = serde_json::from_value(json!({
            "title": "空调",
            "sections": [{"title": "模式", "controls": [
                {"prop": "2.5", "widget": "segmented", "label": "风速",
                 "options": [{"value": 1, "label": "一档"}, {"value": 42, "label": "涡轮"}]}
            ]}]
        })).unwrap();
        let p = validate_profile(draft, &spec).unwrap();
        let opts = &p.sections[0].controls[0].options;
        // 规格里只有 1 匹配上 → 只保留规格值 1，AI 的标签生效；幻觉值 42 被丢弃
        assert_eq!(opts.len(), 1);
        assert_eq!(opts[0].value, json!(1));
        assert_eq!(opts[0].label, "一档");
        assert!(p.notes.iter().any(|n| n.contains("42") || n.contains("选项值")));
    }

    #[test]
    fn validate_enforces_total_limit() {
        let spec = ac_spec();
        let mut controls = Vec::new();
        for _ in 0..20 {
            controls.push(json!({"prop": "4.1", "widget": "readout"}));
        }
        let mut sections = Vec::new();
        for i in 0..6 {
            sections.push(json!({"title": format!("分区{i}"), "controls": controls.clone()}));
        }
        let draft: Profile = serde_json::from_value(json!({"title": "x", "sections": sections})).unwrap();
        let p = validate_profile(draft, &spec).unwrap();
        // 同一属性只能出现一次 → 只有一个控件
        assert_eq!(p.sections.iter().map(|s| s.controls.len()).sum::<usize>(), 1);
    }

    #[test]
    fn capability_brief_drops_unrelated_fields_and_marks_values() {
        let brief = capability_brief(&ac_spec());
        assert_eq!(brief["model"], "xiaomi.aircondition.demo");
        let props = brief["services"][0]["props"].as_array().unwrap();
        let mode = props.iter().find(|p| p["prop"] == "2.2").unwrap();
        assert_eq!(mode["values"].as_array().unwrap().len(), 3);
        assert_eq!(mode["writable"], true);
        let sensor = brief["services"][1]["props"].as_array().unwrap().iter().find(|p| p["prop"] == "4.1").unwrap();
        assert_eq!(sensor["readable"], true);
        assert_eq!(sensor["writable"], false);
    }

    #[test]
    fn accepts_value_enforces_widget_constraints() {
        let spec = ac_spec();
        let p = rule_profile(&spec, "", "客厅空调");
        let all: Vec<Control> = p.sections.iter().flat_map(|s| s.controls.clone()).collect();
        let find = |prop: &str| all.iter().find(|c| c.prop == prop).unwrap();
        assert!(accepts_value(find("2.1"), &json!(true)));
        assert!(!accepts_value(find("2.1"), &json!(1)));
        assert!(accepts_value(find("2.2"), &json!(2)));
        assert!(!accepts_value(find("2.2"), &json!(9)));
        assert!(accepts_value(find("2.4"), &json!(26)));
        assert!(!accepts_value(find("2.4"), &json!(40)));
        assert!(!accepts_value(find("2.4"), &json!(26.5)));
        assert!(!accepts_value(find("4.1"), &json!(25.0)));
    }

    #[test]
    fn rule_profile_covers_curtain_fan_and_light() {
        let curtain = json!({
            "model": "lumi.curtain.demo", "urn": "urn:miot-spec-v2:device:curtain:0000A00C:demo:1", "hash": "h1",
            "services": [{"siid": 2, "name": "窗帘", "props": [
                {"siid": 2, "piid": 2, "key": "motor-control", "name": "电机控制", "format": "uint8", "unit": "", "range": [0, 2, 1], "values": [{"value": 0, "label": "暂停"}, {"value": 1, "label": "打开"}, {"value": 2, "label": "关闭"}], "readable": true, "writable": true},
                {"siid": 2, "piid": 3, "key": "current-position", "name": "当前开合度", "format": "uint8", "unit": "%", "range": [0, 100, 1], "values": [], "readable": true, "writable": false},
                {"siid": 2, "piid": 4, "key": "target-position", "name": "目标开合度", "format": "uint8", "unit": "%", "range": [0, 100, 1], "values": [], "readable": true, "writable": true}
            ]}]
        });
        let p = rule_profile(&curtain, "", "客厅窗帘");
        assert_eq!(p.title, "窗帘");
        let all: Vec<Control> = p.sections.iter().flat_map(|s| s.controls.clone()).collect();
        let get = |prop: &str| all.iter().find(|c| c.prop == prop).unwrap();
        assert_eq!(get("2.2").widget, Widget::Segmented);
        assert!(get("2.2").primary);
        assert_eq!(get("2.3").widget, Widget::Readout);
        let target = get("2.4");
        assert_eq!(target.widget, Widget::Stepper);
        assert_eq!((target.min, target.max, target.unit.as_deref()), (Some(0.0), Some(100.0), Some("%")));

        let fan = json!({
            "model": "dmaker.fan.demo", "urn": "urn:miot-spec-v2:device:fan:0000A005:demo:1", "hash": "h2",
            "services": [
                {"siid": 2, "name": "风扇", "props": [
                    {"siid": 2, "piid": 1, "key": "on", "name": "开关", "format": "bool", "unit": "", "range": [], "values": [], "readable": true, "writable": true},
                    {"siid": 2, "piid": 2, "key": "fan-level", "name": "风速档位", "format": "uint8", "unit": "", "range": [1, 4, 1], "values": [{"value": 1, "label": "一挡"}, {"value": 2, "label": "二挡"}, {"value": 3, "label": "三挡"}, {"value": 4, "label": "四挡"}], "readable": true, "writable": true},
                    {"siid": 2, "piid": 3, "key": "mode", "name": "模式", "format": "uint8", "unit": "", "range": [0, 2, 1], "values": [{"value": 0, "label": "直吹风"}, {"value": 1, "label": "自然风"}, {"value": 2, "label": "睡眠风"}], "readable": true, "writable": true}
                ]},
                {"siid": 3, "name": "风扇控制", "props": [
                    {"siid": 3, "piid": 2, "key": "speed-level", "name": "无级调速", "format": "uint8", "unit": "", "range": [1, 100, 1], "values": [], "readable": true, "writable": true},
                    {"siid": 3, "piid": 3, "key": "horizontal-swing", "name": "左右摆风", "format": "bool", "unit": "", "range": [], "values": [], "readable": true, "writable": true}
                ]}
            ]
        });
        let pf = rule_profile(&fan, "", "卧室风扇");
        assert_eq!(pf.title, "风扇");
        let all: Vec<Control> = pf.sections.iter().flat_map(|s| s.controls.clone()).collect();
        let get = |prop: &str| all.iter().find(|c| c.prop == prop).unwrap();
        assert_eq!(get("2.1").widget, Widget::Toggle);
        assert_eq!(get("2.2").widget, Widget::Segmented);
        assert_eq!(get("2.2").label, "风速");
        assert_eq!(get("2.3").widget, Widget::Segmented);
        let sp = get("3.2");
        assert_eq!(sp.widget, Widget::Stepper);
        assert_eq!(sp.label, "无级调速");
        assert_eq!(get("3.3").widget, Widget::Toggle);

        let light = json!({
            "model": "yeelink.light.demo", "urn": "urn:miot-spec-v2:device:light:0000A001:demo:1", "hash": "h3",
            "services": [{"siid": 2, "name": "灯", "props": [
                {"siid": 2, "piid": 1, "key": "on", "name": "开关", "format": "bool", "unit": "", "range": [], "values": [], "readable": true, "writable": true},
                {"siid": 2, "piid": 2, "key": "brightness", "name": "亮度", "format": "uint8", "unit": "%", "range": [1, 100, 1], "values": [], "readable": true, "writable": true},
                {"siid": 2, "piid": 3, "key": "color-temperature", "name": "色温", "format": "uint16", "unit": "K", "range": [2700, 6500, 100], "values": [], "readable": true, "writable": true},
                {"siid": 2, "piid": 4, "key": "mode", "name": "场景模式", "format": "uint8", "unit": "", "range": [0, 2, 1], "values": [{"value": 0, "label": "阅读"}, {"value": 1, "label": "影院"}, {"value": 2, "label": "夜灯"}], "readable": true, "writable": true}
            ]}]
        });
        let pl = rule_profile(&light, "", "书房灯");
        assert_eq!(pl.title, "灯具");
        let all: Vec<Control> = pl.sections.iter().flat_map(|s| s.controls.clone()).collect();
        let temp = all.iter().find(|c| c.prop == "2.3").unwrap();
        assert_eq!(temp.widget, Widget::Stepper);
        // 色温量程完全来自规格，不写死 2700–6500
        assert_eq!((temp.min, temp.max, temp.step), (Some(2700.0), Some(6500.0), Some(100.0)));
        assert_eq!(temp.unit.as_deref(), Some("K"));
        assert!(all.iter().any(|c| c.prop == "2.4" && c.widget == Widget::Segmented));
    }

    #[test]
    fn duplicate_labels_use_spec_description_or_service_name() {
        let spec = json!({
            "model": "lumi.switch.demo", "urn": "urn:miot-spec-v2:device:switch:0000A003:demo:1", "hash": "h4",
            "services": [
                {"siid": 2, "name": "左键", "props": [{"siid": 2, "piid": 1, "key": "on", "name": "左键开关", "format": "bool", "unit": "", "range": [], "values": [], "readable": true, "writable": true}]},
                {"siid": 3, "name": "右键", "props": [{"siid": 3, "piid": 1, "key": "on", "name": "右键开关", "format": "bool", "unit": "", "range": [], "values": [], "readable": true, "writable": true}]},
                {"siid": 4, "name": "中键", "props": [{"siid": 4, "piid": 1, "key": "on", "name": "", "format": "bool", "unit": "", "range": [], "values": [], "readable": true, "writable": true}]}
            ]
        });
        let p = rule_profile(&spec, "", "三键开关");
        let all: Vec<&Control> = p.sections.iter().flat_map(|s| s.controls.iter()).collect();
        let label = |prop: &str| all.iter().find(|c| c.prop == prop).unwrap().label.clone();
        assert_eq!(label("2.1"), "左键开关");
        assert_eq!(label("3.1"), "右键开关");
        // 规格没有描述时追加所属服务名
        assert!(label("4.1").contains("中键"), "{}", label("4.1"));
        let labels: std::collections::HashSet<String> = all.iter().map(|c| c.label.clone()).collect();
        assert_eq!(labels.len(), 3);
    }
}
