//! 本机设置：外观（主题 / Mica 材质）与安全策略。
//! 存 `%LOCALAPPDATA%\mihome-app\settings.json`，与账号会话分开，退出登录不清空。

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// system | light | dark
    pub theme: String,
    /// 是否启用 Windows 11 Mica 云母材质（Win10 退化为纯色）
    pub mica: bool,
    /// 是否记住登录会话（关闭则每次启动都要重新登录）
    pub remember_session: bool,
    /// 会话是否用 DPAPI 加密落盘（绑定当前 Windows 用户）
    pub encrypt_session: bool,
    /// 闲置多少分钟后自动锁定（0 = 不自动锁）
    pub auto_lock_min: u32,
    /// 上次停留的页签：qr | pwd | set
    pub tab: String,
    /// 隐藏系统标题栏：整个窗口只剩自绘界面，头部承担拖动与窗口按钮
    pub bare_titlebar: bool,
    /// 上次登录成功的小米 ID（仅用于回填登录框）
    pub last_user: String,
    /// 启动时用已保存的凭证静默恢复登录（无需重新扫码）
    pub auto_restore: bool,
    /// 设备页布局：card | list
    pub device_view: String,
    /// 是否在后台运行网页控制台
    pub console_enabled: bool,
    /// 网页控制台端口
    pub console_port: u16,
    /// 电量监控（充电站 + 插座功率）自动刷新间隔（秒）；0 = 关闭。
    /// 可选值：0 / 3 / 5 / 10 / 30；非法值在 `sanitize()` 中归一为 5。
    pub power_refresh_secs: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: "system".into(),
            mica: true,
            remember_session: true,
            encrypt_session: true,
            auto_lock_min: 15,
            tab: "qr".into(),
            bare_titlebar: true,
            last_user: String::new(),
            auto_restore: true,
            device_view: "card".into(),
            console_enabled: false,
            console_port: 8648,
            power_refresh_secs: 5,
        }
    }
}

impl Settings {
    pub fn path() -> PathBuf {
        super::store::dir().join("settings.json")
    }

    pub fn load() -> Self {
        std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let dir = super::store::dir();
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let raw = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(Self::path(), raw).map_err(|e| e.to_string())
    }

    /// 归一化外部输入，避免写入非法值。
    pub fn sanitize(&mut self) {
        if !matches!(self.theme.as_str(), "system" | "light" | "dark") {
            self.theme = "system".into();
        }
        self.auto_lock_min = self.auto_lock_min.min(240);
        if !matches!(
            self.tab.as_str(),
            "qr" | "pwd" | "dev" | "health" | "plug" | "station" | "charger" | "set"
        ) {
            self.tab = "qr".into();
        }
        if !matches!(self.device_view.as_str(), "card" | "list") {
            self.device_view = "card".into();
        }
        self.console_port = self.console_port.clamp(1024, 65535);
        if !matches!(self.power_refresh_secs, 0 | 3 | 5 | 10 | 30) {
            self.power_refresh_secs = 5;
        }
    }
}
