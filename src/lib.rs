//! 米家设备客户端（GPUI 原生版）的协议层：小米账号登录、设备 / 充电站 / 插座 /
//! 手环健康 / BLE 充电器读写与本机会话存储，供 `src-gpui` 与 examples 复用。

pub mod artwork;
pub mod auth;
pub mod ai;
pub mod ble;
pub mod camera;
pub mod charger;
pub mod health;
pub mod dpapi;
pub mod diagnostics;
pub mod profile;
pub mod plugin;
pub mod settings;
pub mod spec;
pub mod station;
pub mod store;
pub mod update;

use std::sync::Mutex;

/// 进程内托管状态
pub struct App(pub Mutex<auth::AppState>);

impl App {
    pub fn new() -> Self {
        // 提前把设备 ID 准备好，界面与 UA 都要用
        let _ = store::device_id();
        App(Mutex::new(auth::AppState::load()))
    }
}

impl Default for App {
    fn default() -> Self {
        Self::new()
    }
}
