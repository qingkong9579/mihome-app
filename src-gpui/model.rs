//! 方向 01 的数据模型：真实会话快照（来自 `mihome_app` 协议层）
//! 与演示快照共用同一套结构；界面根据 `Snapshot::live` 区分数据来源。

#![allow(dead_code)]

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
        }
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
            Role::Other => 4,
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

    pub fn enter_demo(&mut self) {
        self.snapshot = Snapshot::demo();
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
        assert_eq!(s.snapshot.online_text(), "设备列表 4 台在线");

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
}
