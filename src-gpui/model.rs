//! 方向 01 的数据模型：真实会话快照（来自 `mihome_app` 协议层）
//! 与演示快照共用同一套结构；界面根据 `Snapshot::live` 区分数据来源。

#![allow(dead_code)]

use mihome_app::profile::Profile;
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scene {
    Ai,
    Single,
    Balanced,
    Custom,
}

impl Scene {
    pub const ALL: [Scene; 4] = [Scene::Ai, Scene::Single, Scene::Balanced, Scene::Custom];

    pub fn label(self) -> &'static str {
        match self {
            Scene::Ai => "AI",
            Scene::Single => "单口",
            Scene::Balanced => "均衡",
            Scene::Custom => "自定义",
        }
    }

    pub fn note(self) -> &'static str {
        match self {
            Scene::Ai => "按设备识别结果分配功率，插拔后自动重排。",
            Scene::Single => "优先保证单口满速输出，其余端口共享余量。",
            Scene::Balanced => "按设备需求动态分配，四口共享剩余功率。",
            Scene::Custom => "使用你保存的端口上限与优先级规则。",
        }
    }

    pub fn code(self) -> u32 {
        match self {
            Scene::Ai => 1,
            Scene::Single => 2,
            Scene::Balanced => 3,
            Scene::Custom => 4,
        }
    }

    pub fn from_code(v: u32) -> Scene {
        match v {
            1 => Scene::Ai,
            2 => Scene::Single,
            3 => Scene::Balanced,
            4 => Scene::Custom,
            _ => Scene::Balanced,
        }
    }

    pub fn from_label(s: &str) -> Scene {
        match s.trim().to_ascii_lowercase().as_str() {
            "ai" => Scene::Ai,
            "单口" | "single" => Scene::Single,
            "均衡" | "balanced" => Scene::Balanced,
            "自定义" | "custom" => Scene::Custom,
            _ => Scene::Balanced,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Station,
    Plug,
    Band,
    Charger,
    /// 小米摄像头 / 可视门铃 / 门锁猫眼 / 带摄像头的家庭屏（独立取流面板）。
    Camera,
    Other,
}

impl Role {
    pub fn from_device(model: &str, name: &str) -> Role {
        let m = model.to_ascii_lowercase();
        let n = name.to_lowercase();
        if m.contains("enstor") || n.contains("充电站") {
            Role::Station
        } else if m.contains("yutai.plug") || m.contains("plug") || n.contains("插座") {
            Role::Plug
        } else if m.starts_with("miwear")
            || m.contains("band")
            || m.contains("watch")
            || n.contains("手环")
        {
            Role::Band
        } else if m.contains("fitting")
            || n.contains("充电器")
            || n.contains("10 号")
            || n.contains("10号")
        {
            Role::Charger
        } else if mihome_app::camera::kind_of(model, name).is_some() {
            Role::Camera
        } else {
            Role::Other
        }
    }
}

#[derive(Debug, Clone)]
pub struct DeviceRecord {
    pub did: String,
    pub name: String,
    pub model: String,
    pub online: bool,
    pub firmware: String,
    pub home: String,
    pub room: String,
    pub pd_id: String,
    /// 米家设备列表自带的官方封面地址（devPicInfo.logo / icon / icon_real…，已归一化）。
    pub icon_url: String,
    /// 米家 App 内置「更换图标」目录 id（0 / 空表示未选）。
    pub subclass_id: String,
    /// 官方设备图片缓存路径（后台解析成功后填入，设备列表行与详情头部共用）。
    pub image_path: Option<String>,
    /// 米家设备列表里的局域网地址（localip）；摄像头取流要用，界面不直接展示完整 IP。
    pub local_ip: String,
}

impl DeviceRecord {
    pub fn role(&self) -> Role {
        Role::from_device(&self.model, &self.name)
    }

    pub fn place(&self) -> String {
        match (self.home.trim(), self.room.trim()) {
            ("", "") => "—".into(),
            (h, "") => h.to_string(),
            ("", r) => r.to_string(),
            (h, r) => format!("{h} · {r}"),
        }
    }

    pub fn camera_kind(&self) -> Option<mihome_app::camera::CameraKind> {
        mihome_app::camera::kind_of(&self.model, &self.name)
    }
}

#[derive(Debug, Clone)]
pub struct StationPort {
    pub index: usize,
    pub name: String,
    /// 端口开关状态（设备属性 4.2 / 4.5 / 4.8 / 4.10）。
    pub switch_on: bool,
    /// 是否正在输出功率。
    pub live: bool,
    pub watt: f32,
    pub volt: Option<f32>,
    pub amp: Option<f32>,
    pub proto: String,
}

impl StationPort {
    pub fn proto_text(&self) -> String {
        if self.proto.trim().is_empty() {
            "—".into()
        } else {
            self.proto.clone()
        }
    }

    pub fn metric_text(&self) -> String {
        match (self.volt, self.amp) {
            (Some(v), Some(a)) => format!("{:.1} V · {:.2} A", v, a),
            _ => "— V · — A".into(),
        }
    }

    pub fn load_frac(&self, station_total: f32) -> f32 {
        if station_total <= 0.05 {
            0.0
        } else {
            (self.watt / station_total).clamp(0.0, 1.0)
        }
    }
}

#[derive(Debug, Clone)]
pub struct StationData {
    pub did: String,
    pub name: String,
    pub model: String,
    pub firmware: String,
    pub online: bool,
    pub total_power: f32,
    pub scene: Scene,
    pub ports: Vec<StationPort>,
    /// 智慧屏可配置项（官方插件 `com.cuktech.ap01` v69 的「智慧屏设置」）。
    pub screen: ScreenSettings,
    pub screen_note: String,
    pub updated: Option<i64>,
}

// ───────────────────────── 智慧屏设置（官方插件 v69 口径） ─────────────────────────
//
// 以下选项名称、取值与显示条件全部取自米家官方插件 `com.cuktech.ap01` v69
// （plugin_id 1034781，Android bundle）里的 `ScreenSettingPage` / `ScreenSaverSettingPage`：
//
// | 项 | 属性 | 取值 |
// |---|---|---|
// | 熄屏时间 | screen 3.2 | 0 常亮 / 1 无操作 1 分钟 / 2 无操作 10 分钟 / 3 无操作 30 分钟 |
// | 屏幕保护（开关 + 时间） | screen 3.3 | 0 关 / 1 3 分钟 / 2 10 分钟 / 3 30 分钟 |
// | 屏幕保护设置（样式） | screen 3.10 | 1 功率动画 / 2 Coolbot 动画 / 3 屏幕轮播 |
// | 轮播画面选择（位掩码） | screen 3.11 | bit0 功率界面 / bit1 时间界面 / bit2 天气界面 / bit3 萌宠界面 / bit4 日历界面，至少 2 个 |
// | 轮播间隔时间 | screen 3.12 | 1 3 秒 / 2 5 秒 / 3 10 秒 / 4 30 秒 / 5 1 分钟 |
// | 功率界面主题 | screen 3.14 | 1 功率主题 1 / 2 功率主题 2（0 = 未设置，不显示值） |
// | 屏幕亮度 | screen 3.1 | 10–100，步进 10 |
// | 蜂鸣器开关 | screen 3.9 | 0 关 / 1 开 |
//
// 另外官方插件还有「夜间屏幕模式」（夜间/日间亮度 + 熄屏时间 + 起止时间）与「天气位置」：
// 前者通过米家定时场景（identify=`nightMode`、名称「夜间模式」、on/off 时 set_properties 3.1/3.2）实现，
// 后者写 3.5–3.8（位置编码与拼音，需要官方地址库）。两者都不是单属性直写，本客户端暂不提供编辑。

/// 3.2 熄屏时间（无操作后自动熄屏）：(写入值, 官方中文名)。
pub const SCREEN_OFF_OPTIONS: [(u32, &str); 4] = [
    (1, "无操作 1 分钟"),
    (2, "无操作 10 分钟"),
    (3, "无操作 30 分钟"),
    (0, "常亮"),
];
/// 3.3 屏幕保护开启后的时间选项（关闭时写 0）。
pub const SAVER_TIME_OPTIONS: [(u32, &str); 3] = [(1, "3 分钟"), (2, "10 分钟"), (3, "30 分钟")];
/// 3.10 屏幕保护样式。
pub const SAVER_MODE_OPTIONS: [(u32, &str); 3] = [(1, "功率动画"), (2, "Coolbot 动画"), (3, "屏幕轮播")];
/// 3.12 轮播间隔时间。
pub const SAVER_INTERVAL_OPTIONS: [(u32, &str); 5] = [
    (1, "3 秒"),
    (2, "5 秒"),
    (3, "10 秒"),
    (4, "30 秒"),
    (5, "1 分钟"),
];
/// 3.11 轮播画面选择：每一位对应一个可轮播的界面。
pub const SLIDESHOW_OPTIONS: [(u32, &str); 5] = [
    (1, "功率界面"),
    (2, "时间界面"),
    (4, "天气界面"),
    (8, "萌宠界面"),
    (16, "日历界面"),
];
/// 3.14 功率界面主题。
pub const POWER_THEME_OPTIONS: [(u32, &str); 2] = [(1, "功率主题 1"), (2, "功率主题 2")];
/// 3.1 屏幕亮度滑杆的 10 个档位。
pub const BACKLIGHT_STEPS: [u32; 10] = [10, 20, 30, 40, 50, 60, 70, 80, 90, 100];

/// 智慧屏当前设置（siid 3 各属性的原始值）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScreenSettings {
    pub backlight: u32,
    pub screen_off: u32,
    pub saver_time: u32,
    pub saver_mode: u32,
    pub saver_param: u32,
    pub saver_interval: u32,
    pub power_theme: u32,
    pub beep: bool,
}

impl ScreenSettings {
    pub fn saver_on(&self) -> bool {
        self.saver_time != 0
    }

    pub fn slideshow(&self) -> bool {
        self.saver_on() && self.saver_mode == 3
    }

    /// 轮播画面已选个数（只看低 5 位 bit0..bit4）。
    pub fn slideshow_count(&self) -> u32 {
        (self.saver_param & 0x1F).count_ones()
    }

    /// 官方插件规则：`toggleParam` 只在已选个数 > 2 时才允许取消；未选中的随时可以加选。
    pub fn slideshow_bit_enabled(&self, bit: u32) -> bool {
        self.saver_param & bit != 0
    }

    /// 点击某个画面后的新位掩码；若会违反「至少选择 2 个界面」返回 `None`。
    pub fn toggled_slideshow_param(&self, bit: u32) -> Option<u32> {
        let raw = self.saver_param & 0x1F;
        if raw & bit != 0 {
            if self.slideshow_count() <= 2 {
                return None;
            }
            Some(raw & !bit)
        } else {
            Some(raw | bit)
        }
    }

    /// 充电站卡底部一行的摘要（官方文案）。
    pub fn summary(&self) -> String {
        let mut bits: Vec<String> = Vec::new();
        if self.backlight > 0 {
            bits.push(format!("亮度 {}%", self.backlight));
        }
        let off = SCREEN_OFF_OPTIONS
            .iter()
            .find(|(v, _)| *v == self.screen_off)
            .map(|(_, n)| *n);
        if let Some(n) = off {
            bits.push(if self.screen_off == 0 {
                "常亮".into()
            } else {
                format!("{n}熄屏")
            });
        }
        if self.saver_on() {
            let t = SAVER_TIME_OPTIONS
                .iter()
                .find(|(v, _)| *v == self.saver_time)
                .map(|(_, n)| *n);
            let m = SAVER_MODE_OPTIONS
                .iter()
                .find(|(v, _)| *v == self.saver_mode)
                .map(|(_, n)| *n);
            match (t, m) {
                (Some(t), Some(m)) => {
                    if self.saver_mode == 3 {
                        let iv = SAVER_INTERVAL_OPTIONS
                            .iter()
                            .find(|(v, _)| *v == self.saver_interval)
                            .map(|(_, n)| *n)
                            .unwrap_or("");
                        bits.push(format!("屏幕保护 {t} · {m} {iv}"));
                    } else {
                        bits.push(format!("屏幕保护 {t} · {m}"));
                    }
                }
                _ => bits.push("屏幕保护 开".into()),
            }
        } else {
            bits.push("屏幕保护 关".into());
        }
        if bits.is_empty() {
            "屏幕设置未返回".into()
        } else {
            format!("屏幕 {}", bits.join(" · "))
        }
    }
}

impl StationData {
    pub fn live_ports(&self) -> usize {
        self.ports.iter().filter(|p| p.live).count()
    }

    pub fn switch_count(&self) -> usize {
        self.ports.iter().filter(|p| p.switch_on).count()
    }

    /// 演示模式下的本地重算：总功率 = 在输出端口的功率之和。
    pub fn recalc_from_ports(&mut self) {
        self.total_power = self.ports.iter().filter(|p| p.live).map(|p| p.watt).sum();
    }
}

#[derive(Debug, Clone)]
pub struct PlugData {
    pub switch_on: bool,
    pub power: f32,
    pub voltage: f32,
    pub current: f32,
    pub energy: f32,
    pub updated: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct HealthData {
    pub today_steps: u32,
    pub heart: Option<f32>,
    pub weight: Option<f32>,
    pub sleep_hours: Option<f32>,
    /// (日期标签, 数值)；真实数据来自 30 天健康汇总，演示数据为示意序列。
    pub steps_series: Vec<(String, f32)>,
    pub heart_series: Vec<(String, f32)>,
    pub sleep_series: Vec<(String, f32)>,
    pub weight_series: Vec<(String, f32)>,
    pub updated: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct ChargerData {
    pub ok: bool,
    pub connected: bool,
    pub total_power: f32,
    pub active_ports: u32,
    pub total_ports: u32,
    pub firmware: String,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct Snapshot {
    /// false = 演示快照；true = 来自真实会话与设备。
    pub live: bool,
    pub user_id: String,
    pub devices: Vec<DeviceRecord>,
    pub devices_error: Option<String>,
    pub station: Option<StationData>,
    pub station_error: Option<String>,
    pub plug: Option<PlugData>,
    pub plug_error: Option<String>,
    pub health: Option<HealthData>,
    pub health_error: Option<String>,
    pub charger: Option<ChargerData>,
    pub charger_error: Option<String>,
    pub station_history: Vec<f32>,
    pub plug_history: Vec<f32>,
    /// 插座功率云端历史（Unix 秒, W），`/user/get_user_device_data` key `4.2`，近 30 分钟、升序。
    pub plug_cloud: Vec<(i64, f32)>,
    /// 充电站总功率云端历史（Unix 秒, W），key `4.16`，近 30 分钟、升序。
    pub station_cloud: Vec<(i64, f32)>,
    /// 最近一次云端历史读取的错误（充电站 / 插座合并文本）；成功时 None。
    pub power_history_error: Option<String>,
    /// 最近一次云端历史成功读取的时间（Unix 秒）。
    pub power_history_at: Option<i64>,
}

impl Snapshot {
    pub fn empty_live() -> Self {
        Self {
            live: true,
            user_id: String::new(),
            devices: Vec::new(),
            devices_error: None,
            station: None,
            station_error: None,
            plug: None,
            plug_error: None,
            health: None,
            health_error: None,
            charger: None,
            charger_error: None,
            station_history: Vec::new(),
            plug_history: Vec::new(),
            plug_cloud: Vec::new(),
            station_cloud: Vec::new(),
            power_history_error: None,
            power_history_at: None,
        }
    }

    pub fn demo() -> Self {
        let devices = vec![
            DeviceRecord {
                did: "demo-station".into(),
                name: "桌面充电站".into(),
                model: "njcuk.enstor.ap01".into(),
                online: true,
                firmware: "1.0.2_0055".into(),
                home: "演示快照".into(),
                room: "书房".into(),
                pd_id: String::new(),
                icon_url: String::new(),
                subclass_id: String::new(),
                image_path: None,
                local_ip: String::new(),
            },
            DeviceRecord {
                did: "demo-plug".into(),
                name: "计量插座".into(),
                model: "yutai.plug.fsov8w".into(),
                online: true,
                firmware: "1.0.3_0004".into(),
                home: "演示快照".into(),
                room: "书房".into(),
                pd_id: String::new(),
                icon_url: String::new(),
                subclass_id: String::new(),
                image_path: None,
                local_ip: String::new(),
            },
            DeviceRecord {
                did: "demo-band".into(),
                name: "手环 10 Pro".into(),
                model: "miwear.watch.p67tc".into(),
                online: true,
                firmware: "3.101.043".into(),
                home: "演示快照".into(),
                room: "随身".into(),
                pd_id: String::new(),
                icon_url: String::new(),
                subclass_id: String::new(),
                image_path: None,
                local_ip: String::new(),
            },
            DeviceRecord {
                did: "demo-charger".into(),
                name: "10 号 Ultra 充电器".into(),
                model: "njcuk.fitting.ad1204".into(),
                online: true,
                firmware: "2.1.2_0079".into(),
                home: "演示快照".into(),
                room: "书房".into(),
                pd_id: String::new(),
                icon_url: String::new(),
                subclass_id: String::new(),
                image_path: None,
                local_ip: String::new(),
            },
            // 通用设备页演示：任意有标准 MIoT 规格的设备（这里是一台空调）。
            DeviceRecord {
                did: "demo-ac".into(),
                name: "客厅空调".into(),
                model: "xiaomi.aircondition.mt6".into(),
                online: true,
                firmware: "3.1.2_0001".into(),
                home: "演示快照".into(),
                room: "客厅".into(),
                pd_id: String::new(),
                icon_url: String::new(),
                subclass_id: String::new(),
                image_path: None,
                local_ip: String::new(),
            },
            // 摄像头演示：不启动画面源、不访问真实摄像机，界面明确标注演示数据。
            DeviceRecord {
                did: "demo-camera".into(),
                name: "客厅摄像头".into(),
                model: "chuangmi.camera.ipc019".into(),
                online: true,
                firmware: "3.5.1_0123".into(),
                home: "演示快照".into(),
                room: "客厅".into(),
                pd_id: String::new(),
                icon_url: String::new(),
                subclass_id: String::new(),
                image_path: None,
                local_ip: "192.168.1.88".into(),
            },
        ];

        let ports = vec![
            StationPort {
                index: 0,
                name: "C1".into(),
                switch_on: true,
                live: true,
                watt: 40.0,
                volt: Some(20.0),
                amp: Some(2.0),
                proto: "PD".into(),
            },
            StationPort {
                index: 1,
                name: "C2".into(),
                switch_on: false,
                live: false,
                watt: 0.0,
                volt: None,
                amp: None,
                proto: "PD".into(),
            },
            StationPort {
                index: 2,
                name: "C3".into(),
                switch_on: false,
                live: false,
                watt: 0.0,
                volt: None,
                amp: None,
                proto: "PD".into(),
            },
            StationPort {
                index: 3,
                name: "USB-A".into(),
                switch_on: true,
                live: true,
                watt: 5.6,
                volt: Some(5.2),
                amp: Some(1.0),
                proto: "SCP".into(),
            },
        ];

        let screen = ScreenSettings {
            backlight: 60,
            screen_off: 1,
            saver_time: 1,
            saver_mode: 3,
            saver_param: 1 | 2 | 4,
            saver_interval: 2,
            power_theme: 1,
            beep: true,
        };
        let screen_note = screen.summary();
        let station = StationData {
            did: "demo-station".into(),
            name: "桌面充电站".into(),
            model: "njcuk.enstor.ap01".into(),
            firmware: "1.0.2_0055".into(),
            online: true,
            total_power: 45.6,
            scene: Scene::Balanced,
            ports,
            screen,
            screen_note,
            updated: None,
        };

        let plug = PlugData {
            switch_on: true,
            power: 47.0,
            voltage: 229.0,
            current: 0.205,
            energy: 700.0,
            updated: None,
        };

        // 演示健康序列生成 90 天：健康页的 7/30/90 天范围切换都有数据；
        // 总览右栏只取尾部 7 天，保持旧演示快照的 7 根柱与今日 261 步。
        let week_labels = ["三", "四", "五", "六", "日", "一", "今天"];
        let labels: Vec<String> = (0..90)
            .map(|i| {
                if i >= 83 {
                    week_labels[i - 83].to_string()
                } else {
                    ["三", "四", "五", "六", "日", "一", "三"][i % 7].to_string()
                }
            })
            .collect();
        let last7_steps = [8200.0f32, 9100.0, 7900.0, 6300.0, 6000.0, 7200.0, 261.0];
        let steps_series: Vec<(String, f32)> = labels
            .iter()
            .enumerate()
            .map(|(i, l)| {
                let v = if i >= 83 {
                    last7_steps[i - 83]
                } else {
                    (7400.0
                        + ((i as f32) * 0.33).sin() * 1800.0
                        + ((i as f32) * 0.11).cos() * 700.0)
                        .max(1200.0)
                };
                (l.clone(), v)
            })
            .collect();
        let heart_series: Vec<(String, f32)> = labels
            .iter()
            .enumerate()
            .map(|(i, l)| {
                let v = if i == 89 {
                    81.0
                } else {
                    76.0 + ((i as f32) * 0.55).sin() * 5.0 + ((i as f32) * 0.17).cos() * 2.5
                };
                (l.clone(), v)
            })
            .collect();
        let sleep_series: Vec<(String, f32)> = labels
            .iter()
            .enumerate()
            .map(|(i, l)| {
                let v = if i == 89 {
                    7.4
                } else {
                    (7.1 + ((i as f32) * 0.41).sin() * 0.8).max(4.8)
                };
                (l.clone(), v)
            })
            .collect();
        let weight_series: Vec<(String, f32)> = labels
            .iter()
            .enumerate()
            .map(|(i, l)| {
                let v = if i == 89 {
                    75.0
                } else {
                    75.0 + ((i as f32) * 0.23).cos() * 0.8 + ((i as f32) * 0.07).sin() * 0.4
                };
                (l.clone(), v)
            })
            .collect();
        let health = HealthData {
            today_steps: 261,
            heart: Some(81.0),
            weight: Some(75.0),
            sleep_hours: Some(7.4),
            steps_series,
            heart_series,
            sleep_series,
            weight_series,
            updated: None,
        };

        let charger = ChargerData {
            ok: true,
            connected: true,
            total_power: 0.0,
            active_ports: 0,
            total_ports: 4,
            firmware: "2.1.2_0079".into(),
            message: String::new(),
        };

        Self {
            live: false,
            user_id: "demo".into(),
            devices,
            devices_error: None,
            station: Some(station),
            station_error: None,
            plug: Some(plug),
            plug_error: None,
            health: Some(health),
            health_error: None,
            charger: Some(charger),
            charger_error: None,
            station_history: crate::charts::station_series(),
            plug_history: crate::charts::plug_series(),
            plug_cloud: Vec::new(),
            station_cloud: Vec::new(),
            power_history_error: None,
            power_history_at: None,
        }
    }

    pub fn device_by_role(&self, role: Role) -> Option<&DeviceRecord> {
        self.devices.iter().find(|d| d.role() == role)
    }

    pub fn online_count(&self) -> usize {
        self.devices.iter().filter(|d| d.online).count()
    }

    pub fn online_text(&self) -> String {
        if self.devices.is_empty() {
            "—".into()
        } else {
            // 只陈述设备列表本身的在线数；BLE 充电器连接状态由调用方从
            // `snapshot.charger.connected` 单独读取，不再用 online_count - 1 硬凑。
            format!("设备列表 {} 台在线", self.online_count())
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Login,
    Overview,
    Devices,
    Health,
    Energy,
    Settings,
}

impl Page {
    pub const TABS: [(Page, &'static str); 5] = [
        (Page::Overview, "总览"),
        (Page::Devices, "设备"),
        (Page::Health, "健康"),
        (Page::Energy, "能源"),
        (Page::Settings, "设置"),
    ];

    pub fn tab_index(self) -> Option<usize> {
        Self::TABS.iter().position(|(p, _)| *p == self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginTab {
    Qr,
    Password,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum QrStatus {
    #[default]
    Idle,
    Loading,
    Ready,
    Waiting,
    Expired,
    Done,
    Error,
}

#[derive(Debug, Clone)]
pub struct LoginUi {
    pub tab: LoginTab,
    pub busy: bool,
    pub qr_path: Option<String>,
    pub qr_timeout: u32,
    pub qr_status: QrStatus,
    pub qr_message: String,
    pub pwd_busy: bool,
    pub otp_method: Option<String>,
    pub otp_message: String,
    pub hint: String,
    pub hint_error: bool,
    pub last_user: String,
}

impl Default for LoginUi {
    fn default() -> Self {
        Self {
            tab: LoginTab::Qr,
            busy: false,
            qr_path: None,
            qr_timeout: 300,
            qr_status: QrStatus::Idle,
            qr_message: String::new(),
            pwd_busy: false,
            otp_method: None,
            otp_message: String::new(),
            hint: String::new(),
            hint_error: false,
            last_user: String::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct SettingsView {
    pub mica: bool,
    pub auto_restore: bool,
    pub remember_session: bool,
    pub encrypt_session: bool,
    pub auto_lock_min: u32,
    pub console_enabled: bool,
    pub theme: String,
    pub last_user: String,
    /// 电量监控（充电站 + 插座功率）自动刷新间隔（秒）；0 = 关闭。
    pub power_refresh_secs: u32,
    /// 通用设备页是否启用 AI 生成适配界面。
    pub ai_enabled: bool,
    /// OpenAI 兼容的 Chat Completions 基础地址。
    pub ai_base_url: String,
    /// 模型名。
    pub ai_model: String,
    /// 本机是否已保存可解密的 AI API Key（只读状态，不参与保存）。
    pub ai_key_saved: bool,
    /// 可选的插件附加 accessKey（官方插件接口不需要；留空即可，仅兼容排查用）。
    pub plugin_access_key: String,
    /// 自动检查 GitHub Releases 新版本（进入设置页时触发；只访问 api.github.com）。
    pub auto_update: bool,
    /// 上次自动检查更新的时间戳（毫秒），用于 12 小时节流。
    pub update_last_check_ms: i64,
}

impl Default for SettingsView {
    fn default() -> Self {
        Self {
            mica: true,
            auto_restore: true,
            remember_session: true,
            encrypt_session: true,
            auto_lock_min: 15,
            console_enabled: false,
            theme: "system".into(),
            last_user: String::new(),
            power_refresh_secs: 5,
            ai_enabled: false,
            ai_base_url: "https://api.deepseek.com/v1".into(),
            ai_model: "deepseek-chat".into(),
            ai_key_saved: false,
            plugin_access_key: String::new(),
            auto_update: true,
            update_last_check_ms: 0,
        }
    }
}

// ───────────────────────── AI 适配：服务商类型预设与可用模型 ─────────────────────────

/// 一个服务商**类型**预设：选择后只填接口地址（及固定本地 Key），不包含 / 不填写模型名。
/// 可用模型由单独的「获取可用模型」按钮请求 `{base_url}/models` 动态取得。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AiProviderPreset {
    pub provider: &'static str,
    pub base_url: &'static str,
    /// 仅当该类型使用固定本地 Key 时非空（Magpie 网关固定为 `magpie`）。
    pub suggested_key: &'static str,
    pub note: &'static str,
}

/// Magpie 本地网关（yetone/magpie，默认 `127.0.0.1:3425`）的 OpenAI 兼容入口。
pub const MAGPIE_BASE_URL: &str = "http://127.0.0.1:3425/v1";
pub const MAGPIE_API_KEY: &str = "magpie";

/// 内置服务商类型预设（只选类型，不预置任何模型）。
pub const AI_PROVIDER_PRESETS: &[AiProviderPreset] = &[
    AiProviderPreset { provider: "Magpie", base_url: MAGPIE_BASE_URL, suggested_key: MAGPIE_API_KEY, note: "本地网关 · 127.0.0.1:3425 · Key 固定 magpie · 模型动态读取" },
    AiProviderPreset { provider: "DeepSeek", base_url: "https://api.deepseek.com/v1", suggested_key: "", note: "官方 OpenAI 兼容接口" },
    AiProviderPreset { provider: "OpenAI", base_url: "https://api.openai.com/v1", suggested_key: "", note: "官方 OpenAI 兼容接口" },
    AiProviderPreset { provider: "Ollama", base_url: "http://localhost:11434/v1", suggested_key: "", note: "本地 Ollama · 无需 Key" },
    AiProviderPreset { provider: "通义千问", base_url: "https://dashscope.aliyuncs.com/compatible-mode/v1", suggested_key: "", note: "阿里云百炼兼容模式" },
    AiProviderPreset { provider: "智谱 GLM", base_url: "https://open.bigmodel.cn/api/paas/v4", suggested_key: "", note: "智谱开放平台" },
    AiProviderPreset { provider: "Kimi", base_url: "https://api.moonshot.cn/v1", suggested_key: "", note: "月之暗面" },
    AiProviderPreset { provider: "硅基流动", base_url: "https://api.siliconflow.cn/v1", suggested_key: "", note: "SiliconFlow" },
    AiProviderPreset { provider: "OpenRouter", base_url: "https://openrouter.ai/api/v1", suggested_key: "", note: "聚合路由" },
    AiProviderPreset { provider: "Gemini", base_url: "https://generativelanguage.googleapis.com/v1beta/openai", suggested_key: "", note: "Google AI Studio OpenAI 兼容入口" },
];

/// `GET {base_url}/models` 返回的一个可用模型（Magpie / Ollama / OpenAI 兼容服务通用）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteModel {
    pub id: String,
    pub name: String,
    pub provider: String,
}

/// 多关键词 AND 子串匹配（大小写不敏感）：输入 `qwen 7b` 可匹配 Qwen2.5-7B。
pub fn preset_matches(haystack: &str, query: &str) -> bool {
    let h = haystack.to_lowercase();
    query
        .split_whitespace()
        .all(|token| h.contains(&token.to_lowercase()))
}

/// 由接口地址推导可用模型端点：`{base_url 去掉末尾斜杠}/models`，只允许 http / https。
pub fn available_models_url(base_url: &str) -> Result<String, String> {
    let base = base_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return Err("请先填写接口地址或选择类型预设".into());
    }
    if !(base.starts_with("http://") || base.starts_with("https://")) {
        return Err("接口地址需以 http:// 或 https:// 开头".into());
    }
    Ok(format!("{base}/models"))
}

/// 解析 OpenAI 兼容 `GET /models` 响应。返回顺序保持服务端顺序（Magpie 的 auto / 路由组通常在前）。
pub fn parse_available_models(v: &Value) -> Result<Vec<RemoteModel>, String> {
    let arr = v
        .get("data")
        .and_then(|d| d.as_array())
        .ok_or_else(|| "可用模型接口响应缺少 data 数组（需要 OpenAI 兼容的 GET /models）".to_string())?;
    let mut out: Vec<RemoteModel> = Vec::new();
    for item in arr {
        let Some(id) = item.get("id").and_then(|x| x.as_str()).map(str::trim) else {
            continue;
        };
        if id.is_empty() {
            continue;
        }
        let name = item
            .get("display_name")
            .or_else(|| item.get("name"))
            .or_else(|| item.get("magpie_label"))
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(id)
            .to_string();
        let provider = item
            .get("owned_by")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if !out.iter().any(|m| m.id == id) {
            out.push(RemoteModel {
                id: id.to_string(),
                name,
                provider,
            });
        }
    }
    Ok(out)
}

/// 通用设备页（`Role::Other`）的界面状态：规格 → 适配档（规则 / AI）→ 实时属性值。
/// 缺失的属性不会补 0：`values` 里没有对应 key 就显示「—」，控件禁用。
#[derive(Debug, Clone, Default)]
pub struct GenericUi {
    pub did: String,
    pub model: String,
    pub name: String,
    pub firmware: String,
    /// 正在读取规格 / 缓存档 / 首轮读数。
    pub loading: bool,
    /// 规格站不可达 / 非标准 MIoT 设备等；此时不能生成也不能控制。
    pub spec_error: Option<String>,
    pub profile: Option<Profile>,
    /// AI 适配失败原因（旧 profile 仍保留可用）。
    pub adapt_error: Option<String>,
    /// AI 正在生成适配档。
    pub generating: bool,
    /// 各属性最近一次成功读取到的值，key = "siid.piid"。
    pub values: BTreeMap<String, Value>,
    /// 最近一次读取属性值的错误（部分属性缺失不算错误，只会在 values 里缺 key）。
    pub values_error: Option<String>,
    pub values_loaded: bool,
    /// 一次属性写入 + 回读进行中。
    pub write_busy: bool,
    /// 是否展开显示适配档 JSON。
    pub show_json: bool,
    /// 设备产品图缓存路径（米家公开 CDN，按 pd_id 动态获取）。
    pub image_path: Option<String>,
    /// 官方插件摘要（main.bundle 提取结果；只作 AI 参考，不执行插件代码）。
    pub plugin: Option<mihome_app::plugin::PluginDigest>,
    pub plugin_loading: bool,
    pub plugin_error: Option<String>,
    /// 一键 Issue 结果（供界面兜底展示 / 复制 / 重试，即使系统拦截自动打开也能拿到链接与路径）。
    pub issue_url: Option<String>,
    pub issue_zip: Option<String>,
    pub issue_note: Option<String>,
}

impl GenericUi {
    /// 切换到另一台设备 / 重新加载时重置；同一台设备重载保留旧读数直到新值到达。
    pub fn begin_load(&mut self, did: &str, model: &str, name: &str, firmware: &str) {
        if self.did != did {
            *self = GenericUi {
                did: did.to_string(),
                model: model.to_string(),
                name: name.to_string(),
                firmware: firmware.to_string(),
                loading: true,
                ..Default::default()
            };
        } else {
            self.model = model.to_string();
            self.name = name.to_string();
            self.firmware = firmware.to_string();
            self.loading = true;
            self.spec_error = None;
            self.adapt_error = None;
            self.plugin_loading = false;
            self.plugin_error = None;
            // 保留旧读数用于显示，但在新值到达前禁用所有写入，避免拿过期状态做判断。
            self.values_loaded = false;
        }
    }

    /// 该属性当前是否有可写条件：真实在线、没有写入 / 加载中、且已读到值。
    pub fn writable_now(&self, online: bool) -> bool {
        online && !self.write_busy && !self.loading && !self.generating && self.values_loaded
    }

    pub fn bool_value(&self, prop: &str) -> Option<bool> {
        self.values.get(prop).and_then(|v| v.as_bool())
    }

    pub fn number_value(&self, prop: &str) -> Option<f64> {
        self.values.get(prop).and_then(|v| match v {
            Value::Number(n) => n.as_f64(),
            Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
            _ => None,
        })
    }
}

/// 演示用空调规格：字段结构与 `mihome_app::spec::spec_for` 的规范化输出一致，
/// 属性号对齐常见 MIoT 空调（2.1 电源 / 2.2 模式 / 2.4 目标温度 / 2.5 风速 / 2.8 摆风）。
fn demo_ac_spec() -> Value {
    serde_json::json!({
        "model": "xiaomi.aircondition.mt6",
        "urn": "urn:miot-spec-v2:device:air-conditioner:0000A004:xiaomi-mt6:1",
        "hash": "demo-ac-v1",
        "name": "空调",
        "cached": true,
        "services": [
            {"siid": 2, "name": "空调", "props": [
                {"siid": 2, "piid": 1, "key": "on", "name": "开关", "format": "bool", "unit": "", "range": [], "values": [], "readable": true, "writable": true},
                {"siid": 2, "piid": 2, "key": "mode", "name": "模式", "format": "uint8", "unit": "", "range": [0, 8, 1], "values": [{"value": 0, "label": "自动"}, {"value": 2, "label": "制冷"}, {"value": 4, "label": "制热"}, {"value": 8, "label": "除湿"}], "readable": true, "writable": true},
                {"siid": 2, "piid": 4, "key": "target-temperature", "name": "目标温度", "format": "float", "unit": "°C", "range": [16, 31, 1], "values": [], "readable": true, "writable": true},
                {"siid": 2, "piid": 5, "key": "fan-level", "name": "风速", "format": "uint8", "unit": "", "range": [0, 3, 1], "values": [{"value": 0, "label": "自动"}, {"value": 1, "label": "低"}, {"value": 2, "label": "中"}, {"value": 3, "label": "高"}], "readable": true, "writable": true},
                {"siid": 2, "piid": 8, "key": "swing", "name": "摆风", "format": "bool", "unit": "", "range": [], "values": [], "readable": true, "writable": true}
            ]},
            {"siid": 4, "name": "环境", "props": [
                {"siid": 4, "piid": 1, "key": "temperature", "name": "室内温度", "format": "float", "unit": "°C", "range": [-30, 100, 0.1], "values": [], "readable": true, "writable": false},
                {"siid": 4, "piid": 2, "key": "relative-humidity", "name": "相对湿度", "format": "float", "unit": "%", "range": [0, 100, 1], "values": [], "readable": true, "writable": false}
            ]}
        ]
    })
}

/// 演示快照里的通用设备页：用规则引擎从演示规格生成，再标记为 AI 适配档并配一组演示读数。
/// 真实会话下的适配档一律来自后端（规格站 + 缓存 / AI），不会使用这里的演示数据。
pub fn demo_generic_ui() -> GenericUi {
    let spec = demo_ac_spec();
    let mut profile = mihome_app::profile::rule_profile(&spec, "3.1.2_0001", "客厅空调");
    profile.source = "ai".into();
    let mut values: BTreeMap<String, Value> = BTreeMap::new();
    values.insert("2.1".into(), serde_json::json!(true));
    values.insert("2.2".into(), serde_json::json!(2));
    values.insert("2.4".into(), serde_json::json!(26));
    values.insert("2.5".into(), serde_json::json!(1));
    values.insert("2.8".into(), serde_json::json!(false));
    values.insert("4.1".into(), serde_json::json!(24.6));
    values.insert("4.2".into(), serde_json::json!(52));
    GenericUi {
        did: "demo-ac".into(),
        model: "xiaomi.aircondition.mt6".into(),
        name: "客厅空调".into(),
        firmware: "3.1.2_0001".into(),
        loading: false,
        spec_error: None,
        profile: Some(profile),
        adapt_error: None,
        generating: false,
        values,
        values_error: None,
        values_loaded: true,
        write_busy: false,
        show_json: false,
        image_path: None,
        plugin: None,
        plugin_loading: false,
        plugin_error: None,
        issue_url: None,
        issue_zip: None,
        issue_note: None,
    }
}

/// 摄像头设备页状态：由后台托管的 go2rtc 画面源 + 约每秒一帧的本机快照预览。
/// 不在界面 / 日志中保存 passToken；真实取流只在用户点「开始预览」后启动。
#[derive(Debug, Clone, Default)]
pub struct CameraUi {
    pub did: String,
    pub model: String,
    pub name: String,
    pub local_ip: String,
    /// 正在启动画面源（定位 go2rtc / 写配置 / 等本机 API 就绪）。
    pub starting: bool,
    /// 画面源运行中，快照轮询已开始（首帧可能还要等摄像机 P2P 握手）。
    pub running: bool,
    /// 启动失败或运行中致命错误。
    pub error: Option<String>,
    /// 最近一帧快照的本地文件路径（a/b 两个文件交替写，强制界面重新加载）。
    pub frame_path: Option<String>,
    pub frame_seq: u64,
    pub frame_at: Option<i64>,
    /// 非致命提示（例如摄像机暂未应答，仍在重试）。
    pub warn: Option<String>,
    /// go2rtc 自带网页播放器地址（仅本机回环地址）。
    pub web_url: Option<String>,
    pub api_port: Option<u16>,
    /// 设备产品图缓存路径（来自米家公开 CDN，按 pd_id 获取）。
    pub image_path: Option<String>,
}

impl CameraUi {
    /// 选中某台摄像头：换设备时清空状态；同一台设备只更新元信息（保留正在预览的状态）。
    pub fn select(&mut self, did: &str, model: &str, name: &str, local_ip: &str) {
        if self.did != did {
            *self = CameraUi {
                did: did.to_string(),
                model: model.to_string(),
                name: name.to_string(),
                local_ip: local_ip.to_string(),
                ..Default::default()
            };
        } else {
            self.model = model.to_string();
            self.name = name.to_string();
            self.local_ip = local_ip.to_string();
        }
    }

    pub fn begin_start(&mut self) {
        self.starting = true;
        self.running = false;
        self.error = None;
        self.warn = None;
        self.frame_path = None;
        self.frame_seq = 0;
        self.frame_at = None;
        self.web_url = None;
        self.api_port = None;
    }

    /// 停止 / 失败后清空运行态，保留设备信息以便面板继续显示。
    pub fn reset_runtime(&mut self) {
        let (did, model, name, local_ip, image_path) = (
            std::mem::take(&mut self.did),
            std::mem::take(&mut self.model),
            std::mem::take(&mut self.name),
            std::mem::take(&mut self.local_ip),
            self.image_path.take(),
        );
        *self = CameraUi {
            did,
            model,
            name,
            local_ip,
            image_path,
            ..Default::default()
        };
    }

    pub fn is_active(&self) -> bool {
        self.starting || self.running
    }
}

/// 本机会话文件的真实落盘状态（从 session.json 内容读取，而不是从设置开关推断）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SessionFileState {
    /// session.json 是否存在。
    pub saved: bool,
    /// 文件是否是 `{"enc":"dpapi",...}` 的 DPAPI 密文。
    pub encrypted: bool,
}

pub struct State {
    pub page: Page,
    pub snapshot: Snapshot,
    pub login: LoginUi,
    pub settings: SettingsView,
    pub sync: String,
    pub toast: Option<String>,
    pub booting: bool,
    pub loading: bool,
    /// 健康页当前选择的统计范围：7 / 30 / 90 天。
    pub health_days: u32,
    pub health_loading: bool,
    pub selected_device: usize,
    pub login_checked: bool,
    pub compact: bool,
    pub mica_active: bool,
    pub mica_supported: bool,
    /// 当前窗口里输入框的焦点提示；登录页切页签时用于把输入框设成对应状态。
    pub last_refresh_ms: i64,
    /// 图表悬停读数：哪张图、哪个采样点。跟随渲染读取，离开图表或切换页面即清除。
    pub chart_hover: Option<ChartHover>,
    /// 电量监控自动刷新（只轮询充电站 + 插座）：是否已有一次 PollPower 在后台执行。
    pub power_poll_inflight: bool,
    /// 当前/上一次电量轮询的发起时间；用于卡死保护与恢复按钮状态。
    pub power_poll_since: Option<std::time::Instant>,
    /// 上一次电量数据（充电站 / 插座 / 手动刷新）到达的时间，用来计算自动刷新是否到点。
    pub last_power_poll: Option<std::time::Instant>,
    /// 最近一次自动轮询是否有任一读数读取失败（仅用于状态指示，不弹 toast）。
    pub power_poll_failed: bool,
    /// 「智慧屏设置」面板是否打开（入口：充电站卡底部的屏幕摘要）。
    pub screen_panel: bool,
    /// 是否有一次屏幕属性写入（含回读）正在进行；期间控件置灰，结束后由 `ScreenWritten` 清除。
    pub screen_busy: bool,
    /// 是否有一次端口开关 / 场景写入（含回读）正在进行；结束后由 `StationWriteDone` 清除。
    pub station_busy: bool,
    /// 是否有一次插座写入（含回读）正在进行；结束后由 `PlugWriteDone` 清除。
    pub plug_busy: bool,
    /// 窗口是否处于置顶状态（SetWindowPos HWND_TOPMOST）。
    pub pinned: bool,
    /// `MIHOME_GPUI_NO_MICA` 强制不透明：此时 Mica 开关禁用，避免「开关开但实际不透明」。
    pub mica_env_off: bool,
    /// 最近一次读取到的 session.json 真实状态。
    pub session_file: SessionFileState,
    /// 「退出登录」二次确认弹窗是否打开。
    pub logout_confirm: bool,
    /// 演示模式下被关掉的端口此前是否在输出、功率多少（重新打开时恢复）。
    demo_port_saved: Vec<Option<(bool, f32)>>,
    /// 演示模式下插座关闭前的功率（重新打开时恢复）。
    demo_plug_saved_power: Option<f32>,
    /// 通用设备页状态（`Role::Other`）。
    pub generic: GenericUi,
    /// 摄像头设备页状态（`Role::Camera`）。
    pub camera: CameraUi,
    /// 自动更新状态（GitHub Releases）。
    pub update: mihome_app::update::UpdateInfo,
    /// 本次运行是否已自动检查过更新（避免重复触发）。
    pub update_checked_once: bool,
}

/// 图表悬停定位：`key` 标识图表（同一屏内唯一），`index` 是数据下标。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChartHover {
    pub key: &'static str,
    pub index: usize,
}

/// 总览设备栏的优先顺序：充电站 → 插座 → 手环 → 充电器 → 其它设备。
/// 返回的是 `devices` 里的原始下标，供设备栏点击切换与默认选中使用。
pub fn overview_order(devices: &[DeviceRecord]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..devices.len()).collect();
    order.sort_by_key(|&i| {
        let d = &devices[i];
        let rank = match d.role() {
            Role::Station => 0,
            Role::Plug => 1,
            Role::Band => 2,
            Role::Charger => 3,
            Role::Camera => 4,
            Role::Other => 5,
        };
        (rank, d.name.clone())
    });
    order
}

impl State {
    pub fn new() -> Self {
        let mut s = Self {
            page: Page::Login,
            snapshot: Snapshot::empty_live(),
            login: LoginUi::default(),
            settings: SettingsView::default(),
            sync: "—".into(),
            toast: None,
            booting: true,
            loading: false,
            health_days: 30,
            health_loading: false,
            selected_device: 0,
            login_checked: false,
            compact: false,
            mica_active: false,
            mica_supported: false,
            last_refresh_ms: 0,
            chart_hover: None,
            power_poll_inflight: false,
            power_poll_since: None,
            last_power_poll: None,
            power_poll_failed: false,
            screen_panel: false,
            screen_busy: false,
            station_busy: false,
            plug_busy: false,
            pinned: false,
            mica_env_off: false,
            session_file: SessionFileState::default(),
            logout_confirm: false,
            demo_port_saved: vec![None; 4],
            demo_plug_saved_power: None,
            generic: GenericUi::default(),
            camera: CameraUi::default(),
            update: mihome_app::update::UpdateInfo::idle(env!("CARGO_PKG_VERSION")),
            update_checked_once: false,
        };
        s.settings = crate::backend::load_settings_view();
        s.login.last_user = s.settings.last_user.clone();
        s
    }

    // ── 派生读数（演示与真实快照共用） ────────────────────────────

    pub fn station(&self) -> Option<&StationData> {
        self.snapshot.station.as_ref()
    }

    pub fn station_w(&self) -> f32 {
        self.snapshot.station.as_ref().map(|s| s.total_power).unwrap_or(0.0)
    }

    pub fn plug_w(&self) -> f32 {
        self.snapshot.plug.as_ref().map(|p| p.power).unwrap_or(0.0)
    }

    pub fn plug_on(&self) -> bool {
        self.snapshot.plug.as_ref().map(|p| p.switch_on).unwrap_or(false)
    }

    pub fn total_w(&self) -> f32 {
        self.station_w() + self.plug_w()
    }

    pub fn live_ports(&self) -> usize {
        self.snapshot
            .station
            .as_ref()
            .map(|s| s.live_ports())
            .unwrap_or(0)
    }

    pub fn port_switch(&self, i: usize) -> bool {
        self.snapshot
            .station
            .as_ref()
            .and_then(|s| s.ports.get(i))
            .map(|p| p.switch_on)
            .unwrap_or(false)
    }

    pub fn port_w(&self, i: usize) -> f32 {
        self.snapshot
            .station
            .as_ref()
            .and_then(|s| s.ports.get(i))
            .map(|p| if p.live { p.watt } else { 0.0 })
            .unwrap_or(0.0)
    }

    pub fn is_live(&self, i: usize) -> bool {
        self.snapshot
            .station
            .as_ref()
            .and_then(|s| s.ports.get(i))
            .map(|p| p.live)
            .unwrap_or(false)
    }

    pub fn scene(&self) -> Scene {
        self.snapshot
            .station
            .as_ref()
            .map(|s| s.scene)
            .unwrap_or(Scene::Balanced)
    }

    pub fn band_steps(&self) -> u32 {
        self.snapshot
            .health
            .as_ref()
            .map(|h| h.today_steps)
            .unwrap_or(0)
    }

    pub fn band_heart(&self) -> Option<f32> {
        self.snapshot.health.as_ref().and_then(|h| h.heart)
    }

    pub fn band_weight(&self) -> Option<f32> {
        self.snapshot.health.as_ref().and_then(|h| h.weight)
    }

    pub fn band_sleep(&self) -> Option<f32> {
        self.snapshot.health.as_ref().and_then(|h| h.sleep_hours)
    }

    pub fn band_meta(&self) -> String {
        let h = self.band_heart();
        let w = self.band_weight();
        match (h, w) {
            (Some(hb), Some(wt)) => format!("心率 {:.0} bpm · {:.1} kg", hb, wt),
            (Some(hb), None) => format!("心率 {:.0} bpm", hb),
            (None, Some(wt)) => format!("体重 {:.1} kg", wt),
            _ => "等待健康数据".into(),
        }
    }

    pub fn scene_note(&self) -> &'static str {
        self.scene().note()
    }

    // ── 导航与会话切换 ───────────────────────────────────────────

    /// 充电站与插座**两边**都有可用的云端 30 分钟历史时，主图才使用云端序列；
    /// 任一边缺失就整张主图回退到本机采样，避免把本机回退数据画在「云端历史」图里。
    pub fn main_cloud_series(&self) -> Option<(Vec<f32>, Vec<f32>, Vec<f32>)> {
        if !self.snapshot.live {
            return None;
        }
        let now = unix_now();
        let st = cloud_bucket_series(&self.snapshot.station_cloud, now, 30, 60)?;
        let pl = cloud_bucket_series(&self.snapshot.plug_cloud, now, 30, 60)?;
        let total = st.iter().zip(pl.iter()).map(|(a, b)| a + b).collect();
        Some((st, pl, total))
    }

    /// 插座聚焦图 / 插座卡自己的云端序列：只要求插座云端点可用。
    pub fn plug_cloud_series(&self) -> Option<Vec<f32>> {
        if !self.snapshot.live {
            return None;
        }
        cloud_bucket_series(&self.snapshot.plug_cloud, unix_now(), 30, 60)
    }

    /// 电量监控自动刷新是否到点：仅真实会话、非登录页、开关开启、没有其它读取在跑。
    /// 只用于充电站 + 插座（功率 / 电量）轮询；演示模式、首次加载与手动刷新期间都不触发。
    pub fn power_poll_due(&self, now: std::time::Instant) -> bool {
        let secs = self.settings.power_refresh_secs;
        if secs == 0 || !self.snapshot.live || self.page == Page::Login {
            return false;
        }
        if self.loading || self.power_poll_inflight {
            return false;
        }
        match self.last_power_poll {
            Some(t) => now.saturating_duration_since(t) >= std::time::Duration::from_secs(secs as u64),
            None => true,
        }
    }

    pub fn go(&mut self, page: Page) {
        self.page = page;
        self.chart_hover = None;
        self.screen_panel = false;
        self.logout_confirm = false;
    }

    pub fn tab_clicked(&mut self, idx: usize, _label: &str) {
        if let Some((page, _)) = Page::TABS.get(idx) {
            self.page = *page;
            self.chart_hover = None;
            self.screen_panel = false;
            self.logout_confirm = false;
        }
    }

    /// 智慧屏设置是否允许写入：真实会话 + 充电站在线 + 没有进行中的写入（演示 / 离线只读）。
    pub fn screen_editable(&self) -> bool {
        self.snapshot.live
            && !self.screen_busy
            && self.snapshot.station.as_ref().map(|s| s.online).unwrap_or(false)
    }

    /// 充电站端口开关与场景切换是否可写：演示模式本地操作始终可用；
    /// 真实会话要求充电站在线、数据已加载且没有进行中的写入 / 回读。
    pub fn station_controls_enabled(&self) -> bool {
        if !self.snapshot.live {
            return self.snapshot.station.is_some();
        }
        !self.station_busy
            && self
                .snapshot
                .station
                .as_ref()
                .map(|s| s.online)
                .unwrap_or(false)
    }

    /// 插座开关是否可写：演示模式本地操作始终可用；真实会话要求已读到插座数据且
    /// 没有进行中的写入 / 回读。
    pub fn plug_controls_enabled(&self) -> bool {
        if !self.snapshot.live {
            return self.snapshot.plug.is_some();
        }
        !self.plug_busy && self.snapshot.plug.is_some()
    }

    /// 开发 / 截图预览用：`MIHOME_DEMO_PREVIEW=<bundle.json>` 时，把演示通用页替换为
    /// 一份真实的 AI 适配档（`device` + `profile` + 合成 `values`），便于查看生成效果。
    /// 未设置该环境变量时演示始终使用内置空调，不受任何文件影响。
    fn apply_demo_preview(&mut self) {
        let Ok(path) = std::env::var("MIHOME_DEMO_PREVIEW") else {
            return;
        };
        let Ok(raw) = std::fs::read_to_string(path.trim()) else {
            return;
        };
        let Ok(v) = serde_json::from_str::<Value>(&raw) else {
            return;
        };
        let Some(profile) = v.get("profile").cloned().and_then(|p| {
            serde_json::from_value::<mihome_app::profile::Profile>(p).ok()
        }) else {
            return;
        };
        let dev_name = v["device"]["name"].as_str().unwrap_or("演示设备").to_string();
        let model = v["device"]["model"]
            .as_str()
            .unwrap_or(&profile.model)
            .to_string();
        let firmware = v["device"]["firmware"]
            .as_str()
            .unwrap_or(&profile.firmware)
            .to_string();
        let room = v["device"]["room"].as_str().unwrap_or("演示快照").to_string();
        let image_path = v
            .get("image_path")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let values: BTreeMap<String, Value> = v
            .get("values")
            .and_then(|x| serde_json::from_value(x.clone()).ok())
            .unwrap_or_default();
        for d in &mut self.snapshot.devices {
            if d.did == "demo-ac" {
                d.name = dev_name.clone();
                d.model = model.clone();
                d.firmware = firmware.clone();
                d.room = room.clone();
                d.image_path = image_path.clone();
            }
        }
        self.generic = GenericUi {
            did: "demo-ac".into(),
            model,
            name: dev_name,
            firmware,
            loading: false,
            spec_error: None,
            profile: Some(profile),
            adapt_error: None,
            generating: false,
            values,
            values_error: None,
            values_loaded: true,
            write_busy: false,
            show_json: false,
            image_path,
            plugin: None,
            plugin_loading: false,
            plugin_error: None,
            issue_url: None,
            issue_zip: None,
            issue_note: None,
        };
    }

    pub fn enter_demo(&mut self) {
        self.snapshot = Snapshot::demo();
        self.generic = demo_generic_ui();
        self.apply_demo_preview();
        self.camera = CameraUi::default();
        self.page = Page::Overview;
        self.sync = "演示快照".into();
        self.booting = false;
        self.loading = false;
        self.health_days = 30;
        self.health_loading = false;
        self.login.busy = false;
        self.login.pwd_busy = false;
        self.toast = Some("已进入演示视图 · 未连接小米账号".into());
        self.selected_device = 0;
        self.chart_hover = None;
        self.power_poll_inflight = false;
        self.power_poll_since = None;
        self.last_power_poll = None;
        self.power_poll_failed = false;
        self.screen_panel = false;
        self.screen_busy = false;
        self.station_busy = false;
        self.plug_busy = false;
        self.logout_confirm = false;
        self.demo_port_saved = vec![None; 4];
        self.demo_plug_saved_power = None;
    }

    pub fn enter_live(&mut self, user_id: &str) {
        self.snapshot = Snapshot::empty_live();
        self.snapshot.user_id = user_id.to_string();
        self.page = Page::Overview;
        self.booting = false;
        self.loading = true;
        self.health_days = 30;
        self.health_loading = true;
        self.login.busy = false;
        self.login.pwd_busy = false;
        self.login.qr_status = QrStatus::Done;
        self.login.hint.clear();
        self.login.otp_method = None;
        self.sync = hms_now();
        self.toast = None;
        self.selected_device = 0;
        self.chart_hover = None;
        self.power_poll_inflight = false;
        self.power_poll_since = None;
        self.last_power_poll = Some(std::time::Instant::now());
        self.power_poll_failed = false;
        self.screen_panel = false;
        self.screen_busy = false;
        self.station_busy = false;
        self.plug_busy = false;
        self.logout_confirm = false;
        self.demo_port_saved = vec![None; 4];
        self.demo_plug_saved_power = None;
        self.generic = GenericUi::default();
        self.camera = CameraUi::default();
    }

    pub fn back_to_login(&mut self, message: &str) {
        self.page = Page::Login;
        self.snapshot = Snapshot::empty_live();
        self.loading = false;
        self.health_days = 30;
        self.health_loading = false;
        self.booting = false;
        self.login.busy = false;
        self.login.pwd_busy = false;
        self.login.otp_method = None;
        self.login.qr_status = QrStatus::Idle;
        self.login.qr_path = None;
        self.login.hint = message.to_string();
        self.login.hint_error = !message.is_empty();
        self.sync = "—".into();
        self.toast = None;
        self.selected_device = 0;
        self.chart_hover = None;
        self.power_poll_inflight = false;
        self.power_poll_since = None;
        self.last_power_poll = None;
        self.power_poll_failed = false;
        self.screen_panel = false;
        self.screen_busy = false;
        self.station_busy = false;
        self.plug_busy = false;
        self.logout_confirm = false;
        self.generic = GenericUi::default();
        self.camera = CameraUi::default();
    }

    pub fn logout_display(&mut self) {
        self.back_to_login("已退出登录");
        self.login.hint_error = false;
    }

    // ── 演示模式本地操作 ─────────────────────────────────────────

    pub fn demo_toggle_port(&mut self, i: usize) {
        let saved = self.demo_port_saved.get(i).copied().flatten();
        let mut saved_after = saved;
        let msg = {
            let Some(st) = self.snapshot.station.as_mut() else {
                return;
            };
            let Some(p) = st.ports.get_mut(i) else {
                return;
            };
            p.switch_on = !p.switch_on;
            if !p.switch_on {
                // 记住关闭前的真实输出状态，下次打开时恢复（否则演示里的
                // C1 / USB-A / 插座会被永久变成 0 W）。
                saved_after = Some((p.live, p.watt));
                p.live = false;
                p.watt = 0.0;
            } else if let Some((live, watt)) = saved {
                saved_after = None;
                p.live = live;
                p.watt = if live { watt } else { 0.0 };
            } else if p.volt.is_some() && p.amp.is_some() && p.watt <= 0.05 {
                // 演示：打开空载口仍然空载，不虚报功率。
                p.live = false;
            }
            let name = p.name.clone();
            let live = p.live;
            let watt = p.watt;
            let on = p.switch_on;
            st.recalc_from_ports();
            if on {
                if live {
                    format!("已打开 {} 端口 · {:.1} W", name, watt)
                } else {
                    format!("已打开 {} 端口 · 空载", name)
                }
            } else {
                format!("已关闭 {} 端口", name)
            }
        };
        if i < self.demo_port_saved.len() {
            self.demo_port_saved[i] = saved_after;
        }
        self.toast = Some(msg);
    }

    pub fn toggle_port_local(&mut self, i: usize) {
        if self.snapshot.live {
            // 真实模式下先做乐观切换，写入结果由 Station 事件校正。
            let msg_opt = self.snapshot.station.as_mut().and_then(|st| {
                let p = st.ports.get_mut(i)?;
                let was_live = p.live;
                let watt = p.watt;
                p.switch_on = !p.switch_on;
                if !p.switch_on {
                    p.live = false;
                    p.watt = 0.0;
                }
                let name = p.name.clone();
                let on = p.switch_on;
                if !on && was_live {
                    st.total_power = (st.total_power - watt).max(0.0);
                }
                Some(if on {
                    format!("正在打开 {} 端口…", name)
                } else {
                    format!("正在关闭 {} 端口…", name)
                })
            });
            if let Some(m) = msg_opt {
                self.toast = Some(m);
            }
        } else {
            self.demo_toggle_port(i);
        }
    }

    pub fn demo_toggle_plug(&mut self) {
        let saved = self.demo_plug_saved_power.take();
        let mut saved_after = None;
        let msg;
        {
            let Some(plug) = self.snapshot.plug.as_mut() else {
                self.demo_plug_saved_power = saved;
                return;
            };
            if plug.switch_on {
                saved_after = Some(plug.power);
                plug.switch_on = false;
                plug.power = 0.0;
                msg = "插座已关闭 · 0.0 W".to_string();
            } else {
                plug.switch_on = true;
                plug.power = saved.unwrap_or(plug.power);
                msg = format!("插座已打开 · {:.1} W", plug.power);
            }
        }
        self.demo_plug_saved_power = saved_after;
        self.toast = Some(msg);
    }

    pub fn toggle_plug_local(&mut self) {
        if self.snapshot.live {
            let msg = if let Some(plug) = self.snapshot.plug.as_mut() {
                plug.switch_on = !plug.switch_on;
                if !plug.switch_on {
                    plug.power = 0.0;
                }
                if plug.switch_on {
                    "正在打开插座…".to_string()
                } else {
                    "正在关闭插座…".to_string()
                }
            } else {
                return;
            };
            self.toast = Some(msg);
        } else {
            self.demo_toggle_plug();
        }
    }

    pub fn set_scene(&mut self, scene: Scene) {
        if let Some(st) = self.snapshot.station.as_mut() {
            st.scene = scene;
        }
        self.toast = Some(format!(
            "{}充电场景「{}」",
            if self.snapshot.live { "正在切换" } else { "已切换到" },
            scene.label()
        ));
    }

    pub fn mark_synced(&mut self, msg: Option<String>) {
        self.sync = hms_now();
        self.loading = false;
        if let Some(m) = msg {
            self.toast = Some(m);
        }
    }
}

fn pct_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(*b, b'-' | b'_' | b'.' | b'~') {
            out.push(*b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

/// 规格摘要（从缓存的规范化规格里只读统计，不含真实读数）。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IssueSpecSummary {
    pub urn: String,
    pub services: usize,
    pub props: usize,
    pub readable: usize,
    pub writable: usize,
}

impl IssueSpecSummary {
    pub fn from_spec(v: &Value) -> Self {
        let mut out = IssueSpecSummary {
            urn: v.get("urn").and_then(|u| u.as_str()).unwrap_or("").to_string(),
            ..Default::default()
        };
        if let Some(services) = v.get("services").and_then(|x| x.as_array()) {
            out.services = services.len();
            for svc in services {
                if let Some(props) = svc.get("props").and_then(|x| x.as_array()) {
                    for p in props {
                        out.props += 1;
                        if p.get("readable").and_then(|x| x.as_bool()) == Some(true) {
                            out.readable += 1;
                        }
                        if p.get("writable").and_then(|x| x.as_bool()) == Some(true) {
                            out.writable += 1;
                        }
                    }
                }
            }
        }
        out
    }
}

/// 一键 Issue 诊断上下文：只接收公开 / 已脱敏字段，不包含设备名、DID、IP、账号、Cookie、Key 或真实读数。
pub struct IssueReport<'a> {
    pub app_version: &'a str,
    pub model: &'a str,
    pub firmware: &'a str,
    pub role: &'a str,
    pub online: Option<bool>,
    pub spec_error: Option<&'a str>,
    pub spec_summary: Option<&'a IssueSpecSummary>,
    pub profile: Option<&'a Profile>,
    pub adapt_error: Option<&'a str>,
    pub plugin: Option<&'a mihome_app::plugin::PluginDigest>,
    pub plugin_error: Option<&'a str>,
    /// 诊断包内相对文件名（如 `issue.md`、`profile.json`、`plugin/plugin.zip`）。
    pub attachment_names: &'a [String],
    /// 客户端是否已导出本地诊断包（点击按钮时先导出再打开浏览器）。
    pub attachments_exported: bool,
}

fn issue_line(s: &str, max_chars: usize) -> String {
    s.replace(['\r', '\n'], " ").trim().chars().take(max_chars).collect()
}

fn control_detail(c: &mihome_app::profile::Control) -> String {
    let mut s = format!(
        "`{}` {}「{}」",
        c.prop,
        match c.widget {
            mihome_app::profile::Widget::Toggle => "toggle",
            mihome_app::profile::Widget::Segmented => "segmented",
            mihome_app::profile::Widget::Stepper => "stepper",
            mihome_app::profile::Widget::Readout => "readout",
        },
        c.label
    );
    if c.primary {
        s.push_str("（主控件）");
    }
    if let Some(u) = c.unit.as_ref().filter(|u| !u.trim().is_empty()) {
        s.push('/');
        s.push_str(&friendly_unit_name(u));
    }
    match (c.min, c.max, c.step) {
        (Some(lo), Some(hi), Some(st)) => s.push_str(&format!("[{lo}..{hi}, 步进 {st}]")),
        (Some(lo), Some(hi), None) => s.push_str(&format!("[{lo}..{hi}]")),
        _ => {}
    }
    if !c.options.is_empty() {
        let opts: Vec<String> = c
            .options
            .iter()
            .take(10)
            .map(|o| format!("{}:{}", o.value, issue_line(&o.label, 16)))
            .collect();
        s.push('[');
        s.push_str(&opts.join(", "));
        if c.options.len() > 10 {
            s.push_str(&format!(", …共 {} 项", c.options.len()));
        }
        s.push(']');
    }
    s
}

fn friendly_unit_name(u: &str) -> String {
    match u.trim() {
        "celsius" => "°C",
        "fahrenheit" => "°F",
        "percentage" => "%",
        "hours" => "h",
        "minutes" => "min",
        "micrograms-per-cubic-meter" => "μg/m³",
        "milligrams-per-cubic-meter" => "mg/m³",
        "parts-per-million" => "ppm",
        "watts" => "W",
        other => other,
    }
    .to_string()
}

/// 构造完整的 Issue 诊断正文（Markdown）。
///
/// - `profile_json`：是否内嵌适配档 JSON；`None` 时仅在附件说明里提及 `profile.json`。
/// - `detailed`：是否展开逐控件清单与官方插件页面 / 属性引用 / 文案样本；false 时只保留计数。
///
/// 正文与诊断包均不含设备名、DID、局域网 IP / MAC、账号、Cookie、令牌、AI API Key 或真实读数。
pub fn build_unadapted_issue_body(
    r: &IssueReport,
    profile_json: Option<&str>,
    detailed: bool,
) -> String {
    let mut b = String::new();
    b.push_str("## 设备信息\n");
    b.push_str(&format!(
        "- 型号：{}\n",
        if r.model.trim().is_empty() { "（未知）" } else { r.model.trim() }
    ));
    b.push_str(&format!(
        "- 固件：{}\n",
        if r.firmware.trim().is_empty() { "（未知）" } else { r.firmware.trim() }
    ));
    b.push_str(&format!("- 归类：{}\n", r.role));
    b.push_str(&format!(
        "- 在线状态：{}\n",
        match r.online {
            Some(true) => "在线",
            Some(false) => "离线",
            None => "未知（演示 / 未连接）",
        }
    ));
    b.push_str(&format!("- 应用版本：mihome-gpui {}\n\n", r.app_version));

    b.push_str("## 现象与复现（请补充）\n");
    b.push_str("- 米家 App 里这台设备能做什么：\n");
    b.push_str("- 本客户端缺什么 / 哪里不对（控件缺失、读数错误、开关无效等）：\n");
    b.push_str("- 期望行为：\n");
    b.push_str("- 复现步骤：\n  1. \n  2. \n  3. \n");
    b.push_str("- 真机在线 / 演示模式：\n\n");

    b.push_str("## MIoT 规格\n");
    if let Some(e) = r.spec_error.filter(|e| !e.trim().is_empty()) {
        b.push_str(&format!("- 读取失败：{}\n", issue_line(e, 240)));
    } else if let Some(spec) = r.spec_summary {
        b.push_str("- 状态：已读取（标准 MIoT 规格）\n");
        if !spec.urn.trim().is_empty() {
            b.push_str(&format!("- URN：`{}`\n", spec.urn.trim()));
        }
        b.push_str(&format!(
            "- 服务 / 属性：{} 个服务 / {} 个属性（可读 {} / 可写 {}）\n",
            spec.services, spec.props, spec.readable, spec.writable
        ));
    } else {
        b.push_str("- 状态：未读取到规格缓存\n");
    }
    if let Some(p) = r.profile.filter(|p| !p.spec_hash.is_empty()) {
        b.push_str(&format!("- 适配档规格指纹：`{}`\n\n", p.spec_hash));
    } else {
        b.push('\n');
    }

    b.push_str("## 适配档\n");
    if let Some(p) = r.profile {
        let is_ai = p.is_ai();
        let controls: usize = p.sections.iter().map(|s| s.controls.len()).sum();
        b.push_str(&format!(
            "- 来源：{}\n",
            if is_ai { "AI 适配档（未真机验证）" } else { "规则基线（确定性生成）" }
        ));
        b.push_str(&format!("- 标题：{}\n", if p.title.trim().is_empty() { "（无）" } else { p.title.trim() }));
        b.push_str(&format!("- 分区 / 控件：{} 个分区 / {} 个控件\n", p.sections.len(), controls));
        if !p.notes.is_empty() {
            let joined = p.notes.iter().take(8).cloned().collect::<Vec<_>>().join("；");
            b.push_str(&format!("- 校验提示：{}\n", issue_line(&joined, 600)));
        }
        if detailed {
            b.push_str("\n### 控件清单\n");
            for sec in &p.sections {
                b.push_str(&format!("- **{}**：", if sec.title.trim().is_empty() { "（未命名分区）" } else { sec.title.trim() }));
                if sec.controls.is_empty() {
                    b.push_str("（空）\n");
                } else {
                    let items: Vec<String> = sec.controls.iter().map(control_detail).collect();
                    b.push_str(&items.join("；"));
                    b.push('\n');
                }
            }
        } else {
            b.push_str("- 控件明细：控件较多，完整清单见诊断包 `issue.md` / `profile.json`\n");
        }
    } else {
        b.push_str("- 暂无可用适配档\n");
    }
    if let Some(e) = r.adapt_error.filter(|e| !e.trim().is_empty()) {
        b.push_str(&format!("- 最近错误：{}\n", issue_line(e, 500)));
    }
    if r.profile.is_some() {
        if let Some(json) = profile_json.filter(|j| !j.trim().is_empty()) {
            b.push_str("\n### 适配档 JSON（profile.json）\n```json\n");
            b.push_str(json.trim());
            b.push_str("\n```\n");
        } else {
            b.push_str("\n完整适配档 JSON 见附件 `profile.json` / 诊断包 `issue.md`。\n");
        }
    }
    b.push('\n');

    b.push_str("## 官方插件\n");
    if let Some(p) = r.plugin {
        b.push_str(&format!(
            "- 状态：官方插件 v{} 已下载、校验并解包（不执行插件 JS）\n",
            p.info.version
        ));
        b.push_str(&format!(
            "- plugin_id：{} · plugin_package_id：{} · sdk_version：{} · package：`{}` · project_version：{}\n",
            p.info.plugin_id,
            p.info.plugin_package_id,
            p.info.sdk_version,
            if p.package_path.trim().is_empty() { "—" } else { p.package_path.trim() },
            if p.project_version.trim().is_empty() { "—" } else { p.project_version.trim() }
        ));
        b.push_str(&format!(
            "- 官方 zip：{} 字节 · md5 `{}` · main.bundle：{} 字节\n",
            p.info.size,
            if p.info.md5sum.is_empty() { "—" } else { p.info.md5sum.as_str() },
            p.bundle_bytes
        ));
        b.push_str(&format!(
            "- 摘要提取：{} 个页面 / 组件 · {} 个属性引用 · {} 条中文文案\n",
            p.page_names.len(),
            p.prop_refs.len(),
            p.labels.len()
        ));
        if detailed {
            if !p.page_names.is_empty() {
                b.push_str(&format!("- 页面 / 组件：{}\n", p.page_names.iter().take(24).cloned().collect::<Vec<_>>().join("、")));
            }
            if !p.prop_refs.is_empty() {
                b.push_str(&format!("- 属性引用：{}\n", p.prop_refs.iter().take(60).cloned().collect::<Vec<_>>().join(", ")));
            }
            if !p.labels.is_empty() {
                b.push_str(&format!("- 中文文案样本：{}\n", p.labels.iter().take(20).cloned().collect::<Vec<_>>().join(" / ")));
            }
        }
        b.push_str("- 已下载的官方插件文件：`plugin/plugin.zip`、`plugin/project.json`、`plugin/main.bundle`、`plugin/digest.json`（随诊断包提供）\n");
    } else if let Some(e) = r.plugin_error.filter(|e| !e.trim().is_empty()) {
        b.push_str(&format!("- 获取失败：{}\n", issue_line(e, 240)));
    } else {
        b.push_str("- 未获取（本机没有下载该型号的官方插件包）\n");
    }
    b.push('\n');

    b.push_str("## 诊断包附件\n");
    if r.attachments_exported && !r.attachment_names.is_empty() {
        b.push_str("- 客户端已在本机 `issue-reports/` 导出 `issue-diagnostics.zip`，包含：\n");
        for name in r.attachment_names {
            b.push_str(&format!("  - `{name}`\n"));
        }
        b.push_str("- 请把 `issue-diagnostics.zip` 拖入本 Issue 的附件区域后再提交（GitHub 不支持通过链接自动附加文件）。\n");
    } else if !r.attachment_names.is_empty() {
        b.push_str(&format!(
            "- 计划打包的附件（若本地导出失败则可能缺失）：{}\n",
            r.attachment_names.iter().map(|n| format!("`{n}`")).collect::<Vec<_>>().join("、")
        ));
    } else {
        b.push_str("- 本次没有可附加的 profile / 规格缓存 / 插件文件。\n");
    }
    b.push('\n');

    b.push_str("## 隐私\n");
    b.push_str("本模板与诊断包只包含型号 / 固件 / 规格摘要 / 适配档 JSON / 官方插件包及摘要 / 官方缓存规格（公开数据），不含设备名、DID、MAC、局域网 IP、账号、Cookie、令牌、AI API Key、接口地址或真实读数。请勿在 issue 或回复中粘贴 session.json、passToken、抓包 Cookie、AI Key 或未脱敏截图。请先确认附件内容再上传。\n");
    b
}

/// 由型号与正文生成 GitHub 新建 Issue 链接（标题 / 正文 / 标签「设备适配」均 URL 编码）。
/// 精简版 Issue 正文：只放最关键信息 + 指向剪贴板 / 附件,用于预填 URL(短,浏览器可靠打开)。
/// 完整正文(含 profile JSON / 控件清单 / 插件明细)在诊断包的 issue.md,并已复制到剪贴板。
pub fn build_issue_body_compact(r: &IssueReport) -> String {
    let mut b = String::new();
    b.push_str("## 设备\n");
    b.push_str(&format!(
        "- 型号:{} · 固件:{} · 在线:{} · 应用 mihome-gpui {}\n",
        if r.model.trim().is_empty() { "未知" } else { r.model.trim() },
        if r.firmware.trim().is_empty() { "未知" } else { r.firmware.trim() },
        match r.online { Some(true) => "是", Some(false) => "否", None => "?" },
        r.app_version
    ));
    if let Some(spec) = r.spec_summary {
        b.push_str(&format!(
            "- 规格:{} 服务 / {} 属性(可写 {})\n",
            spec.services, spec.props, spec.writable
        ));
    }
    if let Some(p) = r.profile {
        let controls: usize = p.sections.iter().map(|s| s.controls.len()).sum();
        b.push_str(&format!(
            "- 适配档:{} · {} 分区 / {} 控件\n",
            if p.is_ai() { "AI" } else { "规则" },
            p.sections.len(),
            controls
        ));
    } else {
        b.push_str("- 适配档:无\n");
    }
    if let Some(e) = r.adapt_error.or(r.spec_error).filter(|e| !e.trim().is_empty()) {
        b.push_str(&format!("- 错误:{}\n", issue_line(e, 120)));
    }
    if let Some(pl) = r.plugin {
        b.push_str(&format!("- 官方插件:v{} 已缓存\n", pl.info.version));
    }
    b.push_str("\n## 现象\n(请补充:米家 App 能做什么、这里缺什么 / 错什么、期望功能)\n\n");
    b.push_str("> 完整诊断正文(含 profile JSON / 控件清单 / 插件明细)已复制到剪贴板,请直接粘贴到此处;诊断包 issue-diagnostics.zip 请拖入附件区。\n");
    b
}

/// 预填链接的正文长度软上限（percent-encoding 之后的字符数）。超过后逐级降级到更短模板；
/// 完整正文始终写入诊断包 `issue.md` 并复制到剪贴板，不受此限制。
pub const ISSUE_URL_SOFT_LIMIT: usize = 7600;

/// 一键 Issue 的预填正文（浏览器 URL 用）：完整模板——设备信息 / 现象与复现 / MIoT 规格 /
/// 适配档与逐控件清单 / 官方插件信息与摘要样本 / 附件清单 / 隐私声明。与 `issue.md` 的完整
/// 正文相比，去掉内嵌 JSON（JSON 在附件 `profile.json` 与剪贴板里）并精简措辞以适配 URL 长度。
pub fn build_issue_body_prefilled(r: &IssueReport) -> String {
    let mut b = String::new();
    b.push_str("## 设备信息\n");
    b.push_str(&format!(
        "- 型号：{}\n",
        if r.model.trim().is_empty() { "（未知）" } else { r.model.trim() }
    ));
    b.push_str(&format!(
        "- 固件：{}\n",
        if r.firmware.trim().is_empty() { "（未知）" } else { r.firmware.trim() }
    ));
    b.push_str(&format!("- 归类：{}\n", r.role));
    b.push_str(&format!(
        "- 在线状态：{}\n",
        match r.online {
            Some(true) => "在线",
            Some(false) => "离线",
            None => "未知（演示 / 未连接）",
        }
    ));
    b.push_str(&format!("- 应用版本：mihome-gpui {}\n\n", r.app_version));

    b.push_str("## 现象与复现（请补充）\n");
    b.push_str("- 米家 App 能做什么 / 这里缺什么或错什么：\n");
    b.push_str("- 期望行为与复现步骤：\n");
    b.push_str("- 真机在线还是演示模式：\n\n");

    b.push_str("## MIoT 规格\n");
    if let Some(e) = r.spec_error.filter(|e| !e.trim().is_empty()) {
        b.push_str(&format!("- 读取失败：{}\n", issue_line(e, 200)));
    } else if let Some(spec) = r.spec_summary {
        b.push_str("- 状态：已读取（标准 MIoT 规格）\n");
        if !spec.urn.trim().is_empty() {
            b.push_str(&format!("- URN：`{}`\n", spec.urn.trim()));
        }
        b.push_str(&format!(
            "- 服务 / 属性：{} 个服务 / {} 个属性（可读 {} / 可写 {}）\n",
            spec.services, spec.props, spec.readable, spec.writable
        ));
    } else {
        b.push_str("- 状态：未读取到规格缓存\n");
    }
    if let Some(p) = r.profile.filter(|p| !p.spec_hash.is_empty()) {
        b.push_str(&format!("- 规格指纹：`{}`\n", p.spec_hash));
    }
    b.push('\n');

    b.push_str("## 适配档\n");
    if let Some(p) = r.profile {
        let controls: usize = p.sections.iter().map(|s| s.controls.len()).sum();
        b.push_str(&format!(
            "- 来源：{}\n",
            if p.is_ai() { "AI 适配档（未真机验证）" } else { "规则基线（确定性生成）" }
        ));
        b.push_str(&format!(
            "- 标题：{}\n",
            if p.title.trim().is_empty() { "（无）" } else { p.title.trim() }
        ));
        b.push_str(&format!(
            "- 分区 / 控件：{} 个分区 / {} 个控件\n",
            p.sections.len(),
            controls
        ));
        if !p.notes.is_empty() {
            let joined = p.notes.iter().take(8).cloned().collect::<Vec<_>>().join("；");
            b.push_str(&format!("- 校验提示：{}\n", issue_line(&joined, 500)));
        }
        b.push_str("\n### 控件清单\n");
        for sec in &p.sections {
            b.push_str(&format!(
                "- **{}**：",
                if sec.title.trim().is_empty() { "（未命名分区）" } else { sec.title.trim() }
            ));
            if sec.controls.is_empty() {
                b.push_str("（空）\n");
            } else {
                let items: Vec<String> = sec.controls.iter().map(control_detail).collect();
                b.push_str(&items.join("；"));
                b.push('\n');
            }
        }
        b.push_str("- 完整适配档 JSON 见附件 `profile.json` 与诊断包 `issue.md`。\n");
    } else {
        b.push_str("- 暂无可用适配档\n");
    }
    if let Some(e) = r.adapt_error.filter(|e| !e.trim().is_empty()) {
        b.push_str(&format!("- 最近错误：{}\n", issue_line(e, 400)));
    }
    b.push('\n');

    b.push_str("## 官方插件\n");
    if let Some(p) = r.plugin {
        b.push_str(&format!(
            "- 状态：v{} 已下载、校验并解包（不执行插件 JS）\n",
            p.info.version
        ));
        b.push_str(&format!(
            "- plugin_id：{} · plugin_package_id：{} · sdk_version：{} · package：`{}` · project_version：{}\n",
            p.info.plugin_id,
            p.info.plugin_package_id,
            p.info.sdk_version,
            if p.package_path.trim().is_empty() { "—" } else { p.package_path.trim() },
            if p.project_version.trim().is_empty() { "—" } else { p.project_version.trim() }
        ));
        b.push_str(&format!(
            "- 官方 zip：{} 字节 · md5 `{}` · main.bundle：{} 字节\n",
            p.info.size,
            if p.info.md5sum.is_empty() { "—" } else { p.info.md5sum.as_str() },
            p.bundle_bytes
        ));
        b.push_str(&format!(
            "- 摘要提取：{} 个页面 / 组件 · {} 个属性引用 · {} 条中文文案\n",
            p.page_names.len(),
            p.prop_refs.len(),
            p.labels.len()
        ));
        if !p.page_names.is_empty() {
            b.push_str(&format!(
                "- 页面 / 组件（前 {}）：{}\n",
                p.page_names.len().min(12),
                p.page_names.iter().take(12).cloned().collect::<Vec<_>>().join("、")
            ));
        }
        if !p.prop_refs.is_empty() {
            b.push_str(&format!(
                "- 属性引用（前 {}）：{}\n",
                p.prop_refs.len().min(30),
                p.prop_refs.iter().take(30).cloned().collect::<Vec<_>>().join(", ")
            ));
        }
        if !p.labels.is_empty() {
            b.push_str(&format!(
                "- 中文文案样本：{}\n",
                p.labels.iter().take(12).cloned().collect::<Vec<_>>().join(" / ")
            ));
        }
        b.push_str("- 原始文件随诊断包提供：`plugin/plugin.zip`、`plugin/project.json`、`plugin/main.bundle`、`plugin/digest.json`\n");
    } else if let Some(e) = r.plugin_error.filter(|e| !e.trim().is_empty()) {
        b.push_str(&format!("- 获取失败：{}\n", issue_line(e, 200)));
    } else {
        b.push_str("- 未获取（本机没有下载该型号的官方插件包）\n");
    }
    b.push('\n');

    b.push_str("## 诊断包附件\n");
    if r.attachments_exported && !r.attachment_names.is_empty() {
        b.push_str(&format!(
            "- 已在本机导出 `issue-diagnostics.zip`：{}\n",
            r.attachment_names.iter().map(|n| format!("`{n}`")).collect::<Vec<_>>().join("、")
        ));
        b.push_str("- 请把 `issue-diagnostics.zip` 拖入本 Issue 的附件区域后再提交（GitHub 不支持通过链接自动附加文件）。\n");
    } else if !r.attachment_names.is_empty() {
        b.push_str(&format!(
            "- 计划打包的附件：{}\n",
            r.attachment_names.iter().map(|n| format!("`{n}`")).collect::<Vec<_>>().join("、")
        ));
    } else {
        b.push_str("- 本次没有可附加的 profile / 规格缓存 / 插件文件。\n");
    }
    b.push('\n');

    b.push_str("## 隐私\n");
    b.push_str("仅含公开规格 / 适配档 / 官方插件摘要，不含设备名、DID、MAC、局域网 IP、账号、Cookie、令牌、API Key、接口地址或真实读数。请勿粘贴 session.json、passToken、抓包 Cookie、AI Key 或未脱敏截图；上传附件前请先确认内容。\n");
    b
}

/// 生成预填 Issue 链接并自动控制长度：优先完整模板（`build_issue_body_prefilled`），
/// 超过 `ISSUE_URL_SOFT_LIMIT` 时退到「仅计数 / 元数据版」（`build_unadapted_issue_body` 非详细），
/// 仍超长再退到精简版（`build_issue_body_compact`）。完整正文始终在剪贴板与 `issue.md`。
pub fn unadapted_issue_url_for_report(model: &str, r: &IssueReport) -> String {
    let detailed = build_issue_body_prefilled(r);
    let url = unadapted_issue_url_from_body(model, &detailed);
    if url.len() <= ISSUE_URL_SOFT_LIMIT {
        return url;
    }
    let brief = build_unadapted_issue_body(r, None, false);
    let url = unadapted_issue_url_from_body(model, &brief);
    if url.len() <= ISSUE_URL_SOFT_LIMIT {
        return url;
    }
    unadapted_issue_url_from_body(model, &build_issue_body_compact(r))
}

pub fn unadapted_issue_url_from_body(model: &str, body: &str) -> String {
    let title = format!(
        "[设备适配] {} 未适配或适配不完整",
        if model.trim().is_empty() { "未知型号" } else { model.trim() }
    );
    format!(
        "https://github.com/qingkong9579/mihome-app/issues/new?title={}&body={}&labels={}",
        pct_encode(&title),
        pct_encode(body),
        pct_encode("设备适配")
    )
}

/// 兼容旧调用：只有基础字段时生成简洁模板链接。
#[allow(clippy::too_many_arguments)]
pub fn unadapted_issue_url(
    app_version: &str,
    model: &str,
    firmware: &str,
    role: &str,
    spec_status: &str,
    profile_status: &str,
    controls: usize,
    notes: &[String],
    last_error: Option<&str>,
    plugin_status: &str,
) -> String {
    let mut body = String::new();
    body.push_str("## 设备信息\n");
    body.push_str(&format!("- 型号：{}\n- 固件：{}\n- 归类：{role}\n- 应用版本：mihome-gpui {app_version}\n\n", if model.trim().is_empty() { "（未知）" } else { model.trim() }, if firmware.trim().is_empty() { "（未知）" } else { firmware.trim() }));
    body.push_str(&format!("## 适配状态\n- MIoT 规格：{spec_status}\n- 适配档：{profile_status}（{controls} 个控件）\n- 官方插件：{plugin_status}\n"));
    if !notes.is_empty() {
        body.push_str(&format!("- 校验提示：{}\n", issue_line(&notes.iter().take(6).cloned().collect::<Vec<_>>().join("；"), 500)));
    }
    if let Some(e) = last_error.filter(|e| !e.trim().is_empty()) {
        body.push_str(&format!("- 最近错误：{}\n", issue_line(e, 500)));
    }
    body.push_str("\n请补充设备现象与期望功能。\n");
    unadapted_issue_url_from_body(model, &body)
}

#[cfg(windows)]
fn allow_foreground() {
    #[link(name = "user32")]
    extern "system" {
        fn AllowSetForegroundWindow(dw_process_id: u32) -> i32;
    }
    const ASFW_ANY: u32 = u32::MAX; // (DWORD)-1：允许任意进程接下来置前
    unsafe { AllowSetForegroundWindow(ASFW_ANY) };
}

/// 用系统 shell 打开目标（URL → 默认浏览器；文件夹 → 资源管理器）。
///
/// 对齐 Argus `shell::open_url`：STA + 禁用 OLE DDE 初始化 COM → `AllowSetForegroundWindow(ASFW_ANY)`
/// → `ShellExecuteExW`（verb=`open`，`SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI`）。
///
/// 为什么必须带 `SEE_MASK_NOASYNC`：调用方是刚 spawn 出来、没有消息循环、打开完就退出的短命线程。
/// MSDN 要求这种线程必须指定 NOASYNC，让 ShellExecuteExW 在返回前自己把 DDE 会话走完；不带的话
/// 线程退出时 DDE 可能还没完成，表现为返回 TRUE 但浏览器没开标签（文档原话：Failure to complete
/// the conversation can result in an unsuccessful launch of the document）。
/// 返回 (是否成功, 错误码)。
#[cfg(windows)]
fn shell_execute_open(target: &str) -> (bool, i32) {
    use std::os::windows::ffi::OsStrExt;
    #[repr(C)]
    struct SeInfo {
        cb_size: u32,
        f_mask: u32,
        hwnd: *mut std::ffi::c_void,
        lp_verb: *const u16,
        lp_file: *const u16,
        lp_parameters: *const u16,
        lp_directory: *const u16,
        n_show: i32,
        h_inst_app: *mut std::ffi::c_void,
        lp_idlist: *mut std::ffi::c_void,
        lp_class: *const u16,
        hkey_class: *mut std::ffi::c_void,
        dw_hot_key: u32,
        h_icon: *mut std::ffi::c_void,
        h_process: *mut std::ffi::c_void,
    }
    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteExW(p: *mut SeInfo) -> i32;
    }
    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(reserved: *mut std::ffi::c_void, coinit: u32) -> i32;
        fn CoUninitialize();
    }
    #[link(name = "user32")]
    extern "system" {
        fn AllowSetForegroundWindow(dw_process_id: u32) -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetLastError() -> u32;
    }
    let wide = |s: &str| -> Vec<u16> {
        std::ffi::OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    };
    // COINIT_APARTMENTTHREADED(0x2) | COINIT_DISABLE_OLE1DDE(0x4)
    let hr = unsafe { CoInitializeEx(std::ptr::null_mut(), 0x2 | 0x4) };
    // 关键：允许即将被唤起的前台窗口置前（学自 Argus）。
    unsafe { AllowSetForegroundWindow(u32::MAX) };
    let verb = wide("open");
    let file = wide(target);
    let mut info = SeInfo {
        cb_size: std::mem::size_of::<SeInfo>() as u32,
        // SEE_MASK_NOASYNC(0x100) | SEE_MASK_FLAG_NO_UI(0x400)：调用线程没有消息循环、
        // 打开完就退出，必须让 ShellExecuteExW 返回前自己把 DDE 会话走完（见上）。
        f_mask: 0x0000_0100 | 0x0000_0400,
        hwnd: std::ptr::null_mut(),
        lp_verb: verb.as_ptr(),
        lp_file: file.as_ptr(),
        lp_parameters: std::ptr::null(),
        lp_directory: std::ptr::null(),
        n_show: 1, // SW_SHOWNORMAL
        h_inst_app: std::ptr::null_mut(),
        lp_idlist: std::ptr::null_mut(),
        lp_class: std::ptr::null(),
        hkey_class: std::ptr::null_mut(),
        dw_hot_key: 0,
        h_icon: std::ptr::null_mut(),
        h_process: std::ptr::null_mut(),
    };
    let ok = unsafe { ShellExecuteExW(&mut info) };
    let err = if ok == 0 { unsafe { GetLastError() as i32 } } else { 0 };
    if hr == 0 || hr == 1 {
        unsafe { CoUninitialize() };
    }
    (ok != 0, err)
}

/// 诊断：返回进程所在的窗口站名 + 是否能访问交互桌面。用于判断"打不开浏览器/资源管理器"
/// 到底是代码问题还是进程被启动在非交互窗口站（agent 沙箱 / 服务上下文）——后者里
/// ShellExecute 会返回成功但窗口永远到不了用户桌面。
#[cfg(windows)]
pub fn desktop_probe() -> String {
    use std::ffi::c_void;
    #[link(name = "user32")]
    extern "system" {
        fn GetProcessWindowStation() -> *mut c_void;
        fn GetUserObjectInformationW(h: *mut c_void, idx: u32, pv: *mut u16, n: u32, len: *mut u32) -> i32;
        fn GetShellWindow() -> *mut c_void;
        fn EnumWindows(cb: extern "system" fn(*mut c_void, *mut c_void) -> i32, lparam: *mut c_void) -> i32;
        fn IsWindowVisible(h: *mut c_void) -> i32;
    }
    extern "system" fn count_vis(_h: *mut c_void, l: *mut c_void) -> i32 {
        unsafe {
            if IsWindowVisible(_h) != 0 {
                *(l as *mut u32) += 1;
            }
        }
        1
    }
    // UOI_NAME = 2
    let hsta = unsafe { GetProcessWindowStation() };
    let mut buf = [0u16; 260];
    let mut need: u32 = 0;
    let mut sta_name = String::from("?");
    if !hsta.is_null()
        && unsafe {
            GetUserObjectInformationW(hsta, 2, buf.as_mut_ptr(), (buf.len() * 2) as u32, &mut need)
        } != 0
    {
        let end = buf.iter().position(|&c| c == 0).unwrap_or(0);
        sta_name = String::from_utf16_lossy(&buf[..end]);
    }
    let shell = !unsafe { GetShellWindow() }.is_null();
    let mut vis: u32 = 0;
    unsafe { EnumWindows(count_vis, &mut vis as *mut u32 as *mut c_void) };
    format!("windowstation={sta_name} shell_window={shell} visible_top_windows={vis}")
}

#[cfg(not(windows))]
pub fn desktop_probe() -> String {
    "non-windows".into()
}

#[cfg(windows)]
fn shell_open_folder(folder: &str) -> (bool, i32) {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "shell32")]
    extern "system" {
        fn SHParseDisplayName(
            name: *const u16,
            bind_ctx: *mut std::ffi::c_void,
            pidl: *mut *mut std::ffi::c_void,
            reserved: u32,
            attrs_out: *mut u32,
        ) -> i32;
        fn SHOpenFolderAndSelectItems(
            folder: *const std::ffi::c_void,
            cidl: u32,
            items: *const *const std::ffi::c_void,
            flags: u32,
        ) -> i32;
        fn ILFree(pidl: *mut std::ffi::c_void);
    }
    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(reserved: *mut std::ffi::c_void, coinit: u32) -> i32;
        fn CoUninitialize();
    }
    let wide = |s: &str| -> Vec<u16> {
        std::ffi::OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    };
    let hr = unsafe { CoInitializeEx(std::ptr::null_mut(), 0x2 | 0x4) };
    let w = wide(folder);
    let mut pidl: *mut std::ffi::c_void = std::ptr::null_mut();
    let parsed =
        unsafe { SHParseDisplayName(w.as_ptr(), std::ptr::null_mut(), &mut pidl, 0, std::ptr::null_mut()) };
    let (opened, code) = if parsed >= 0 && !pidl.is_null() {
        allow_foreground();
        // cidl=0：打开该文件夹本身（不选中子项），最稳妥。
        let r = unsafe { SHOpenFolderAndSelectItems(pidl, 0, std::ptr::null(), 0) };
        (r >= 0, r)
    } else {
        (false, parsed)
    };
    if !pidl.is_null() {
        unsafe { ILFree(pidl) };
    }
    if hr == 0 || hr == 1 {
        unsafe { CoUninitialize() };
    }
    (opened, code)
}

pub fn launch_browser_url(url: &str) -> (bool, i32) {
    if !(url.starts_with("https://github.com/") || url.starts_with("http://127.0.0.1:")) {
        return (false, -1);
    }
    #[cfg(windows)]
    {
        // 与 Argus 相同：只走 ShellExecuteExW（带 NOASYNC，把 URL 交给已运行的浏览器开标签）。
        // 不直接 spawn 浏览器 exe；AllowSetForegroundWindow(ASFW_ANY) 已在 shell_execute_open 里调过。
        shell_execute_open(url)
    }
    #[cfg(not(windows))]
    {
        #[cfg(target_os = "macos")]
        let opener = "open";
        #[cfg(not(target_os = "macos"))]
        let opener = "xdg-open";
        (std::process::Command::new(opener).arg(url).spawn().is_ok(), 0)
    }
}

/// 与 Argus `reveal::explorer_select` 一致：`explorer.exe /select,"<path>"`。
/// 用 raw CreateProcessW（bInheritHandles=false、CREATE_NO_WINDOW、工作目录 System32），
/// 不把本进程的可继承句柄（例如 dev 脚本的 stdout 管道）带给 explorer 子进程。
#[cfg(windows)]
fn explorer_select(path: &str) -> (bool, i32) {
    use std::ffi::c_void;
    #[repr(C)]
    struct StartupInfoW {
        cb: u32,
        lp_reserved: *mut u16,
        lp_desktop: *mut u16,
        lp_title: *mut u16,
        dw_x: u32,
        dw_y: u32,
        dw_x_size: u32,
        dw_y_size: u32,
        dw_x_count_chars: u32,
        dw_y_count_chars: u32,
        dw_fill_attribute: u32,
        dw_flags: u32,
        w_show_window: u16,
        cb_reserved2: u16,
        lp_reserved2: *mut u8,
        h_std_input: *mut c_void,
        h_std_output: *mut c_void,
        h_std_error: *mut c_void,
    }
    #[repr(C)]
    struct ProcessInformationW {
        h_process: *mut c_void,
        h_thread: *mut c_void,
        dw_process_id: u32,
        dw_thread_id: u32,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn CreateProcessW(
            app_name: *const u16,
            command_line: *mut u16,
            process_attrs: *mut c_void,
            thread_attrs: *mut c_void,
            inherit_handles: i32,
            creation_flags: u32,
            environment: *mut c_void,
            current_dir: *const u16,
            startup_info: *mut StartupInfoW,
            process_info: *mut ProcessInformationW,
        ) -> i32;
        fn CloseHandle(h: *mut c_void) -> i32;
        fn GetLastError() -> u32;
        fn GetSystemDirectoryW(buf: *mut u16, size: u32) -> u32;
    }
    let explorer = std::env::var("SystemRoot")
        .map(|root| format!(r"{root}\explorer.exe"))
        .unwrap_or_else(|_| r"C:\Windows\explorer.exe".into());
    // lpApplicationName 用完整路径；/select 后面的路径保留裸双引号（explorer 的解析要求）。
    let app: Vec<u16> = explorer.encode_utf16().chain(std::iter::once(0)).collect();
    let mut cmd: Vec<u16> = format!("\"{explorer}\" /select,\"{path}\"")
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut sysdir = [0u16; 520];
    let n = unsafe { GetSystemDirectoryW(sysdir.as_mut_ptr(), sysdir.len() as u32) } as usize;
    let cur_dir = if n > 0 && n < sysdir.len() { sysdir.as_ptr() } else { std::ptr::null() };
    let mut startup = StartupInfoW {
        cb: std::mem::size_of::<StartupInfoW>() as u32,
        lp_reserved: std::ptr::null_mut(),
        lp_desktop: std::ptr::null_mut(),
        lp_title: std::ptr::null_mut(),
        dw_x: 0,
        dw_y: 0,
        dw_x_size: 0,
        dw_y_size: 0,
        dw_x_count_chars: 0,
        dw_y_count_chars: 0,
        dw_fill_attribute: 0,
        dw_flags: 0,
        w_show_window: 0,
        cb_reserved2: 0,
        lp_reserved2: std::ptr::null_mut(),
        h_std_input: std::ptr::null_mut(),
        h_std_output: std::ptr::null_mut(),
        h_std_error: std::ptr::null_mut(),
    };
    let mut pi = ProcessInformationW {
        h_process: std::ptr::null_mut(),
        h_thread: std::ptr::null_mut(),
        dw_process_id: 0,
        dw_thread_id: 0,
    };
    // CREATE_NO_WINDOW = 0x0800_0000
    let ok = unsafe {
        CreateProcessW(
            app.as_ptr(),
            cmd.as_mut_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            0,
            0x0800_0000,
            std::ptr::null_mut(),
            cur_dir,
            &mut startup,
            &mut pi,
        )
    };
    if ok == 0 {
        return (false, unsafe { GetLastError() as i32 });
    }
    unsafe {
        CloseHandle(pi.h_thread);
        CloseHandle(pi.h_process);
    }
    (true, 0)
}

/// 在资源管理器中定位诊断包所在文件夹（等价 Argus 的「打开文件位置」）。
/// 默认文件夹处理器是 Explorer 时，Argus 的 `reveal::show` 直接走 `explorer.exe /select,"<path>"`；
/// 这里照做，只有它启动失败时才退回不新建进程的 shell 命名空间 API。
pub fn reveal_in_explorer(path: &str) -> (bool, i32) {
    #[cfg(windows)]
    {
        let (ok, _) = explorer_select(path);
        if ok {
            return (true, 0);
        }
        let folder = std::path::Path::new(path)
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string());
        let (a, ae) = shell_open_folder(&folder);
        if a {
            (true, ae)
        } else {
            shell_execute_open(&folder)
        }
    }
    #[cfg(not(windows))]
    {
        let folder = std::path::Path::new(path)
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string());
        #[cfg(target_os = "macos")]
        let ok = std::process::Command::new("open")
            .args(["-R", path])
            .spawn()
            .is_ok();
        #[cfg(not(target_os = "macos"))]
        let ok = std::process::Command::new("xdg-open")
            .arg(folder)
            .spawn()
            .is_ok();
        (ok, 0)
    }
}

/// 把文本写入 Windows 剪贴板（clip.exe，控制台程序可安全带 CREATE_NO_WINDOW）。
/// 用于一键 Issue：导出诊断包后复制 zip 完整路径，避免直接 spawn explorer.exe
/// 在部分受限会话里出现 0xc0000142 初始化失败弹窗。
pub fn copy_text_to_clipboard(text: &str) -> bool {
    #[cfg(windows)]
    {
        use std::io::Write;
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let Ok(mut child) = std::process::Command::new("clip.exe")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
        else {
            return false;
        };
        if let Some(mut stdin) = child.stdin.take() {
            if stdin.write_all(text.as_bytes()).is_err() {
                return false;
            }
            let _ = stdin.write_all(b"\r\n");
        }
        child.wait().map(|s| s.success()).unwrap_or(false)
    }
    #[cfg(not(windows))]
    {
        #[cfg(target_os = "macos")]
        {
            use std::io::Write;
            let Ok(mut child) = std::process::Command::new("pbcopy")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
            else {
                return false;
            };
            if let Some(mut stdin) = child.stdin.take() {
                if stdin.write_all(text.as_bytes()).is_err() {
                    return false;
                }
            }
            child.wait().map(|s| s.success()).unwrap_or(false)
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = text;
            false
        }
    }
}

/// 本地时间 HH:MM:SS（Windows 下用 GetLocalTime，避免引入额外时间库）。
pub fn hms_now() -> String {
    #[cfg(windows)]
    {
        #[repr(C)]
        struct SystemTime {
            year: u16,
            month: u16,
            day_of_week: u16,
            day: u16,
            hour: u16,
            minute: u16,
            second: u16,
            milliseconds: u16,
        }
        extern "system" {
            fn GetLocalTime(lp_system_time: *mut SystemTime);
        }
        let mut st = SystemTime {
            year: 0,
            month: 0,
            day_of_week: 0,
            day: 0,
            hour: 0,
            minute: 0,
            second: 0,
            milliseconds: 0,
        };
        unsafe {
            GetLocalTime(&mut st);
        }
        format!("{:02}:{:02}:{:02}", st.hour, st.minute, st.second)
    }
    #[cfg(not(windows))]
    {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        format!("{:02}:{:02}:{:02}", (secs / 3600) % 24, (secs / 60) % 60, secs % 60)
    }
}

/// 把云端 `updated`（Unix 秒）格式化为本地 "MM-DD HH:MM"。
pub fn fmt_local_time(secs: i64) -> String {
    #[cfg(windows)]
    {
        #[repr(C)]
        struct FileTime {
            low: u32,
            high: u32,
        }
        #[repr(C)]
        struct DateTime {
            year: u16,
            month: u16,
            day_of_week: u16,
            day: u16,
            hour: u16,
            minute: u16,
            second: u16,
            milliseconds: u16,
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn FileTimeToLocalFileTime(ft: *const FileTime, out: *mut FileTime) -> i32;
            fn FileTimeToSystemTime(ft: *const FileTime, out: *mut DateTime) -> i32;
        }
        let ticks = ((secs.max(0) as u64) + 11_644_473_600) * 10_000_000;
        let ft = FileTime {
            low: ticks as u32,
            high: (ticks >> 32) as u32,
        };
        let mut local = FileTime { low: 0, high: 0 };
        let mut st = DateTime {
            year: 0,
            month: 0,
            day_of_week: 0,
            day: 0,
            hour: 0,
            minute: 0,
            second: 0,
            milliseconds: 0,
        };
        unsafe {
            FileTimeToLocalFileTime(&ft, &mut local);
            FileTimeToSystemTime(&local, &mut st);
        }
        format!("{:02}-{:02} {:02}:{:02}", st.month, st.day, st.hour, st.minute)
    }
    #[cfg(not(windows))]
    {
        let total_min = (secs.max(0) / 60) % (24 * 60);
        format!("{:02}:{:02}", total_min / 60, total_min % 60)
    }
}

/// 千分位整数：7969 → "7,969"。
pub fn fmt_int(n: u64) -> String {
    let raw = n.to_string();
    let mut out = String::new();
    for (i, ch) in raw.chars().enumerate() {
        if i > 0 && (raw.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// 当前 Unix 秒。
pub fn unix_now() -> i64 {
    mihome_app::store::now_ms() / 1000
}

/// 把云端 `(Unix 秒, 数值)` 历史点聚合到最近 `buckets` 个固定时间格（每格 `bucket_secs` 秒，
/// 最后一格包含“现在”）。每格取格内均值；空格沿用上一个非空格的值，首个非空格之前沿用最早的值。
/// 没有任何点（或全被筛掉）时返回 `None`，调用方退回本机采样。
pub fn cloud_bucket_series(
    points: &[(i64, f32)],
    now: i64,
    buckets: usize,
    bucket_secs: i64,
) -> Option<Vec<f32>> {
    if points.is_empty() || buckets == 0 || bucket_secs <= 0 {
        return None;
    }
    let start = now - buckets as i64 * bucket_secs;
    let mut sum = vec![0.0f64; buckets];
    let mut cnt = vec![0u32; buckets];
    for (t, v) in points {
        if *t < start || !v.is_finite() {
            continue;
        }
        let idx = (((*t - start) / bucket_secs).clamp(0, buckets as i64 - 1)) as usize;
        sum[idx] += *v as f64;
        cnt[idx] += 1;
    }
    let mut out: Vec<Option<f32>> = (0..buckets)
        .map(|i| {
            if cnt[i] > 0 {
                Some((sum[i] / cnt[i] as f64) as f32)
            } else {
                None
            }
        })
        .collect();
    let first = out.iter().position(|v| v.is_some())?;
    let first_val = out[first].unwrap_or(0.0);
    for slot in out.iter_mut().take(first) {
        *slot = Some(first_val);
    }
    let mut last = first_val;
    for slot in out.iter_mut().skip(first) {
        match slot {
            Some(v) => last = *v,
            None => *slot = Some(last),
        }
    }
    Some(out.into_iter().map(|v| v.unwrap_or(0.0)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f32, b: f32) {
        assert!((a - b).abs() < 1e-3, "{a} != {b}");
    }

    #[test]
    fn demo_snapshot_matches_prototype() {
        let mut s = State::new();
        s.enter_demo();
        approx(s.station_w(), 45.6);
        approx(s.plug_w(), 47.0);
        approx(s.total_w(), 92.6);
        assert_eq!(s.live_ports(), 2);
        approx(s.port_w(0), 40.0);
        approx(s.port_w(3), 5.6);
        assert_eq!(s.scene(), Scene::Balanced);
        assert!(!s.snapshot.live);
        assert_eq!(s.band_steps(), 261);
    }

    #[test]
    fn demo_toggles_recalculate_every_total() {
        let mut s = State::new();
        s.enter_demo();
        s.demo_toggle_port(0);
        s.demo_toggle_plug();
        approx(s.station_w(), 5.6);
        approx(s.plug_w(), 0.0);
        approx(s.total_w(), 5.6);
        assert_eq!(s.live_ports(), 1);
        assert!(s.toast.as_deref().unwrap_or("").contains("插座已关闭"));
        s.demo_toggle_port(1);
        assert!(s.port_switch(1));
        assert!(!s.is_live(1));
        approx(s.station_w(), 5.6);

        // 关掉的有负载端口 / 插座重新打开必须恢复之前的输出，不能永久变 0 W。
        s.demo_toggle_port(0);
        assert!(s.port_switch(0));
        assert!(s.is_live(0));
        approx(s.port_w(0), 40.0);
        approx(s.station_w(), 45.6);
        s.demo_toggle_plug();
        assert!(s.plug_on());
        approx(s.plug_w(), 47.0);
        approx(s.total_w(), 92.6);
        assert!(s.toast.as_deref().unwrap_or("").contains("插座已打开"));
    }

    #[test]
    fn write_controls_require_online_data_and_idle() {
        let mut s = State::new();
        s.enter_demo();
        assert!(s.station_controls_enabled());
        assert!(s.plug_controls_enabled());
        assert_eq!(s.snapshot.online_text(), "设备列表 6 台在线");

        // 真实会话：数据缺失 / 离线 / 写入中一律不可写。
        s.snapshot = Snapshot::empty_live();
        assert!(!s.station_controls_enabled());
        assert!(!s.plug_controls_enabled());

        s.enter_demo();
        s.snapshot.live = true;
        assert!(s.station_controls_enabled());
        s.station_busy = true;
        assert!(!s.station_controls_enabled());
        s.station_busy = false;
        s.snapshot.station.as_mut().unwrap().online = false;
        assert!(!s.station_controls_enabled());
        s.plug_busy = true;
        assert!(!s.plug_controls_enabled());
        s.snapshot.plug = None;
        s.plug_busy = false;
        assert!(!s.plug_controls_enabled());
    }

    #[test]
    fn main_chart_cloud_requires_both_sources() {
        let mut s = State::new();
        s.snapshot = Snapshot::empty_live();
        let now = unix_now();
        // 只有插座一边有云端历史：插座自己的图可用，但主图不能把缺失的充电站
        // 用本机回退数据混进「云端历史」，所以主图云端序列为 None。
        s.snapshot.plug_cloud = vec![(now - 120, 40.0), (now - 30, 42.0)];
        assert!(s.plug_cloud_series().is_some());
        assert!(s.main_cloud_series().is_none());
        // 两边都有新鲜点后才给主图云端序列。
        s.snapshot.station_cloud = vec![(now - 120, 0.0), (now - 30, 0.0)];
        assert!(s.main_cloud_series().is_some());
        // 点全部过期后两边都视为不可用。
        s.snapshot.plug_cloud = vec![(now - 7200, 40.0), (now - 7100, 42.0)];
        assert!(s.plug_cloud_series().is_none());
        assert!(s.main_cloud_series().is_none());
    }

    #[test]
    fn demo_health_has_ninety_days_for_range_switching() {
        let snap = Snapshot::demo();
        let h = snap.health.expect("demo health");
        assert!(h.steps_series.len() >= 90);
        assert!(h.heart_series.len() >= 90);
        assert!(h.sleep_series.len() >= 90);
        assert!(h.weight_series.len() >= 90);
        // 总览右栏取尾部 7 天，应当仍与旧演示快照一致。
        let tail: Vec<f32> = h.steps_series.iter().rev().take(7).rev().map(|(_, v)| *v).collect();
        assert_eq!(tail, vec![8200.0, 9100.0, 7900.0, 6300.0, 6000.0, 7200.0, 261.0]);
        assert_eq!(h.steps_series[83].0, "三");
        assert_eq!(h.steps_series[89].0, "今天");
        assert!((h.heart_series.last().unwrap().1 - 81.0).abs() < 1e-3);
        assert!((h.sleep_series.last().unwrap().1 - 7.4).abs() < 1e-3);
        assert!((h.weight_series.last().unwrap().1 - 75.0).abs() < 1e-3);
    }

    #[test]
    fn local_datetime_formatter_is_stable() {
        let s = fmt_local_time(1_764_500_000);
        assert!(s.len() >= 10, "{s}");
        assert!(s.contains(':'));
    }

    #[test]
    fn live_empty_snapshot_is_honest() {
        let s = Snapshot::empty_live();
        assert!(s.live);
        assert!(s.station.is_none());
        assert_eq!(s.online_count(), 0);
        assert_eq!(s.online_text(), "—");
    }

    #[test]
    fn role_detection_covers_known_models() {
        assert_eq!(Role::from_device("njcuk.enstor.ap01", ""), Role::Station);
        assert_eq!(Role::from_device("yutai.plug.fsov8w", ""), Role::Plug);
        assert_eq!(Role::from_device("miwear.watch.p67tc", ""), Role::Band);
        assert_eq!(Role::from_device("njcuk.fitting.ad1204", ""), Role::Charger);
        // 手机名字里带 Ultra 不能被当成充电器。
        assert_eq!(Role::from_device("ophone.phone.online", "Xiaomi 13 Ultra"), Role::Other);
        assert_eq!(Role::from_device("whatever.model", "普通灯"), Role::Other);
    }

    #[test]
    fn scene_codes_roundtrip() {
        for sc in Scene::ALL {
            assert_eq!(Scene::from_code(sc.code()), sc);
            assert_eq!(Scene::from_label(sc.label()), sc);
        }
    }

    #[test]
    fn overview_order_prefers_dashboard_roles() {
        let mk = |name: &str, model: &str, i: usize| DeviceRecord {
            did: format!("d{i}"),
            name: name.into(),
            model: model.into(),
            online: true,
            firmware: String::new(),
            home: String::new(),
            room: String::new(),
            pd_id: String::new(),
                icon_url: String::new(),
                subclass_id: String::new(),
                image_path: None,
            local_ip: String::new(),
        };
        let devices = vec![
            mk("Xiaomi 13 Ultra", "ophone.phone.online", 0),
            mk("小米手环10 Pro", "miwear.watch.p67tc", 1),
            mk("智能插座", "yutai.plug.fsov8w", 2),
            mk("充电站", "njcuk.enstor.ap01", 3),
            mk("10 号 Ultra", "njcuk.fitting.ad1204", 4),
        ];
        assert_eq!(overview_order(&devices), vec![3, 2, 1, 4, 0]);
    }

    #[test]
    fn power_poll_due_respects_mode_interval_and_busy_flags() {
        use std::time::{Duration, Instant};
        let mut st = State::new();
        st.settings.power_refresh_secs = 5;
        let t0 = Instant::now();
        // 登录页（尚未进入真实会话）不轮询。
        assert!(!st.power_poll_due(t0));
        // 真实会话的业务页：首次立即到点，之后按间隔。
        st.page = Page::Overview;
        st.snapshot = Snapshot::empty_live();
        st.last_power_poll = None;
        assert!(st.power_poll_due(t0));
        st.last_power_poll = Some(t0);
        assert!(!st.power_poll_due(t0 + Duration::from_millis(4_900)));
        assert!(st.power_poll_due(t0 + Duration::from_secs(5)));
        // 关闭开关、手动/首次加载中、上一次轮询未结束：都不触发。
        st.settings.power_refresh_secs = 0;
        assert!(!st.power_poll_due(t0 + Duration::from_secs(10)));
        st.settings.power_refresh_secs = 5;
        st.loading = true;
        assert!(!st.power_poll_due(t0 + Duration::from_secs(10)));
        st.loading = false;
        st.power_poll_inflight = true;
        assert!(!st.power_poll_due(t0 + Duration::from_secs(10)));
        // 演示模式（live = false）不自动轮询。
        st.power_poll_inflight = false;
        st.snapshot = Snapshot::demo();
        assert!(!st.power_poll_due(t0 + Duration::from_secs(10)));
        assert_eq!(SettingsView::default().power_refresh_secs, 5);
    }

    #[test]
    fn cloud_bucket_series_aggregates_and_carries() {
        // 30 格 × 60 秒；验证：格内取均值、空格沿用上一个非空格、首格之前沿用最早值。
        let now = 1_000_000i64;
        let pts = vec![
            (now - 179, 10.0),
            (now - 150, 20.0), // 同一格 (now-180..now-120) → 均值 15
            (now - 55, 40.0),
            (now - 30, 50.0), // 最后一格 (now-60..now) → 均值 45
        ];
        assert_eq!(
            cloud_bucket_series(&pts, now, 3, 60).unwrap(),
            vec![15.0, 15.0, 45.0]
        );
        // 只有一个较晚的点：它之前的时间格沿用这个值，而不是 0。
        let late = vec![(now - 10, 30.0)];
        assert_eq!(
            cloud_bucket_series(&late, now, 3, 60).unwrap(),
            vec![30.0, 30.0, 30.0]
        );
        // 窗口之外的点被忽略；全部被忽略 / 空输入 → None（回退本机采样）。
        let stale = vec![(now - 3600, 99.0)];
        assert!(cloud_bucket_series(&stale, now, 3, 60).is_none());
        assert!(cloud_bucket_series(&[], now, 3, 60).is_none());
        // 略超“现在”的点（时钟偏差）归入最后一格。
        let ahead = vec![(now - 120, 10.0), (now + 5, 20.0)];
        assert_eq!(
            cloud_bucket_series(&ahead, now, 3, 60).unwrap(),
            vec![10.0, 10.0, 20.0]
        );
    }

    #[test]
    fn usb_a_standby_does_not_count_as_outputting() {
        // 与 station.rs 的 decode_port 输出一致的 port JSON：status=1 但 0 A 的口 on=false。
        let standby = StationPort {
            index: 3,
            name: "USB-A".into(),
            switch_on: true,
            live: false,
            watt: 0.0,
            volt: None,
            amp: None,
            proto: String::new(),
        };
        let live = StationPort {
            index: 0,
            name: "C1".into(),
            switch_on: true,
            live: true,
            watt: 40.0,
            volt: Some(20.0),
            amp: Some(2.0),
            proto: "PD".into(),
        };
        let st = StationData {
            did: "d".into(),
            name: "充电站".into(),
            model: "njcuk.enstor.ap01".into(),
            firmware: String::new(),
            online: true,
            total_power: 40.0,
            scene: Scene::Balanced,
            ports: vec![live.clone(), standby.clone()],
            screen: ScreenSettings::default(),
            screen_note: String::new(),
            updated: None,
        };
        assert_eq!(st.live_ports(), 1, "只有真正有电流的 C1 计入输出口");
        assert_eq!(st.switch_count(), 2, "USB-A 开关仍为开，只是空载");
        assert_eq!(standby.metric_text(), "— V · — A");
    }

    #[test]
    fn screen_slideshow_requires_at_least_two_interfaces() {
        // 官方插件 toggleParam：已选 > 2 才允许取消；未选中的随时可加。
        let two = ScreenSettings { saver_time: 1, saver_mode: 3, saver_param: 1 | 2, ..Default::default() };
        assert_eq!(two.slideshow_count(), 2);
        assert_eq!(two.toggled_slideshow_param(4), Some(1 | 2 | 4), "两选时可以加选天气");
        assert_eq!(two.toggled_slideshow_param(1), None, "只剩两个时不能取消");
        assert_eq!(two.toggled_slideshow_param(2), None);
        let three = ScreenSettings { saver_param: 1 | 2 | 8, ..two.clone() };
        assert_eq!(three.toggled_slideshow_param(2), Some(1 | 8), "三个时可以取消一个");
        assert_eq!(three.toggled_slideshow_param(16), Some(1 | 2 | 8 | 16));
        // 位掩码只看低 5 位：高位脏数据不会凭空多出已选个数
        let dirty = ScreenSettings { saver_param: 1 | 2 | 0x80, ..two.clone() };
        assert_eq!(dirty.slideshow_count(), 2);
        assert_eq!(dirty.toggled_slideshow_param(1), None);
        // 屏幕保护关闭 / 非轮播模式时不出现轮播子项
        assert!(!ScreenSettings { saver_time: 0, saver_mode: 3, ..two.clone() }.slideshow());
        assert!(!ScreenSettings { saver_time: 1, saver_mode: 1, ..two.clone() }.slideshow());
        assert!(two.slideshow());
    }

    #[test]
    fn screen_summary_uses_official_wording() {
        let sc = ScreenSettings {
            backlight: 60,
            screen_off: 2,
            saver_time: 0,
            saver_mode: 2,
            saver_param: 2,
            saver_interval: 2,
            power_theme: 1,
            beep: true,
        };
        assert_eq!(sc.summary(), "屏幕 亮度 60% · 无操作 10 分钟熄屏 · 屏幕保护 关");
        let saver = ScreenSettings {
            screen_off: 0,
            saver_time: 3,
            saver_mode: 1,
            ..sc.clone()
        };
        assert_eq!(saver.summary(), "屏幕 亮度 60% · 常亮 · 屏幕保护 30 分钟 · 功率动画");
        let slide = ScreenSettings { saver_mode: 3, saver_interval: 5, ..saver.clone() };
        assert_eq!(slide.summary(), "屏幕 亮度 60% · 常亮 · 屏幕保护 30 分钟 · 屏幕轮播 1 分钟");
        // 空默认值（测试构造用）：不会显示“亮度 0%”这种假读数
        assert_eq!(ScreenSettings::default().summary(), "屏幕 常亮 · 屏幕保护 关");
    }

    #[test]
    fn generic_ui_resets_on_new_device_and_gates_writes() {
        let mut g = GenericUi::default();
        g.begin_load("did-1", "m1", "客厅空调", "1.0");
        assert!(g.loading);
        assert_eq!(g.did, "did-1");
        assert!(g.profile.is_none());
        g.loading = false;
        g.values_loaded = true;
        g.values.insert("2.1".into(), serde_json::json!(true));
        g.values.insert("2.4".into(), serde_json::json!(26));
        g.values.insert("4.1".into(), serde_json::json!(24.5));
        assert_eq!(g.bool_value("2.1"), Some(true));
        assert_eq!(g.number_value("2.4"), Some(26.0));
        // 缺失属性就是未知：不是 0 / false
        assert_eq!(g.bool_value("9.9"), None);
        assert_eq!(g.number_value("9.9"), None);
        assert!(g.writable_now(true));
        assert!(!g.writable_now(false));
        g.write_busy = true;
        assert!(!g.writable_now(true));
        g.write_busy = false;
        g.generating = true;
        assert!(!g.writable_now(true));
        g.generating = false;
        g.loading = true;
        assert!(!g.writable_now(true));
        g.loading = false;
        g.values_loaded = false;
        assert!(!g.writable_now(true));
        g.values_loaded = true;
        // 重载同一设备：保留旧读数用于显示，但在新值到达前禁用写入
        g.begin_load("did-1", "m1", "客厅空调", "1.0");
        assert!(g.loading);
        assert!(!g.values_loaded);
        assert!(g.values.contains_key("2.1"));
        assert!(!g.writable_now(true));
        // 换设备：全部清空
        g.begin_load("did-2", "m2", "卧室灯", "2.0");
        assert_eq!(g.did, "did-2");
        assert!(g.values.is_empty());
        assert!(g.profile.is_none());
        assert!(g.loading);
    }

    #[test]
    fn camera_role_demo_device_and_ui_state() {
        assert_eq!(Role::from_device("chuangmi.camera.ipc019", "客厅摄像头"), Role::Camera);
        assert_eq!(Role::from_device("xiaomi.wifispeaker.x10a", "家庭屏"), Role::Camera);
        assert_eq!(Role::from_device("mxiang.camera.mwc10", "室内机"), Role::Other);
        assert_eq!(Role::from_device("linp.doorbell.g04", "门铃"), Role::Other);

        let mut s = State::new();
        s.enter_demo();
        assert_eq!(s.snapshot.devices.len(), 6);
        let cams: Vec<&DeviceRecord> = s
            .snapshot
            .devices
            .iter()
            .filter(|d| d.role() == Role::Camera)
            .collect();
        assert_eq!(cams.len(), 1);
        assert_eq!(cams[0].did, "demo-camera");
        assert!(!s.camera.is_active());

        let mut c = CameraUi::default();
        c.select("cam1", "m", "客厅", "192.168.1.5");
        assert!(!c.is_active());
        c.begin_start();
        assert!(c.starting && c.is_active());
        c.frame_path = Some("frame.jpg".into());
        c.frame_seq = 3;
        c.frame_at = Some(1);
        c.warn = Some("warn".into());
        c.web_url = Some("http://127.0.0.1:1/stream.html?src=x".into());
        c.api_port = Some(1);
        c.reset_runtime();
        assert!(!c.is_active());
        assert_eq!(c.did, "cam1");
        assert!(c.frame_path.is_none() && c.web_url.is_none() && c.frame_at.is_none());
        // 同设备更新元信息保留运行态；换设备清空
        c.begin_start();
        c.select("cam1", "m2", "客厅2", "192.168.1.6");
        assert!(c.starting);
        assert_eq!(c.model, "m2");
        c.select("cam2", "m3", "卧室", "192.168.1.7");
        assert!(!c.starting && !c.is_active());
        assert_eq!(c.did, "cam2");
    }

    #[test]
    fn ai_provider_presets_only_describe_types_and_filter_by_keywords() {
        // 一个服务商一条预设，不再包含任何模型名；模型由「获取可用模型」动态拉取。
        assert_eq!(AI_PROVIDER_PRESETS.len(), 10);
        let names: Vec<&str> = AI_PROVIDER_PRESETS.iter().map(|p| p.provider).collect();
        for want in ["Magpie", "DeepSeek", "OpenAI", "Ollama", "通义千问", "智谱 GLM", "Kimi", "硅基流动", "OpenRouter", "Gemini"] {
            assert!(names.contains(&want), "missing provider {want}: {names:?}");
        }
        let magpie = AI_PROVIDER_PRESETS.iter().find(|p| p.provider == "Magpie").unwrap();
        assert_eq!(magpie.base_url, "http://127.0.0.1:3425/v1");
        assert_eq!(magpie.suggested_key, "magpie");
        assert_eq!(MAGPIE_API_KEY, "magpie");

        let filter = |q: &str| -> Vec<&'static str> {
            AI_PROVIDER_PRESETS
                .iter()
                .filter(|p| preset_matches(&format!("{} {} {} {}", p.provider, p.base_url, p.note, "provider type preset"), q))
                .map(|p| p.provider)
                .collect()
        };
        assert_eq!(filter("magpie"), vec!["Magpie"]);
        assert_eq!(filter("127.0.0.1 3425"), vec!["Magpie"]);
        assert_eq!(filter("ollama"), vec!["Ollama"]);
        assert_eq!(filter("deepseek"), vec!["DeepSeek"]);
        assert!(filter("qwen 7b").is_empty(), "model names must not live in provider presets");
        assert!(filter("no-such-provider-xyz").is_empty());

        // 拉取回来的模型列表可多关键词筛选（Magpie 的 id / 名称 / owned_by）
        let hay = "magpie 本地网关 127.0.0.1:3425 magpie auto/deepseek-v4.1-flash DeepSeek V4.1 Flash opencode-go";
        assert!(preset_matches(hay, "magpie"));
        assert!(preset_matches(hay, "magpie deepseek"));
        assert!(preset_matches(hay, "127.0.0.1 v4.1"));
        assert!(!preset_matches(hay, "claude"));
    }

    #[test]
    fn available_models_url_and_parse_dedupe_and_reject_bad_shape() {
        assert_eq!(available_models_url("http://127.0.0.1:3425/v1/").unwrap(), "http://127.0.0.1:3425/v1/models");
        assert_eq!(available_models_url(" http://localhost:11434/v1 ").unwrap(), "http://localhost:11434/v1/models");
        assert_eq!(available_models_url("https://api.deepseek.com/v1").unwrap(), "https://api.deepseek.com/v1/models");
        assert!(available_models_url("").unwrap_err().contains("接口地址"));
        assert!(available_models_url("file:///etc/passwd").is_err());
        assert!(available_models_url("ftp://example.com/v1").is_err());

        let v = serde_json::json!({"data": [
            {"id": "auto/deepseek-v4.1-flash", "display_name": "DeepSeek V4.1 Flash", "owned_by": "opencode-go"},
            {"id": "deepseek-chat", "object": "model", "owned_by": "deepseek"},
            {"id": "auto/deepseek-v4.1-flash", "display_name": "duplicate should be ignored"},
            {"id": "   "},
            {"name": "missing id"},
            {"id": "llama3.1:8b"}
        ]});
        let models = parse_available_models(&v).unwrap();
        assert_eq!(models.len(), 3);
        assert_eq!(models[0].id, "auto/deepseek-v4.1-flash");
        assert_eq!(models[0].name, "DeepSeek V4.1 Flash");
        assert_eq!(models[0].provider, "opencode-go");
        assert_eq!(models[1].id, "deepseek-chat");
        assert_eq!(models[1].name, "deepseek-chat");
        assert_eq!(models[2].name, "llama3.1:8b");
        assert!(models[2].provider.is_empty());
        assert!(parse_available_models(&serde_json::json!({"error": "x"})).is_err());
        assert!(parse_available_models(&serde_json::json!({"data": []})).unwrap().is_empty());
    }

    #[test]
    fn unadapted_issue_url_is_prefilled_encoded_and_redacted() {
        let notes = vec!["忽略规格中不存在的属性「9.9」".to_string()];
        let url = unadapted_issue_url(
            "0.4.0",
            "xiaomi.aircondition.mt6",
            "3.1.2",
            "其他设备（通用设备页）",
            "已读取（标准 MIoT 规格）",
            "规则基线",
            8,
            &notes,
            Some("AI 返回的适配档无效"),
            "未获取",
        );
        assert!(url.starts_with("https://github.com/qingkong9579/mihome-app/issues/new?title="));
        assert!(url.contains("xiaomi.aircondition.mt6"));
        assert!(url.contains("3.1.2"));
        assert!(url.contains("labels=%E8%AE%BE%E5%A4%87%E9%80%82%E9%85%8D"));
        // 标题前缀 [设备适配] 被百分号编码
        assert!(url.contains("%5B%E8%AE%BE%E5%A4%87%E9%80%82%E9%85%8D%5D"));
        assert!(url.len() < 8192, "url too long: {}", url.len());
        // 模板只用调用方给的型号 / 固件 / 状态，从未接收 DID、设备名、IP、令牌或读数
        // 隐私提示文案里会出现「passToken / Cookie」字样，但不应出现任何凭据键值对或 DID / IP
        assert!(!url.contains("passToken%3D"));
        assert!(!url.contains("serviceToken%3D"));
        assert!(!url.contains("did%3D"));
        assert!(!url.contains("localip"));
        assert!(!url.contains("192.168."));
        assert!(launch_browser_url("file:///C:/Windows/notepad.exe").0 == false);
        assert!(launch_browser_url("http://example.com/").0 == false);
    }

    #[test]
    fn issue_spec_summary_counts_services_props_and_permissions() {
        let spec = serde_json::json!({
            "urn": "urn:miot-spec-v2:device:air-purifier:0000A007:zhimi-mb3:3",
            "services": [
                {"siid": 2, "props": [
                    {"siid": 2, "piid": 1, "readable": true, "writable": true},
                    {"siid": 2, "piid": 2, "readable": true, "writable": false}
                ]},
                {"siid": 3, "props": [
                    {"siid": 3, "piid": 6, "readable": true, "writable": false}
                ]}
            ]
        });
        let s = IssueSpecSummary::from_spec(&spec);
        assert_eq!(s.services, 2);
        assert_eq!(s.props, 3);
        assert_eq!(s.readable, 3);
        assert_eq!(s.writable, 1);
        assert!(s.urn.contains("air-purifier"));
    }

    #[test]
    fn rich_issue_body_includes_profile_json_plugin_files_spec_and_attachments() {
        let profile: Profile = serde_json::from_value(serde_json::json!({
            "version": 1, "model": "zhimi.airpurifier.mb3", "firmware": "2.1.8",
            "spec_hash": "fb5d1afc9a9f0b56", "source": "ai", "title": "空气净化器",
            "sections": [{"title": "常用控制", "controls": [
                {"prop": "2.2", "widget": "toggle", "label": "开关", "primary": true},
                {"prop": "2.5", "widget": "segmented", "label": "模式", "primary": true,
                 "options": [{"value": 0, "label": "自动"}, {"value": 1, "label": "睡眠"}]},
                {"prop": "4.5", "widget": "readout", "label": "已用时长", "unit": "hours", "decimals": 0}
            ]}],
            "notes": ["演示校验提示"]
        }))
        .unwrap();
        let plugin = mihome_app::plugin::PluginDigest {
            model: "zhimi.airpurifier.mb3".into(),
            info: mihome_app::plugin::PluginInfo {
                model: "zhimi.airpurifier.mb3".into(),
                plugin_id: 1034781,
                version: 69,
                plugin_package_id: 1070777,
                sdk_version: 10117,
                size: 5115875,
                md5sum: "4b176ce51f692a503349db409997f2b2".into(),
                download_url: "https://cdn.example/secret-token-download?signature=should-not-appear".into(),
                change_log: "优化体验".into(),
                create_time: 0,
            },
            package_path: "com.cuktech.ap01".into(),
            project_version: "1.1.16".into(),
            bundle_bytes: 1740763,
            zip_file: "plugins/zhimi/v69/plugin.zip".into(),
            bundle_file: "plugins/zhimi/v69/main.bundle".into(),
            page_names: vec!["ScreenSettingPage".into(), "NightModePage".into()],
            prop_refs: vec!["3.1".into(), "3.2".into()],
            labels: vec!["熄屏时间".into(), "亮度".into()],
            fetched_at: 0,
        };
        let spec = IssueSpecSummary {
            urn: "urn:miot-spec-v2:device:air-purifier:0000A007:zhimi-mb3:3".into(),
            services: 14,
            props: 57,
            readable: 55,
            writable: 18,
        };
        let attachments: Vec<String> = vec![
            "issue.md".into(), "profile.json".into(), "spec.json".into(),
            "plugin/plugin.zip".into(), "plugin/project.json".into(),
            "plugin/main.bundle".into(), "plugin/digest.json".into(),
        ];
        let report = IssueReport {
            app_version: "0.4.0",
            model: "zhimi.airpurifier.mb3",
            firmware: "2.1.8",
            role: "其他设备（通用设备页）",
            online: Some(true),
            spec_error: None,
            spec_summary: Some(&spec),
            profile: Some(&profile),
            adapt_error: None,
            plugin: Some(&plugin),
            plugin_error: None,
            attachment_names: &attachments,
            attachments_exported: true,
        };
        let compact_json = r#"{"title":"空气净化器","sections":[{"title":"常用控制"}]}"#;
        let body = build_unadapted_issue_body(&report, Some(compact_json), true);
        for needle in [
            "- 型号：zhimi.airpurifier.mb3",
            "- 固件：2.1.8",
            "- 在线状态：在线",
            "## 现象与复现（请补充）",
            "- 本客户端缺什么 / 哪里不对（控件缺失、读数错误、开关无效等）：",
            "- 服务 / 属性：14 个服务 / 57 个属性（可读 55 / 可写 18）",
            "AI 适配档（未真机验证）",
            "- 标题：空气净化器",
            "- 分区 / 控件：1 个分区 / 3 个控件",
            "演示校验提示",
            "`2.2` toggle「开关」（主控件）",
            "`2.5` segmented「模式」（主控件）[0:自动, 1:睡眠]",
            "`4.5` readout「已用时长」/h",
            "### 适配档 JSON（profile.json）",
            compact_json,
            "官方插件 v69 已下载、校验并解包",
            "plugin_id：1034781 · plugin_package_id：1070777 · sdk_version：10117",
            "ScreenSettingPage、NightModePage",
            "3.1, 3.2",
            "熄屏时间 / 亮度",
            "`issue-diagnostics.zip`",
            "`plugin/plugin.zip`",
            "`plugin/main.bundle`",
            "`profile.json`",
            "`spec.json`",
            "请把 `issue-diagnostics.zip` 拖入本 Issue 的附件区域",
        ] {
            assert!(body.contains(needle), "missing {needle:?}\n{body}");
        }
        // 下载地址里的签名 / token 不应进入正文；设备名、DID、IP、凭据、AI Key 也未传入。
        assert!(!body.contains("secret-token-download"));
        assert!(!body.contains("should-not-appear"));
        assert!(!body.contains("passToken="));
        assert!(!body.contains("192.168."));
        // 非详细模式仍带关键计数与插件元数据，但省略逐控件展开与引用列表。
        let brief = build_unadapted_issue_body(&report, None, false);
        assert!(brief.contains("57 个属性"));
        assert!(brief.contains("70 个页面") || brief.contains("2 个页面"));
        assert!(brief.contains("完整适配档 JSON 见附件"));
        assert!(!brief.contains("`2.2` toggle"));
        assert!(!brief.contains("3.1, 3.2"));
        // 生成的链接带标题 / 标签 / 编码后的正文。
        let url = unadapted_issue_url_from_body("zhimi.airpurifier.mb3", &brief);
        assert!(url.starts_with("https://github.com/qingkong9579/mihome-app/issues/new?title="));
        assert!(url.contains("labels=%E8%AE%BE%E5%A4%87%E9%80%82%E9%85%8D"));
        assert!(!url.contains("secret-token-download"));

        // 预填 URL 使用加长模板：包含现象提示、MIoT 规格、逐控件清单、插件样本与附件清单，
        // 而不是精简版；编码后的长度控制在软上限之内。
        let prefilled_body = build_issue_body_prefilled(&report);
        let prefilled = unadapted_issue_url_for_report("zhimi.airpurifier.mb3", &report);
        let compact_url = unadapted_issue_url_from_body(
            "zhimi.airpurifier.mb3",
            &build_issue_body_compact(&report),
        );
        println!(
            "issue url lengths: prefilled_body={} prefilled_url={} compact_url={} brief_url={}",
            prefilled_body.len(),
            prefilled.len(),
            compact_url.len(),
            url.len()
        );
        assert!(prefilled.starts_with("https://github.com/qingkong9579/mihome-app/issues/new?title="));
        assert!(prefilled.contains("labels=%E8%AE%BE%E5%A4%87%E9%80%82%E9%85%8D"));
        // 编码后的「## 现象与复现（请补充）」：%23%23%20%E7%8E%B0%E8%B1%A1...
        assert!(prefilled.contains("%E7%8E%B0%E8%B1%A1%E4%B8%8E%E5%A4%8D%E7%8E%B0"), "missing 现象 section");
        // 逐控件清单：`2.2` toggle「开关」
        assert!(prefilled.contains("%602.2%60%20toggle"), "missing control line 2.2");
        assert!(prefilled.contains("segmented"), "missing control line 2.5");
        // 插件元数据与附件说明
        assert!(prefilled.contains("plugin_package_id"));
        assert!(prefilled.contains("issue-diagnostics.zip") || prefilled.contains("issue-diagnostics"));
        // 不加长版更短：加长模板的链接应显著长于精简版
        assert!(
            prefilled.len() > compact_url.len() + 1000,
            "prefilled url should be longer than compact: prefilled={} compact={}",
            prefilled.len(),
            compact_url.len()
        );
        // 且不泄露下载签名地址 / 凭据
        assert!(!prefilled.contains("secret-token-download"));
        assert!(!prefilled.contains("should-not-appear"));
        // 正常情况下（本 fixture）应走完整模板且不超过软上限
        assert!(
            prefilled.len() <= ISSUE_URL_SOFT_LIMIT,
            "prefilled url exceeds soft limit: {} > {}",
            prefilled.len(),
            ISSUE_URL_SOFT_LIMIT
        );
    }
}
