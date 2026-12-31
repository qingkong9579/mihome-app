//! 方向 01「原生仪器台」的 GPUI Kit 实现。
//!
//! - 总览 / 设备 / 健康 / 能源 / 设置五页 + 登录页
//! - 真实数据经 `backend.rs`（mihome_app 协议层）读取，演示视图共用同一套界面结构
//! - 1440×900 为完整版；窗口变窄/变矮（如 1000×680）时进入紧凑布局

use std::path::PathBuf;
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{TitleBar, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::backend::{self, Backend, BackendEvent, Cmd};
use crate::charts;
use crate::icons;
use crate::model::{
    self, LoginTab, Page, QrStatus, Role, Scene, State, StationPort,
};
use crate::theme::*;

pub(crate) struct InstrumentApp {
    pub(crate) state: State,
    pub(crate) backend: Backend,
    pub(crate) user_input: Entity<InputState>,
    pub(crate) pwd_input: Entity<InputState>,
    pub(crate) code_input: Entity<InputState>,
    /// 设置页「AI 自适应」的三个输入框：接口地址 / 模型名 / API Key（Key 只写不读，落盘走 DPAPI）。
    pub(crate) ai_url_input: Entity<InputState>,
    pub(crate) ai_model_input: Entity<InputState>,
    pub(crate) ai_key_input: Entity<InputState>,
    /// 可选的插件附加 key（官方插件接口不需要它，通常留空；仅为兼容 / 排查保留）。
    pub(crate) plugin_key_input: Entity<InputState>,
    /// 类型预设 / 可用模型列表共用的筛选输入框：输入文字实时筛选。
    pub(crate) preset_search_input: Entity<InputState>,
    /// 服务商类型预设下拉（只填接口类型，不填模型）。
    pub(crate) ai_presets_open: bool,
    /// 「获取可用模型」按钮点开后显示的模型列表（来自当前接口的 GET /models）。
    pub(crate) available_models_open: bool,
    pub(crate) available_models: Vec<model::RemoteModel>,
    pub(crate) available_models_loading: bool,
    pub(crate) available_models_error: Option<String>,
    /// 「获取可用模型」按钮行的窗口坐标 (left, top, right, bottom)，全 0 表示尚未测量。
    /// 下拉列表据此渲染为根级浮层，脱离设置页滚动容器，滚轮只翻列表、不再带动整段。
    pub(crate) ai_model_anchor: Rc<Cell<(f32, f32, f32, f32)>>,
    /// 类型预设按钮行的窗口坐标，用途同上。
    pub(crate) ai_preset_anchor: Rc<Cell<(f32, f32, f32, f32)>>,
    _subs: Vec<Subscription>,
}

/// 总览 / 能源主图的当前曲线与数据来源。`cloud == true` 表示充电站与插座两边
/// 都来自云端 30 分钟历史；否则整张主图是本机采样回退（两边的数据源始终一致）。
struct OverviewSeries {
    station: Vec<f32>,
    plug: Vec<f32>,
    total: Vec<f32>,
    cloud: bool,
}

impl InstrumentApp {
    /// 构造某张图的悬停绑定：`key` 在同一屏内唯一，`n` 是采样点数。
    /// 鼠标移动时把「哪张图、第几个采样点」写回 `state.chart_hover`，离开图表即清除。
    pub(crate) fn chart_bind(
        &self,
        cx: &mut Context<Self>,
        key: &'static str,
        n: usize,
    ) -> charts::HoverBind {
        let entity = cx.entity().downgrade();
        let cb: charts::HoverCb = Rc::new(move |idx, cx: &mut App| {
            // 悬停回调在鼠标移动事件派发（已持有 App 可变借用）时被调用；这里若直接
            // entity.update + notify 会同步触发重绘 / 执行器泵动，令后台轮询任务的
            // this.update 撞上同一借用而 panic（RefCell already borrowed）。
            // 用 cx.defer 把状态写入推迟到安全点执行，彻底消除重入。
            let entity = entity.clone();
            cx.defer(move |cx| {
                let _ = entity.update(cx, |this, cx| {
                    let next = idx.and_then(|index| {
                        (index < n).then_some(model::ChartHover { key, index })
                    });
                    if this.state.chart_hover != next {
                        this.state.chart_hover = next;
                        cx.notify();
                    }
                });
            });
        });
        let active = self
            .state
            .chart_hover
            .as_ref()
            .filter(|h| h.key == key)
            .map(|h| h.index)
            .filter(|i| *i < n);
        charts::HoverBind { n, active, cb }
    }

    pub fn new(window: &mut Window, cx: &mut Context<Self>, mica_active: bool) -> Self {
        let mut state = State::new();
        state.mica_active = mica_active;
        state.mica_supported = backend::supports_mica();
        state.mica_env_off = std::env::var("MIHOME_GPUI_NO_MICA").is_ok();
        state.session_file = backend::session_file_state();
        let last_user = state.login.last_user.clone();

        let user_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("小米账号 / 手机号 / 邮箱")
                .default_value(last_user)
        });
        let pwd_input = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("密码")
        });
        let code_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("短信 / 邮箱验证码")
        });
        let ai_base = state.settings.ai_base_url.clone();
        let ai_model = state.settings.ai_model.clone();
        let ai_key_saved = state.settings.ai_key_saved;
        let ai_url_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("https://api.deepseek.com/v1")
                .default_value(ai_base)
        });
        let ai_model_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("deepseek-chat / qwen2.5 / gpt-4o-mini")
                .default_value(ai_model)
        });
        let ai_key_input = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder(if ai_key_saved {
                    "已保存（留空保持不变）"
                } else {
                    "sk-…（本地 Ollama 可留空）"
                })
        });
        let plugin_access = state.settings.plugin_access_key.clone();
        let plugin_key_input = cx.new(|cx| {
            InputState::new(window, cx)
                .masked(true)
                .placeholder("可选：通常留空，官方插件无需填写")
                .default_value(plugin_access)
        });
        let preset_search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("输入文字筛选：类型预设 / 可用模型…")
        });
        // 登录表单回车提交：账号 / 密码框触发当前步骤的登录，验证码框提交验证码。
        let subs = vec![
            cx.subscribe_in(&user_input, window, |this, _, ev: &InputEvent, _window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.enter_pressed(cx, false);
                }
            }),
            cx.subscribe_in(&pwd_input, window, |this, _, ev: &InputEvent, _window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.enter_pressed(cx, false);
                }
            }),
            cx.subscribe_in(&code_input, window, |this, _, ev: &InputEvent, _window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.enter_pressed(cx, true);
                }
            }),
            // 设置页 AI 配置：回车或失焦即保存（接口 / 模型写 settings.json，Key 走 DPAPI 文件）。
            cx.subscribe_in(&ai_url_input, window, |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    this.save_ai_settings(cx, window);
                    cx.notify();
                }
            }),
            cx.subscribe_in(&ai_model_input, window, |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    this.save_ai_settings(cx, window);
                    cx.notify();
                }
            }),
            cx.subscribe_in(&ai_key_input, window, |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    this.save_ai_settings(cx, window);
                    cx.notify();
                }
            }),
            cx.subscribe_in(&plugin_key_input, window, |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    this.save_ai_settings(cx, window);
                    cx.notify();
                }
            }),
            cx.subscribe_in(&preset_search_input, window, |this, _, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::PressEnter { .. }) {
                    this.apply_first_ai_preset(window, cx);
                } else {
                    cx.notify();
                }
            }),
        ];
        let backend = Backend::start();
        let poll_backend = backend.clone();
        let mut last_toast: Option<String> = None;
        let mut toast_since = std::time::Instant::now();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(110))
                    .await;
                let events = poll_backend.drain();
                let ok = this.update(cx, |this, cx| {
                    let mut dirty = false;
                    if !events.is_empty() {
                        this.handle_backend(events);
                        dirty = true;
                    }
                    // 电量监控自动刷新：每 power_refresh_secs 秒只重读充电站 + 插座。
                    // 登录页、演示模式、手动刷新/首次加载期间不触发；上一次未结束也不重复发。
                    let now = std::time::Instant::now();
                    if this.state.power_poll_inflight {
                        if let Some(since) = this.state.power_poll_since {
                            // 卡死保护：超过 30 秒仍未收到 PowerPolled 就释放，避免永久停摆。
                            if now.saturating_duration_since(since) > Duration::from_secs(30) {
                                this.state.power_poll_inflight = false;
                                this.state.power_poll_since = None;
                                this.state.power_poll_failed = true;
                                dirty = true;
                            }
                        }
                    }
                    if this.state.power_poll_due(now) {
                        this.state.power_poll_inflight = true;
                        this.state.power_poll_since = Some(now);
                        this.state.last_power_poll = Some(now);
                        this.backend.send(Cmd::PollPower);
                        dirty = true;
                    }
                    // 轻提示最多停留 3.2 秒，避免一直盖住底部统计/按钮。
                    let current = this.state.toast.clone();
                    if current != last_toast {
                        last_toast = current;
                        toast_since = std::time::Instant::now();
                    } else if current.is_some()
                        && toast_since.elapsed() >= Duration::from_millis(3200)
                    {
                        this.state.toast = None;
                        last_toast = None;
                        dirty = true;
                    }
                    if dirty {
                        cx.notify();
                    }
                });
                if ok.is_err() {
                    break;
                }
            }
        })
        .detach();

        backend.send(Cmd::Boot);
        Self {
            state,
            backend,
            user_input,
            pwd_input,
            code_input,
            ai_url_input,
            ai_model_input,
            ai_key_input,
            plugin_key_input,
            preset_search_input,
            ai_presets_open: false,
            available_models_open: false,
            available_models: Vec::new(),
            available_models_loading: false,
            available_models_error: None,
            ai_model_anchor: Rc::new(Cell::new((0., 0., 0., 0.))),
            ai_preset_anchor: Rc::new(Cell::new((0., 0., 0., 0.))),
            _subs: subs,
        }
    }

    fn enter_pressed(&mut self, cx: &mut Context<Self>, from_code: bool) {
        if self.state.page != Page::Login || self.state.booting {
            return;
        }
        if self.state.login.tab != LoginTab::Password || self.state.login.pwd_busy {
            return;
        }
        if from_code && self.state.login.otp_method.is_some() {
            self.submit_code(cx);
        } else if !from_code && self.state.login.otp_method.is_none() {
            self.pwd_login(cx);
        }
        cx.notify();
    }

    fn refresh_session_file(&mut self) {
        self.state.session_file = backend::session_file_state();
    }

    // ───────────────────────── 后台事件 → 界面状态 ─────────────────────────

    fn handle_backend(&mut self, events: Vec<BackendEvent>) {
        for ev in events {
            self.apply_event(ev);
        }
    }

    fn apply_event(&mut self, ev: BackendEvent) {
        match ev {
            BackendEvent::Boot {
                logged_in,
                user_id,
                error,
                info,
            } => {
                self.state.booting = false;
                self.state.login_checked = true;
                if logged_in {
                    self.state.enter_live(&user_id);
                } else {
                    self.state.page = Page::Login;
                    self.state.loading = false;
                    if let Some(e) = error {
                        self.state.login.hint = e;
                        self.state.login.hint_error = true;
                    } else if let Some(i) = info {
                        self.state.login.hint = i;
                        self.state.login.hint_error = false;
                    }
                }
                self.refresh_session_file();
            }
            BackendEvent::Qr {
                state,
                path,
                timeout,
                message,
            } => {
                let l = &mut self.state.login;
                match state.as_str() {
                    "loading" => {
                        l.qr_status = QrStatus::Loading;
                        l.busy = true;
                        l.qr_path = None;
                        l.qr_message = message;
                        l.hint.clear();
                        l.hint_error = false;
                    }
                    "image" => {
                        l.qr_status = QrStatus::Ready;
                        l.busy = false;
                        l.qr_path = path;
                        l.qr_timeout = timeout;
                        l.qr_message = message;
                    }
                    "waiting" => {
                        l.qr_status = QrStatus::Waiting;
                        l.qr_message = message;
                    }
                    "expired" => {
                        l.qr_status = QrStatus::Expired;
                        l.busy = false;
                        l.qr_message = message;
                    }
                    "done" => {
                        l.qr_status = QrStatus::Done;
                        l.busy = true;
                        l.qr_message = message;
                    }
                    _ => {
                        l.qr_status = QrStatus::Error;
                        l.busy = false;
                        l.qr_message = message.clone();
                        l.hint = message;
                        l.hint_error = true;
                    }
                }
            }
            BackendEvent::Login {
                state,
                method,
                message,
                user_id,
            } => match state.as_str() {
                "done" => {
                    let uid = if user_id.is_empty() {
                        "小米账号"
                    } else {
                        user_id.as_str()
                    };
                    self.state.enter_live(uid);
                    self.state.login.otp_method = None;
                    if method == "qr" {
                        self.state.login.qr_status = QrStatus::Done;
                        self.state.login.busy = true;
                    }
                    self.refresh_session_file();
                }
                "need_code" => {
                    self.state.login.otp_method = Some(method);
                    self.state.login.otp_message = message;
                    self.state.login.pwd_busy = false;
                    self.state.login.hint = "验证码已发送，请查收手机短信或邮箱".into();
                    self.state.login.hint_error = false;
                }
                _ => {
                    self.state.login.pwd_busy = false;
                    self.state.login.busy = false;
                    self.state.login.hint = message;
                    self.state.login.hint_error = true;
                }
            },
            BackendEvent::Devices { devices, error } => {
                let prev_did = self
                    .state
                    .snapshot
                    .devices
                    .get(self.state.selected_device)
                    .map(|d| d.did.clone());
                self.state.snapshot.devices = devices;
                self.state.snapshot.devices_error = error;
                // 刷新时尽量保持当前选中的设备；首次加载默认选总览设备栏第一个（通常是充电站）。
                let by_did = prev_did.and_then(|did| {
                    self.state
                        .snapshot
                        .devices
                        .iter()
                        .position(|d| d.did == did)
                });
                if let Some(i) = by_did {
                    self.state.selected_device = i;
                } else if let Some(i) = model::overview_order(&self.state.snapshot.devices).first() {
                    self.state.selected_device = *i;
                } else {
                    self.state.selected_device = 0;
                }
                self.state.sync = model::hms_now();
                self.state.loading = false;
                // 设备列表就绪后，若当前选中的是通用设备（Role::Other），自动加载规格 / 适配档 / 读数。
                if self.state.snapshot.live {
                    self.load_selected_generic();
                    self.ensure_camera_selected();
                }
            }
            BackendEvent::Station {
                data,
                error,
                history,
            } => {
                self.state.snapshot.station = data;
                self.state.snapshot.station_error = error;
                if history.len() >= 2 {
                    self.state.snapshot.station_history = history;
                }
                self.state.last_power_poll = Some(std::time::Instant::now());
                self.state.sync = model::hms_now();
                self.state.loading = false;
            }
            BackendEvent::Plug {
                data,
                error,
                history,
            } => {
                self.state.snapshot.plug = data;
                self.state.snapshot.plug_error = error;
                if history.len() >= 2 {
                    self.state.snapshot.plug_history = history;
                }
                self.state.last_power_poll = Some(std::time::Instant::now());
                self.state.sync = model::hms_now();
                self.state.loading = false;
            }
            BackendEvent::PowerPolled { ok } => {
                self.state.power_poll_inflight = false;
                self.state.power_poll_since = None;
                self.state.power_poll_failed = !ok;
                self.state.last_power_poll = Some(std::time::Instant::now());
            }
            BackendEvent::PowerHistory {
                station,
                plug,
                station_error,
                plug_error,
                fetched_at,
            } => {
                // 失败的一项保留旧曲线（None = 不清空）；成功但没有记录时清成空，回退本机采样。
                if let Some(s) = station {
                    self.state.snapshot.station_cloud = s;
                }
                if let Some(p) = plug {
                    self.state.snapshot.plug_cloud = p;
                }
                let errors: Vec<String> = [station_error, plug_error]
                    .into_iter()
                    .flatten()
                    .filter(|e| !e.is_empty())
                    .collect();
                self.state.snapshot.power_history_error = if errors.is_empty() {
                    None
                } else {
                    Some(errors.join("；"))
                };
                self.state.snapshot.power_history_at = Some(fetched_at);
            }
            BackendEvent::Health {
                data,
                error,
                days,
            } => {
                // 用户可能刚切换了 7/30/90 天：只接受当前选择范围的响应。
                if days == self.state.health_days || !self.state.snapshot.live {
                    self.state.snapshot.health = data;
                    self.state.snapshot.health_error = error;
                    self.state.sync = model::hms_now();
                    self.state.health_loading = false;
                    self.state.loading = false;
                }
            }
            BackendEvent::Charger { data, error } => {
                self.state.snapshot.charger = data;
                self.state.snapshot.charger_error = error;
                // 全量刷新（设备/充电站/插座/健康/BLE）到此结束，重新计自动刷新的间隔，
                // 避免缓慢的 BLE 读取结束后立刻又排一轮电量轮询。
                self.state.last_power_poll = Some(std::time::Instant::now());
                self.state.sync = model::hms_now();
                self.state.loading = false;
            }
            BackendEvent::Notice(msg) => {
                self.state.toast = Some(msg);
            }
            BackendEvent::IssueReady { url, zip, note } => {
                self.state.generic.issue_url = Some(url);
                self.state.generic.issue_zip = zip;
                self.state.generic.issue_note = Some(note.clone());
                self.state.toast = Some(note);
            }
            BackendEvent::ScreenWritten => {
                // 写入 + 回读流程结束：无论成败控件都恢复可用；失败时 Station 事件带回的是设备真实值。
                self.state.screen_busy = false;
            }
            BackendEvent::StationWriteDone => {
                self.state.station_busy = false;
            }
            BackendEvent::PlugWriteDone => {
                self.state.plug_busy = false;
            }
            BackendEvent::GenericProfile { did, profile, error } => {
                if self.state.generic.did == did {
                    self.state.generic.loading = false;
                    match profile {
                        Some(p) => {
                            self.state.generic.profile = Some(p);
                            self.state.generic.spec_error = None;
                        }
                        None => {
                            self.state.generic.profile = None;
                            self.state.generic.spec_error = error
                                .or_else(|| Some("该设备暂时无法生成通用页".into()));
                        }
                    }
                }
            }
            BackendEvent::GenericValues { did, values, error } => {
                if self.state.generic.did == did {
                    self.state.generic.values = values;
                    self.state.generic.values_error = error;
                    self.state.generic.values_loaded = true;
                    self.state.sync = model::hms_now();
                }
            }
            BackendEvent::GenericAdaptStart { did } => {
                if self.state.generic.did == did {
                    self.state.generic.generating = true;
                    self.state.generic.adapt_error = None;
                }
            }
            BackendEvent::GenericAdapt { did, profile, error } => {
                if self.state.generic.did == did {
                    self.state.generic.generating = false;
                    match profile {
                        Some(p) => {
                            self.state.generic.profile = Some(p);
                            self.state.generic.adapt_error = None;
                            self.state.generic.spec_error = None;
                            self.state.generic.loading = false;
                        }
                        None => {
                            self.state.generic.adapt_error =
                                error.or_else(|| Some("AI 适配失败（原因未知）".into()));
                        }
                    }
                }
            }
            BackendEvent::GenericWriteDone => {
                self.state.generic.write_busy = false;
            }
            BackendEvent::CameraStatus {
                did,
                starting,
                running,
                error,
                web_url,
            } => {
                if did.is_empty() || self.state.camera.did == did {
                    self.state.camera.starting = starting;
                    self.state.camera.running = running;
                    self.state.camera.web_url = web_url;
                    match error {
                        Some(e) => {
                            self.state.camera.error = Some(e);
                            self.state.camera.warn = None;
                        }
                        None => {
                            self.state.camera.error = None;
                        }
                    }
                    if running {
                        self.state.camera.warn = None;
                    }
                    // 主动停止（无错误、非启动 / 运行中）：清空画面与运行态，保留设备信息。
                    if !starting && !running && self.state.camera.error.is_none() {
                        self.state.camera.reset_runtime();
                    }
                }
            }
            BackendEvent::CameraFrame {
                did,
                path,
                seq,
                at_ms,
            } => {
                if self.state.camera.did == did && self.state.camera.running {
                    self.state.camera.frame_path = Some(path);
                    self.state.camera.frame_seq = seq;
                    self.state.camera.frame_at = Some(at_ms);
                    self.state.camera.warn = None;
                }
            }
            BackendEvent::CameraWarn { did, warn } => {
                if self.state.camera.did == did {
                    self.state.camera.warn = warn;
                }
            }
            BackendEvent::DeviceImage { did, path, error } => {
                // 官方设备图片失败时界面回退到角色图标；不打断设备页。
                let _ = error;
                for dev in &mut self.state.snapshot.devices {
                    if dev.did == did {
                        dev.image_path = path.clone();
                    }
                }
                if self.state.generic.did == did {
                    self.state.generic.image_path = path.clone();
                }
                if self.state.camera.did == did {
                    self.state.camera.image_path = path;
                }
            }
            BackendEvent::OfficialPlugin { did, digest, error } => {
                if self.state.generic.did == did {
                    self.state.generic.plugin_loading = false;
                    match digest {
                        Some(d) => {
                            self.state.generic.plugin = Some(d);
                            self.state.generic.plugin_error = None;
                        }
                        None => {
                            self.state.generic.plugin_error =
                                error.or_else(|| Some("官方插件获取失败".into()));
                        }
                    }
                }
            }
            BackendEvent::AvailableModels { models, error } => {
                self.available_models_loading = false;
                match error {
                    Some(e) => {
                        self.available_models_error = Some(e);
                        if !models.is_empty() {
                            self.available_models = models;
                        }
                    }
                    None => {
                        self.available_models = models;
                        self.available_models_error = None;
                    }
                }
            }
            BackendEvent::Update(info) => {
                // 更新状态：仅在关键跃迁时提示，避免下载进度刷屏。
                let changed_phase = info.phase != self.state.update.phase;
                self.state.update = info.clone();
                if changed_phase {
                    match info.phase {
                        mihome_app::update::UpdatePhase::UpToDate => {
                            self.state.toast =
                                Some(format!("已是最新版本（{}）", info.current));
                        }
                        mihome_app::update::UpdatePhase::Available => {
                            self.state.toast = Some(format!(
                                "发现新版本 {}（当前 {}），可在设置页下载更新",
                                info.latest.clone().unwrap_or_default(),
                                info.current
                            ));
                        }
                        mihome_app::update::UpdatePhase::Ready => {
                            self.state.toast = Some("新版本已下载，正在重启以完成更新…".into());
                        }
                        mihome_app::update::UpdatePhase::Failed => {
                            if let Some(e) = &info.error {
                                self.state.toast = Some(format!("更新检查 / 下载失败：{e}"));
                            }
                        }
                        _ => {}
                    }
                }
            }
            BackendEvent::SessionPolicyApplied { message } => {
                self.refresh_session_file();
                self.state.toast = Some(message);
            }
            BackendEvent::LoggedOut => {
                self.state.logout_display();
                self.refresh_session_file();
            }
        }
    }

    // ───────────────────────── 动作 ─────────────────────────

    /// 手动检查 GitHub Releases 新版本（不受 12 小时节流限制，并刷新节流时间戳）。
    pub(crate) fn check_update(&mut self, cx: &mut Context<Self>) {
        self.state.update.phase = mihome_app::update::UpdatePhase::Checking;
        self.state.update.error = None;
        self.state.update_checked_once = true;
        self.state.settings.update_last_check_ms = mihome_app::store::now_ms();
        let _ = crate::backend::save_settings_view(&self.state.settings);
        self.backend.send(Cmd::CheckUpdate);
        cx.notify();
    }

    /// 下载并安装当前发现的新版本（下载完成后由更新器替换 exe 并重启）。
    pub(crate) fn download_update(&mut self, cx: &mut Context<Self>) {
        let info = self.state.update.clone();
        let (Some(url), Some(version)) = (info.url.clone(), info.latest.clone()) else {
            return;
        };
        self.backend.send(Cmd::DownloadUpdate {
            url,
            version,
            asset_name: info
                .asset_name
                .clone()
                .unwrap_or_else(|| "mihome-gpui-setup.exe".into()),
            sha256_url: info.sha256_url.clone(),
            is_zip: info.is_zip,
            is_installer: info.is_installer,
        });
        self.state.update.phase = mihome_app::update::UpdatePhase::Downloading;
        self.state.update.downloaded = 0;
        self.state.update.total = info.size;
        self.state.update.error = None;
        cx.notify();
    }

    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.state.page == Page::Login {
            return;
        }
        if self.state.snapshot.live {
            self.state.loading = true;
            if self.state.page == Page::Health {
                self.state.health_loading = true;
            }
            self.state.power_poll_failed = false;
            self.state.last_power_poll = Some(std::time::Instant::now());
            self.state.toast = Some("正在刷新真实设备…".into());
            self.backend.send(Cmd::RefreshAll);
        } else {
            // 演示快照不访问网络：不做「已同步」的假动作，只如实说明。
            self.state.toast = Some("演示视图不会请求云端，快照保持不变".into());
        }
        cx.notify();
    }

    /// 当前选中的设备若是通用设备（Role::Other）且为真实会话，则请求加载规格 / 适配档 / 读数。
    /// 演示模式不访问网络，保持通用页的空态说明。
    pub(crate) fn load_selected_generic(&mut self) {
        if !self.state.snapshot.live {
            return;
        }
        let Some(d) = self.state.snapshot.devices.get(self.state.selected_device).cloned() else {
            return;
        };
        if d.role() != Role::Other {
            return;
        }
        self.state.generic.begin_load(&d.did, &d.model, &d.name, &d.firmware);
        self.backend.send(Cmd::LoadGenericDevice {
            did: d.did,
            model: d.model,
            name: d.name,
            firmware: d.firmware,
            pd_id: d.pd_id,
            icon_url: d.icon_url,
            subclass_id: d.subclass_id,
        });
    }

    /// 进入设备页 / 切换选中设备时确保通用设备已开始加载：
    /// 同一台设备已有适配档或正在加载时不重复请求；换了设备或上次失败才发命令。
    pub(crate) fn ensure_selected_generic(&mut self) {
        if !self.state.snapshot.live {
            return;
        }
        let Some(d) = self.state.snapshot.devices.get(self.state.selected_device) else {
            return;
        };
        if d.role() != Role::Other {
            return;
        }
        let g = &self.state.generic;
        if g.did == d.did && (g.profile.is_some() || g.loading) {
            return;
        }
        self.load_selected_generic();
    }

    /// 当前选中的若是摄像头（Role::Camera），把设备元信息同步到摄像头面板状态（不自动开始取流）。
    pub(crate) fn ensure_camera_selected(&mut self) {
        let Some(d) = self.state.snapshot.devices.get(self.state.selected_device).cloned() else {
            return;
        };
        if d.role() == Role::Camera {
            self.state
                .camera
                .select(&d.did, &d.model, &d.name, &d.local_ip);
        }
    }

    /// 开始当前选中摄像头的预览：走本机 go2rtc 画面源（真实会话、设备在线、已登录）。
    pub(crate) fn start_camera_preview(&mut self, cx: &mut Context<Self>) {
        if !self.state.snapshot.live {
            self.state.toast = Some("演示模式不启动画面源；这里只展示摄像头面板示例".into());
            cx.notify();
            return;
        }
        let Some(d) = self.state.snapshot.devices.get(self.state.selected_device).cloned() else {
            return;
        };
        if d.role() != Role::Camera {
            return;
        }
        if self.state.camera.is_active() {
            return;
        }
        if !d.online {
            self.state.toast = Some("设备显示为离线，无法开始摄像头预览".into());
            cx.notify();
            return;
        }
        self.state.camera.begin_start();
        let devices = self
            .state
            .snapshot
            .devices
            .iter()
            .map(|d| mihome_app::camera::CameraDevice {
                did: d.did.clone(),
                model: d.model.clone(),
                local_ip: d.local_ip.clone(),
            })
            .collect();
        let pd_id = d.pd_id.clone();
        let icon_url = d.icon_url.clone();
        let subclass_id = d.subclass_id.clone();
        self.backend.send(Cmd::CameraStart {
            did: d.did,
            pd_id,
            icon_url,
            subclass_id,
            devices,
        });
        cx.notify();
    }

    /// 停止摄像头预览并清空界面运行态（后台同时结束 go2rtc、删除含令牌的临时配置）。
    pub(crate) fn stop_camera_preview(&mut self) {
        if self.state.camera.is_active() {
            self.backend.send(Cmd::CameraStop);
        }
        self.state.camera.reset_runtime();
    }

    /// 用默认浏览器打开 go2rtc 自带的网页播放器（实时画面 / 声音由 go2rtc 提供）。
    /// 只允许打开本机回环地址，避免把任意 URL 交给系统默认程序。
    pub(crate) fn open_camera_in_browser(&mut self) {
        let Some(url) = self.state.camera.web_url.clone() else {
            self.state.toast = Some("先开始预览，画面源就绪后才能打开实时画面".into());
            return;
        };
        if !url.starts_with("http://127.0.0.1:") {
            self.state.toast = Some("已拒绝打开非本机地址".into());
            return;
        }
        // 交给后台线程打开（ShellExecute 不在 UI 主线程跑，避免 c0000409 崩溃 / 卡死）。
        self.state.toast = Some("正在用默认浏览器打开本机画面源…".into());
        self.backend.send(backend::Cmd::OpenUrlInBrowser { url });
    }

    /// 立即触发一次电量轮询（顶栏「自动刷新」徽标点击）；不弹 toast，也不重拉健康/BLE。
    pub(crate) fn poll_power_now(&mut self, cx: &mut Context<Self>) {
        if !self.state.snapshot.live || self.state.page == Page::Login {
            return;
        }
        if self.state.loading {
            self.state.toast = Some("正在全量刷新，完成后会自动恢复电量监控".into());
            cx.notify();
            return;
        }
        if self.state.power_poll_inflight {
            self.state.toast = Some("上一次电量读取尚未结束，请稍候".into());
            cx.notify();
            return;
        }
        let now = std::time::Instant::now();
        self.state.power_poll_inflight = true;
        self.state.power_poll_since = Some(now);
        self.state.last_power_poll = Some(now);
        self.state.power_poll_failed = false;
        self.backend.send(Cmd::PollPower);
        cx.notify();
    }

    fn open_qr(&mut self) {
        self.state.login.tab = LoginTab::Qr;
        self.state.login.busy = true;
        self.state.login.qr_status = QrStatus::Loading;
        self.state.login.qr_path = None;
        self.state.login.qr_message = "正在获取二维码…".into();
        self.state.login.hint.clear();
        self.state.login.hint_error = false;
        self.backend.send(Cmd::QrStart);
    }

    fn pwd_login(&mut self, cx: &mut Context<Self>) {
        let user = self.user_input.read(cx).value().trim().to_string();
        let pass = self.pwd_input.read(cx).value().to_string();
        if user.is_empty() || pass.is_empty() {
            self.state.login.hint = format!("请填写{}", "账号和密码");
            self.state.login.hint_error = true;
            return;
        }
        self.state.login.tab = LoginTab::Password;
        self.state.login.pwd_busy = true;
        self.state.login.otp_method = None;
        self.state.login.otp_message.clear();
        self.state.login.hint = "正在登录…".into();
        self.state.login.hint_error = false;
        self.backend.send(Cmd::PwdLogin {
            user,
            password: pass,
        });
    }

    fn submit_code(&mut self, cx: &mut Context<Self>) {
        let code = self.code_input.read(cx).value().trim().to_string();
        if code.is_empty() {
            self.state.login.hint = "请填写验证码".into();
            self.state.login.hint_error = true;
            return;
        }
        self.state.login.pwd_busy = true;
        self.state.login.hint = "正在验证验证码…".into();
        self.state.login.hint_error = false;
        self.backend.send(Cmd::SubmitCode { code });
    }

    fn resend_code(&mut self, cx: &mut Context<Self>) {
        if self.state.login.pwd_busy {
            return;
        }
        self.state.login.pwd_busy = true;
        self.state.login.hint = "正在重新发送验证码…".into();
        self.state.login.hint_error = false;
        self.backend.send(Cmd::ResendCode);
        cx.notify();
    }

    pub(crate) fn confirm_logout(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let clear = |input: &Entity<InputState>, window: &mut Window, cx: &mut Context<Self>| {
            input.update(cx, |s, cx| s.set_value("", window, cx));
        };
        clear(&self.pwd_input, window, cx);
        clear(&self.code_input, window, cx);
        self.backend.send(Cmd::Logout);
        self.state.toast = Some("正在退出登录…".into());
        cx.notify();
    }

    // ───────────────────────── 标题栏 / 导航 / 状态栏 ─────────────────────────

    fn titlebar(&self, login_view: bool, cx: &mut Context<Self>) -> AnyElement {
        let brand = h_flex()
            .items_center()
            .gap(px(9.))
            .flex_none()
            .child(
                img(asset("mi-logo.png"))
                    .w(px(24.))
                    .h(px(24.))
                    .rounded(px(6.)),
            )
            .child(
                div()
                    .text_size(px(13.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(ink())
                    .child("米家设备"),
            )
            .child(
                div()
                    .px(px(6.))
                    .py(px(1.))
                    .border_1()
                    .border_color(line())
                    .rounded(px(5.))
                    .text_size(px(11.))
                    .text_color(ink3())
                    .child("非官方客户端"),
            );

        let center: AnyElement = if login_view {
            div()
                .text_size(px(12.))
                .text_color(ink3())
                .child("把家里的电，放上桌面。")
                .into_any_element()
        } else {
            let page_label = Page::TABS
                .iter()
                .find(|(p, _)| *p == self.state.page)
                .map(|(_, l)| *l)
                .unwrap_or("");
            h_flex()
                .h(px(28.))
                .items_center()
                .gap(px(8.))
                .px(px(6.))
                .child(
                    div()
                        .w(px(2.))
                        .h(px(12.))
                        .rounded(px(1.))
                        .bg(orange()),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(ink())
                        .child(page_label),
                )
                .when(!self.state.compact, |s| {
                    s.child(
                        div()
                            .text_size(px(11.5))
                            .text_color(ink3())
                            .child("本机直连 · 会话与读数只保存在这台电脑"),
                    )
                })
                .into_any_element()
        };

        let (status_dot, status_text) = if self.state.snapshot.live && !login_view {
            (okg(), "已登录 · 真实会话".to_string())
        } else if login_view {
            (ink3(), "未登录 · 本机直连".to_string())
        } else {
            (am(), "演示模式 · 未连接账号".to_string())
        };

        let right = h_flex()
            .items_center()
            .gap(px(2.))
            .flex_none()
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(10.))
                    .child(dot(status_dot, 6.))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(ink2())
                            .whitespace_nowrap()
                            .child(status_text),
                    ),
            )
            .child(
                div()
                    .id("title-pin")
                    .size(px(32.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .bg(if self.state.pinned {
                        orange_soft()
                    } else {
                        rgba(0x00000000)
                    })
                    .hover(|s| s.bg(hover()))
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        let next = !this.state.pinned;
                        match apply_topmost(window, next) {
                            Ok(()) => {
                                this.state.pinned = next;
                                this.state.toast = Some(if next {
                                    "窗口已置顶".into()
                                } else {
                                    "已取消窗口置顶".into()
                                });
                            }
                            Err(e) => {
                                this.state.toast = Some(format!("切换窗口置顶失败：{e}"));
                            }
                        }
                        cx.notify();
                    }))
                    .child(icons::icon(
                        icons::PIN,
                        15.,
                        if self.state.pinned { orange() } else { ink2() },
                    )),
            );

        TitleBar::new()
            .h(px(48.))
            .w_full()
            .flex_none()
            .bg(rgba(0xFFFFFF5C))
            .border_b_1()
            .border_color(line())
            .child(
                h_flex()
                    .w_full()
                    .h_full()
                    .items_center()
                    .gap(px(18.))
                    .pr(px(8.))
                    .child(brand)
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(center),
                    )
                    .child(right),
            )
            .into_any_element()
    }

    fn navbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut tabs: Vec<AnyElement> = Vec::new();
        for (i, (page, label)) in Page::TABS.iter().enumerate() {
            let page = *page;
            let active = self.state.page == page;
            let badge = if page == Page::Devices && !self.state.snapshot.devices.is_empty() {
                Some(self.state.snapshot.devices.len())
            } else {
                None
            };
            tabs.push(
                v_flex()
                    .id(("navtab", i))
                    .h_full()
                    .flex_none()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                        this.state.tab_clicked(i, label);
                        // 离开设备页时停止摄像头预览，释放摄像机的唯一 P2P 会话。
                        if this.state.page != Page::Devices {
                            this.stop_camera_preview();
                        }
                        this.ensure_selected_generic();
                        this.ensure_camera_selected();
                        // 进入设置页时按设置自动检查更新：本次运行只查一次，且距上次自动检查
                        // 满 12 小时才触发（节流，避免频繁访问 GitHub API）。
                        if this.state.page == Page::Settings
                            && this.state.settings.auto_update
                            && !this.state.update_checked_once
                            && mihome_app::update::should_auto_check(
                                this.state.settings.update_last_check_ms,
                                mihome_app::store::now_ms(),
                                12 * 3600 * 1000,
                            )
                        {
                            this.state.update_checked_once = true;
                            this.state.settings.update_last_check_ms = mihome_app::store::now_ms();
                            let _ = crate::backend::save_settings_view(&this.state.settings);
                            this.state.update.phase = mihome_app::update::UpdatePhase::Checking;
                            this.backend.send(Cmd::CheckUpdate);
                        }
                        cx.notify();
                    }))
                    .child(
                        h_flex()
                            .flex_1()
                            .items_center()
                            .gap(px(6.))
                            .px(px(13.))
                            .child(
                                div()
                                    .text_size(px(13.5))
                                    .font_weight(if active {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(if active { ink() } else { ink2() })
                                    .child(*label),
                            )
                            .when_some(badge, |s, n| {
                                s.child(
                                    div()
                                        .px(px(4.))
                                        .rounded(px(4.))
                                        .bg(hover())
                                        .text_size(px(10.))
                                        .line_height(relative(1.5))
                                        .text_color(ink3())
                                        .child(n.to_string()),
                                )
                            }),
                    )
                    .child(
                        div()
                            .h(px(2.5))
                            .mx(px(13.))
                            .rounded(px(1.25))
                            .bg(if active {
                                orange()
                            } else {
                                rgba(0x00000000)
                            }),
                    )
                    .into_any_element(),
            );
        }

        let sync_dot = if self.state.snapshot.live { okg() } else { am() };
        let sync_text = if self.state.snapshot.live {
            "已同步"
        } else {
            "演示模式"
        };
        let auto_secs = self.state.settings.power_refresh_secs;
        let pagebar = h_flex()
            .items_center()
            .gap(px(if self.state.compact { 5. } else { 8. }))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.))
                    .child(dot(sync_dot, 6.))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(ink2())
                            .whitespace_nowrap()
                            .child(sync_text),
                    )
                    .when(!self.state.compact, |s| {
                        s.child(
                            div()
                                .font_family(FONT_MONO)
                                .text_size(px(11.))
                                .text_color(ink2())
                                .child(self.state.sync.clone()),
                        )
                    }),
            )
            .when(self.state.snapshot.live && auto_secs > 0, |s| {
                s.child(
                    h_flex()
                        .id("auto-refresh-pill")
                        .h(px(22.))
                        .items_center()
                        .gap(px(5.))
                        .px(px(7.))
                        .rounded(px(5.))
                        .bg(if self.state.power_poll_failed {
                            danger_soft()
                        } else {
                            cy_soft()
                        })
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                            this.poll_power_now(cx);
                        }))
                        .child(dot(
                            if self.state.power_poll_failed {
                                danger()
                            } else if self.state.power_poll_inflight {
                                cy()
                            } else {
                                okg()
                            },
                            5.,
                        ))
                        .child(
                            div()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if self.state.power_poll_failed { danger() } else { ink2() })
                                .whitespace_nowrap()
                                .child(if self.state.compact {
                                    format!("自动 {auto_secs} 秒")
                                } else if self.state.power_poll_failed {
                                    format!("自动刷新 {auto_secs} 秒 · 读取失败")
                                } else {
                                    format!("自动刷新 {auto_secs} 秒")
                                }),
                        ),
                )
            })
            .child(div().w(px(1.)).h(px(18.)).bg(line()).mx(px(2.)))
            .child(
                h_flex()
                    .id("refresh-top")
                    .h(px(28.))
                    .items_center()
                    .gap(px(6.))
                    .px(px(10.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(line2())
                    .bg(rgba(0xFFFFFFA6))
                    .cursor_pointer()
                    .hover(|s| s.bg(wht()))
                    .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                        this.refresh(cx);
                    }))
                    .child(icons::icon(icons::REFRESH, 13., ink()))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(ink())
                            .child("刷新"),
                    ),
            );

        h_flex()
            .h(px(40.))
            .w_full()
            .flex_none()
            .items_center()
            .justify_between()
            .px(px(if self.state.compact { 12. } else { 16. }))
            .border_b_1()
            .border_color(line())
            .child(h_flex().h_full().items_center().gap(px(2.)).children(tabs))
            .child(pagebar)
            .into_any_element()
    }

    fn statusbar(&self, compact: bool) -> AnyElement {
        let live = self.state.snapshot.live;
        let left = if compact {
            "米家设备 · 非官方客户端".to_string()
        } else {
            format!("米家设备 GPUI {} · 非官方客户端", backend::app_version())
        };
        let middle = if live {
            format!(
                "真实会话 · {} 台设备 · {} 在线",
                self.state.snapshot.devices.len(),
                self.state.snapshot.online_count()
            )
        } else {
            "演示快照 · 2026-12-01".to_string()
        };
        let mode_dot = if live { okg() } else { am() };
        let mode_text = if live { "已登录" } else { "演示模式" };

        h_flex()
            .h(px(28.))
            .w_full()
            .flex_none()
            .items_center()
            .gap(px(if compact { 9. } else { 14. }))
            .px(px(if compact { 12. } else { 16. }))
            .border_t_1()
            .border_color(line())
            .bg(rgba(0xFFFFFF73))
            .text_size(px(if compact { 10.5 } else { 11. }))
            .text_color(ink3())
            .whitespace_nowrap()
            .child(
                h_flex()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(ink2())
                            .child(left),
                    ),
            )
            .child(div().flex_1())
            .child(middle)
            .child(
                h_flex()
                    .items_center()
                    .gap(px(5.))
                    .child(dot(mode_dot, 6.))
                    .child(mode_text),
            )
            .when(!compact, |s| {
                s.child(
                    h_flex()
                        .items_center()
                        .gap(px(4.))
                        .child(icons::icon(icons::LOCK, 11., ink3()))
                        .child("本机直连"),
                )
            })
            .child(if self.state.mica_active {
                "Mica 云母"
            } else {
                "不透明底"
            })
            .into_any_element()
    }

    // ───────────────────────── 总览 ─────────────────────────

    fn overview_body(&self, cx: &mut Context<Self>, compact: bool) -> AnyElement {
        let selected_role = self
            .state
            .snapshot
            .devices
            .get(self.state.selected_device)
            .map(|d| d.role());
        // 默认（充电站 / 尚未读到设备）保持总览三栏仪表台；
        // 选中插座、手环、充电器或其它设备时，中间区域切到该设备的聚焦视图。
        let station_view = matches!(selected_role, None | Some(Role::Station));
        let center = if station_view {
            self.center(cx, compact)
        } else {
            self.device_focus(cx, compact, selected_role.unwrap_or(Role::Other))
        };
        let mut row = h_flex()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .gap(px(if compact { 8. } else { 10. }))
            .child(self.rail(cx, compact))
            .child(center);
        if !compact && station_view {
            row = row.child(self.right_column(cx));
        }
        row.into_any_element()
    }

    fn vitals(&self, cx: &mut Context<Self>, compact: bool) -> AnyElement {
        let snap = &self.state.snapshot;
        let station = self.state.station_w();
        let plug = self.state.plug_w();
        let total = self.state.total_w();
        let has_any = snap.station.is_some() || snap.plug.is_some();
        let series = self.overview_series();
        let series_cloud = series.cloud;
        let (st_series, pl_series, total_series) = (series.station, series.plug, series.total);
        let n = total_series.len();
        let live_mode = snap.live;
        let total_spark = if n >= 2 {
            total_series.clone()
        } else {
            vec![total; 12]
        };
        let station_spark = if st_series.len() >= 2 {
            st_series.clone()
        } else {
            vec![station; 12]
        };
        let plug_spark = if pl_series.len() >= 2 {
            pl_series.clone()
        } else {
            vec![plug; 12]
        };
        let total_bind = (n >= 2).then(|| self.chart_bind(cx, "chart-vital-total", total_spark.len()));
        let station_bind = (st_series.len() >= 2)
            .then(|| self.chart_bind(cx, "chart-vital-station", station_spark.len()));
        let plug_bind = (pl_series.len() >= 2)
            .then(|| self.chart_bind(cx, "chart-vital-plug", plug_spark.len()));

        let mut cells: Vec<AnyElement> = Vec::new();

        // 1 · 站 + 插座实时功率（不含 BLE 直连的 10 号 Ultra）
        let total_value = if has_any {
            format!("{:.1}", total)
        } else {
            "—".into()
        };
        let total_sub = if has_any {
            format!("充电站 {:.1} W · 插座 {:.1} W", station, plug)
        } else if self.state.loading {
            "正在读取设备数据…".into()
        } else {
            "等待设备数据".into()
        };
        cells.push(vital_cell(
            compact,
            1.12,
            orange(),
            true,
            "站 + 插座功率",
            "实时",
            h_flex()
                .items_end()
                .gap(px(4.))
                .child(big_number(
                    &total_value,
                    if compact { 26. } else { 31. },
                    1.16,
                    ink(),
                ))
                .child(unit_text("W", 13., ink2()))
                .into_any_element(),
            total_sub,
            {
                let tip_vals = total_spark.clone();
                let tip = move |i: usize| {
                    let v = tip_vals.get(i).copied().unwrap_or(0.0);
                    charts::ChartTip::single_colored(
                        series_time_label(i, tip_vals.len(), live_mode, series_cloud),
                        format!("{:.1} W", v),
                        orange(),
                    )
                };
                div()
                .absolute()
                .right(px(9.))
                .bottom(px(5.))
                .w(relative(0.29))
                .h(px(32.))
                .child(charts::sparkline(
                    "chart-vital-total",
                    total_spark,
                    orange(),
                    false,
                    total_bind,
                    charts::TipStyle::above_right(36.),
                    tip,
                ))
                .into_any_element()
            },
        ));

        // 2 · 设备在线
        let online = snap.online_count();
        let total_devices = snap.devices.len();
        let online_value: AnyElement = if total_devices == 0 {
            h_flex()
                .items_end()
                .gap(px(4.))
                .child(big_number("—", if compact { 26. } else { 31. }, 1.16, ink()))
                .child(unit_text("台", 13., ink2()))
                .into_any_element()
        } else {
            h_flex()
                .items_end()
                .gap(px(4.))
                .child(big_number(
                    &online.to_string(),
                    if compact { 26. } else { 31. },
                    1.16,
                    ink(),
                ))
                .child(
                    div()
                        .font_family(FONT_NUM)
                        .text_size(px(if compact { 20. } else { 24. }))
                        .font_weight(FontWeight::MEDIUM)
                        .line_height(relative(1.2))
                        .text_color(ink3())
                        .child("/"),
                )
                .child(big_number(
                    &total_devices.to_string(),
                    if compact { 26. } else { 31. },
                    1.16,
                    ink(),
                ))
                .child(unit_text("在线", 13., ink2()))
                .into_any_element()
        };
        // 每个在线设备一个点：按总览设备栏的优先顺序排，最多画 9 个（3×3），
        // 其余用 "+N" 标出；不再固定 2×2 只表示前 4 台。
        let dot_grid: AnyElement = if total_devices == 0 {
            div().into_any_element()
        } else {
            let order = model::overview_order(&snap.devices);
            let shown: Vec<bool> = order.iter().take(9).map(|&idx| snap.devices[idx].online).collect();
            let extra = snap.devices.len().saturating_sub(shown.len());
            let cols = if shown.len() <= 4 { 2 } else { 3 };
            let mut rows: Vec<AnyElement> = Vec::new();
            for chunk in shown.chunks(cols) {
                let mut r = h_flex().gap(px(4.));
                for &on in chunk {
                    r = r.child(dot_square(if on { okg() } else { rgba(0x00000038) }));
                }
                rows.push(r.into_any_element());
            }
            if extra > 0 {
                rows.push(
                    div()
                        .text_size(px(9.))
                        .line_height(relative(1.1))
                        .text_color(ink3())
                        .child(format!("+{extra} 台"))
                        .into_any_element(),
                );
            }
            v_flex().items_end().gap(px(4.)).children(rows).into_any_element()
        };
        let ble_connected = snap
            .charger
            .as_ref()
            .map(|c| c.ok && c.connected)
            .unwrap_or(false);
        cells.push(vital_cell(
            compact,
            0.82,
            okg(),
            false,
            "设备在线",
            &if total_devices == 0 {
                "—".to_string()
            } else {
                format!("{} 台", total_devices)
            },
            online_value,
            if total_devices == 0 {
                if let Some(e) = &snap.devices_error {
                    truncate_text(e, 18)
                } else {
                    "等待设备列表".into()
                }
            } else {
                if compact {
                    format!(
                        "设备{}在线 · BLE{}",
                        online,
                        if ble_connected { "已连接" } else { "未连接" }
                    )
                } else {
                    format!(
                        "{} · BLE {}",
                        snap.online_text(),
                        if ble_connected { "已连接" } else { "未连接" }
                    )
                }
            },
            div()
                .absolute()
                .right(px(14.))
                .bottom(px(12.))
                .child(dot_grid)
                .into_any_element(),
        ));

        // 3 · 充电站
        let station_opt = snap.station.as_ref();
        let station_value = if station_opt.is_some() {
            format!("{:.1}", station)
        } else {
            "—".into()
        };
        let station_sub = if station_opt.is_some() {
            let Some(s) = station_opt else {
                unreachable!()
            };
            // 统计**所有**真正在输出的端口（不再固定只看 C1 / USB-A）。
            // 一两个口时直接列口名；三个口以上用「N 口在输出」，避免撑到右侧 sparkline 上。
            let live_names: Vec<String> = s
                .ports
                .iter()
                .filter(|p| p.live)
                .map(|p| p.name.clone())
                .collect();
            let power_text = if live_names.is_empty() {
                if s.online || !snap.live {
                    "无端口在输出".to_string()
                } else {
                    "设备离线".to_string()
                }
            } else if live_names.len() <= 2 {
                live_names.join(" + ")
            } else {
                format!("{} 口在输出", live_names.len())
            };
            format!("{} · {}", power_text, self.state.scene().label())
        } else if let Some(e) = &snap.station_error {
            truncate_text(e, 20)
        } else {
            "等待充电站状态".into()
        };
        let live_ports = self.state.live_ports();
        let port_total = station_opt.map(|s| s.ports.len()).unwrap_or(0);
        cells.push(vital_cell(
            compact,
            1.0,
            cy(),
            false,
            "充电站",
            &if station_opt.is_some() {
                format!("{} / {} 口", live_ports, port_total)
            } else {
                "—".into()
            },
            h_flex()
                .items_end()
                .gap(px(4.))
                .child(big_number(
                    &station_value,
                    if compact { 26. } else { 31. },
                    1.16,
                    ink(),
                ))
                .child(unit_text("W", 13., ink2()))
                .into_any_element(),
            station_sub,
            {
                let tip_vals = station_spark.clone();
                let tip = move |i: usize| {
                    let v = tip_vals.get(i).copied().unwrap_or(0.0);
                    charts::ChartTip::single_colored(
                        series_time_label(i, tip_vals.len(), live_mode, series_cloud),
                        format!("{:.1} W", v),
                        cy(),
                    )
                };
                div()
                .absolute()
                .right(px(9.))
                .bottom(px(5.))
                .w(relative(0.32))
                .h(px(32.))
                .child(charts::sparkline(
                    "chart-vital-station",
                    station_spark,
                    cy(),
                    false,
                    station_bind,
                    charts::TipStyle::above_right(36.),
                    tip,
                ))
                .into_any_element()
            },
        ));

        // 4 · 手环 · 今日
        let health = snap.health.as_ref();
        let steps_text = health
            .map(|h| h.today_steps.to_string())
            .unwrap_or_else(|| "—".into());
        cells.push(vital_cell(
            compact,
            1.0,
            rose(),
            false,
            "手环 · 今日",
            if snap.live { "健康云端" } else { "08:42 同步" },
            h_flex()
                .items_end()
                .gap(px(4.))
                .child(big_number(
                    &steps_text,
                    if compact { 26. } else { 31. },
                    1.16,
                    ink(),
                ))
                .child(unit_text("步", 13., ink2()))
                .into_any_element(),
            if health.is_some() {
                self.state.band_meta()
            } else if let Some(e) = &snap.health_error {
                truncate_text(e, 20)
            } else {
                "等待健康数据".into()
            },
            {
                let band_pts: Vec<(String, f32)> = health
                    .map(|h| {
                        h.steps_series
                            .iter()
                            .rev()
                            .take(14)
                            .rev()
                            .cloned()
                            .collect::<Vec<_>>()
                    })
                    .filter(|v| v.len() >= 2)
                    .unwrap_or_default();
                let band_spark: Vec<f32> = if band_pts.len() >= 2 {
                    band_pts.iter().map(|(_, v)| *v).collect()
                } else {
                    vec![0.0; 12]
                };
                let band_bind = (band_pts.len() >= 2)
                    .then(|| self.chart_bind(cx, "chart-vital-band", band_spark.len()));
                let tip_pts = band_pts.clone();
                let tip = move |i: usize| {
                    let (label, v) = tip_pts
                        .get(i)
                        .cloned()
                        .unwrap_or_else(|| (String::new(), 0.0));
                    charts::ChartTip::single_colored(
                        label,
                        format!("{} 步", model::fmt_int(v.round().max(0.0) as u64)),
                        rose(),
                    )
                };
                div()
                .absolute()
                .right(px(9.))
                .bottom(px(5.))
                .w(relative(0.32))
                .h(px(32.))
                .child(charts::sparkline(
                    "chart-vital-band",
                    band_spark,
                    rose(),
                    true,
                    band_bind,
                    charts::TipStyle::above_right(36.),
                    tip,
                ))
                .into_any_element()
            },
        ));

        // 5 · 插座
        let plug_opt = snap.plug.as_ref();
        let plug_value = if plug_opt.is_some() {
            format!("{:.1}", plug)
        } else {
            "—".into()
        };
        let plug_sub = if let Some(p) = plug_opt {
            format!("{:.1} V · {:.3} A", p.voltage, p.current)
        } else if let Some(e) = &snap.plug_error {
            truncate_text(e, 20)
        } else {
            "等待插座状态".into()
        };
        let plug_tip = if plug_opt.is_some() {
            format!("开关 {}", if self.state.plug_on() { "开" } else { "关" })
        } else {
            "—".into()
        };
        cells.push(vital_cell(
            compact,
            1.0,
            am(),
            false,
            "插座",
            &plug_tip,
            h_flex()
                .items_end()
                .gap(px(4.))
                .child(big_number(
                    &plug_value,
                    if compact { 26. } else { 31. },
                    1.16,
                    ink(),
                ))
                .child(unit_text("W", 13., ink2()))
                .into_any_element(),
            plug_sub,
            {
                let tip_vals = plug_spark.clone();
                let tip = move |i: usize| {
                    let v = tip_vals.get(i).copied().unwrap_or(0.0);
                    charts::ChartTip::single_colored(
                        series_time_label(i, tip_vals.len(), live_mode, series_cloud),
                        format!("{:.1} W", v),
                        am(),
                    )
                };
                div()
                .absolute()
                .right(px(9.))
                .bottom(px(5.))
                .w(relative(0.32))
                .h(px(32.))
                .child(charts::sparkline(
                    "chart-vital-plug",
                    plug_spark,
                    am(),
                    false,
                    plug_bind,
                    charts::TipStyle::above_right(36.),
                    tip,
                ))
                .into_any_element()
            },
        ));

        h_flex()
            .h(px(if compact { 88. } else { 104. }))
            .w_full()
            .flex_none()
            .rounded(px(11.))
            .border_1()
            .border_color(line())
            .bg(card())
            .overflow_hidden()
            .children(cells)
            .into_any_element()
    }

    /// 总览/能源页共用的主图序列：
    /// - 演示模式：按当前演示状态缩放的合成波形（关端口 / 关插座时曲线同步下降，不会与顶部数字脱节）；
    /// - 真实模式：只有充电站与插座**两边**都有云端 30 分钟历史时才返回 `cloud = true`；
    ///   否则整张主图退回本机采样（`cloud = false`），不会把本机回退序列标成云端历史。
    fn overview_series(&self) -> OverviewSeries {
        let snap = &self.state.snapshot;
        if !snap.live {
            let st_raw = charts::station_series();
            let pl_raw = charts::plug_series();
            let st_mean = mean(&st_raw).max(0.001);
            let pl_mean = mean(&pl_raw).max(0.001);
            let st_target = self.state.station_w();
            let pl_target = if self.state.plug_on() {
                self.state.plug_w()
            } else {
                0.0
            };
            let st: Vec<f32> = st_raw.iter().map(|v| v * st_target / st_mean).collect();
            let pl: Vec<f32> = pl_raw.iter().map(|v| v * pl_target / pl_mean).collect();
            let total: Vec<f32> = st.iter().zip(pl.iter()).map(|(a, b)| a + b).collect();
            return OverviewSeries { station: st, plug: pl, total, cloud: false };
        }
        if let Some((st, pl, total)) = self.state.main_cloud_series() {
            return OverviewSeries { station: st, plug: pl, total, cloud: true };
        }
        // 本机采样回退：按真实采样点数绘制，图表会以「本机采样」标注。
        let st = snap.station_history.clone();
        if st.len() < 2 {
            return OverviewSeries { station: vec![], plug: vec![], total: vec![], cloud: false };
        }
        let n = st.len();
        let plug_fit: Vec<f32> = if snap.plug_history.len() >= 2 {
            resample(&snap.plug_history, n)
        } else {
            let p = if self.state.plug_on() { self.state.plug_w() } else { 0.0 };
            vec![p; n]
        };
        let total: Vec<f32> = st.iter().zip(plug_fit.iter()).map(|(a, b)| a + b).collect();
        OverviewSeries { station: st, plug: plug_fit, total, cloud: false }
    }

    /// 插座卡片 / 插座聚焦视图自己的序列与来源：云端可用就用云端 30 格，
    /// 否则返回本机采样（可能少于 2 点，由调用方决定是否画图）。
    fn plug_curve(&self) -> (Vec<f32>, bool) {
        let snap = &self.state.snapshot;
        if !snap.live {
            return (self.overview_series().plug, false);
        }
        if let Some(cloud) = self.state.plug_cloud_series() {
            return (cloud, true);
        }
        (snap.plug_history.clone(), false)
    }

    fn rail(&self, cx: &mut Context<Self>, compact: bool) -> AnyElement {
        let snap = &self.state.snapshot;
        let mut devices: Vec<AnyElement> = Vec::new();
        // 总览设备栏优先展示仪表台里的四类角色设备（充电站/插座/手环/充电器），
        // 手机、灯等其它设备留给「设备」页；真实账号设备多于 4 台时仍然如此。
        for idx in model::overview_order(&snap.devices).into_iter().take(4) {
            let d = &snap.devices[idx];
            let role = d.role();
            let (image, contain) = role_asset(role);
            let tone = role_tone(role);
            let selected = idx == self.state.selected_device;
            let (meta, value, unit) = self.device_reading(d);
            devices.push(
                div()
                    .id(("rail-device", idx))
                    .w_full()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                        if this.state.selected_device != idx {
                            this.stop_camera_preview();
                            this.state.selected_device = idx;
                            this.ensure_selected_generic();
                            this.ensure_camera_selected();
                            cx.notify();
                        }
                    }))
                    .child(device_row(
                        compact,
                        selected,
                        image,
                        contain,
                        &d.name,
                        &d.model,
                        &meta,
                        tone,
                        &value,
                        &unit,
                    ))
                    .into_any_element(),
            );
        }

        let empty: AnyElement = if snap.devices.is_empty() {
            v_flex()
                .px(px(14.))
                .py(px(18.))
                .gap(px(6.))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(ink2())
                        .child(if self.state.loading {
                            "正在读取设备列表…"
                        } else {
                            "还没有设备数据"
                        }),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .line_height(relative(1.55))
                        .text_color(ink3())
                        .child(
                            snap.devices_error
                                .clone()
                                .unwrap_or_else(|| "登录后会从云端读取设备；也可以在登录页查看演示快照。".into()),
                        ),
                )
                .into_any_element()
        } else {
            div().into_any_element()
        };

        let extra = snap.devices.len().saturating_sub(4);
        panel()
            .w(px(if compact { 224. } else { 264. }))
            .h_full()
            .flex_none()
            .child(
                h_flex()
                    .h(px(if compact { 36. } else { 40. }))
                    .flex_none()
                    .items_center()
                    .gap(px(7.))
                    .px(px(if compact { 11. } else { 14. }))
                    .border_b_1()
                    .border_color(line())
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("我的设备"),
                    )
                    .child(
                        div()
                            .px(px(5.))
                            .rounded(px(4.))
                            .bg(hover())
                            .font_family(FONT_MONO)
                            .text_size(px(10.))
                            .line_height(relative(1.6))
                            .text_color(ink3())
                            .child(snap.devices.len().to_string()),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(ink3())
                            .child("点击切换"),
                    ),
            )
            .child(
                v_flex()
                    .p(px(if compact { 5. } else { 7. }))
                    .pt(px(if compact { 6. } else { 8. }))
                    .pb(px(4.))
                    .gap(px(if compact { 3. } else { 4. }))
                    .children(devices)
                    .when(snap.devices.is_empty(), |s| s.child(empty))
                    .when(extra > 0, |s| {
                        s.child(
                            div()
                                .px(px(8.))
                                .pt(px(3.))
                                .text_size(px(11.))
                                .text_color(ink3())
                                .child(format!("另有 {extra} 台设备 · 到「设备」页查看")),
                        )
                    }),
            )
            .child(div().flex_1())
            .child(self.session_block(compact))
            .into_any_element()
    }

    fn device_reading(&self, d: &model::DeviceRecord) -> (String, String, String) {
        let live = self.state.snapshot.live;
        match d.role() {
            Role::Station => {
                let meta = if live {
                    if let Some(s) = &self.state.snapshot.station {
                        format!("云端 MIoT · {}/{} 口", s.live_ports(), s.ports.len())
                    } else if !d.online {
                        "离线 · 等待设备上线".into()
                    } else {
                        "云端 MIoT · 等待状态".into()
                    }
                } else {
                    format!("云端 MIoT · {}/4 口", self.state.live_ports())
                };
                let (v, u) = if self.state.snapshot.station.is_some() {
                    (format!("{:.1}", self.state.station_w()), "W".into())
                } else {
                    ("—".into(), "W".into())
                };
                (meta, v, u)
            }
            Role::Plug => {
                let meta = if live {
                    if self.state.snapshot.plug.is_some() {
                        format!(
                            "云端 MIoT · 开关{}",
                            if self.state.plug_on() { "开" } else { "关" }
                        )
                    } else {
                        "云端 MIoT · 等待状态".into()
                    }
                } else {
                    format!(
                        "云端 MIoT · 开关{}",
                        if self.state.plug_on() { "开" } else { "关" }
                    )
                };
                let (v, u) = if self.state.snapshot.plug.is_some() {
                    (format!("{:.1}", self.state.plug_w()), "W".into())
                } else {
                    ("—".into(), "W".into())
                };
                (meta, v, u)
            }
            Role::Band => {
                let meta = if live {
                    if self.state.snapshot.health.is_some() {
                        format!("健康云端 · {} 步", self.state.band_steps())
                    } else {
                        "健康云端 · 等待同步".into()
                    }
                } else {
                    "云端健康 · 08:42".into()
                };
                let (v, u) = if self.state.snapshot.health.is_some() {
                    (self.state.band_steps().to_string(), "步".into())
                } else {
                    ("—".into(), "步".into())
                };
                (meta, v, u)
            }
            Role::Charger => {
                let c = self.state.snapshot.charger.as_ref();
                let meta = if let Some(c) = c {
                    if c.ok && c.connected {
                        format!("BLE 直连 · {}/{} 口", c.active_ports, c.total_ports)
                    } else {
                        "BLE 直连 · 未连接".into()
                    }
                } else if live {
                    "BLE 直连 · 等待探测".into()
                } else {
                    "BLE 直连 · 0/4 口".into()
                };
                let (v, u) = if let Some(c) = c.filter(|c| c.ok && c.connected) {
                    (format!("{:.1}", c.total_power), "W".into())
                } else if !live {
                    ("0.0".into(), "W".into())
                } else {
                    ("—".into(), "W".into())
                };
                (meta, v, u)
            }
            Role::Camera | Role::Other => (d.place(), "—".into(), String::new()),
        }
    }

    fn session_block(&self, compact: bool) -> AnyElement {
        let s = &self.state.settings;
        let live = self.state.snapshot.live;
        let mut rows: Vec<(&str, String, bool)> = Vec::new();
        if live {
            rows.push((
                "自动恢复登录",
                if s.auto_restore { "已开启" } else { "已关闭" }.into(),
                s.auto_restore,
            ));
            if !compact {
                rows.push(("当前会话", "本机直连".into(), false));
            }
            rows.push(("数据路径", "直连小米账号 / MIoT".into(), false));
            // 会话落盘状态从真实 session.json 读取，不再由设置开关推断；
            // 「闲置锁定」GPUI 版尚未接入，不再作为生效中的安全项展示。
            let file = self.state.session_file;
            if file.saved {
                rows.push((
                    "会话存储",
                    if file.encrypted {
                        "已保存 · DPAPI 加密"
                    } else {
                        "已保存 · 明文 JSON"
                    }
                    .into(),
                    file.encrypted,
                ));
            } else {
                rows.push(("会话存储", "当前未写入本机".into(), false));
            }
        } else {
            rows.push(("登录状态", "演示快照 · 未连接账号".into(), false));
            rows.push(("会话存储", "演示模式不读写账号数据".into(), false));
            rows.push(("数据路径", "演示快照 / 未连接账号".into(), false));
        }
        let mut children: Vec<AnyElement> = Vec::new();
        children.push(
            h_flex()
                .items_center()
                .justify_between()
                .mb(px(1.))
                .child(
                    div()
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(ink2())
                        .child("会话与安全"),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(ink3())
                        .child(if live { "真实会话" } else { "演示" }),
                )
                .into_any_element(),
        );
        for (label, value, ok) in rows {
            children.push(
                h_flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(if compact { 11.5 } else { 12. }))
                            .text_color(ink3())
                            .whitespace_nowrap()
                            .child(label),
                    )
                    .child(
                        div()
                            .text_size(px(if compact { 11.5 } else { 12. }))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if ok { okg() } else { ink2() })
                            .whitespace_nowrap()
                            .child(value),
                    )
                    .into_any_element(),
            );
        }
        v_flex()
            .flex_none()
            .gap(px(if compact { 5. } else { 7. }))
            .px(px(if compact { 11. } else { 13. }))
            .pt(px(if compact { 8. } else { 10. }))
            .pb(px(if compact { 8. } else { 11. }))
            .border_t_1()
            .border_color(line())
            .children(children)
            .into_any_element()
    }

    fn center(&self, cx: &mut Context<Self>, compact: bool) -> AnyElement {
        v_flex()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .gap(px(if compact { 8. } else { 10. }))
            .child(self.flow_card(cx, compact))
            .child(self.chart_card(cx, compact))
            .into_any_element()
    }

    pub(crate) fn flow_card(&self, cx: &mut Context<Self>, compact: bool) -> AnyElement {
        let snap = &self.state.snapshot;
        let live_mode = snap.live;
        let station = snap.station.as_ref();

        let Some(station) = station else {
            let msg = if self.state.loading {
                "正在读取充电站状态…".to_string()
            } else {
                snap.station_error
                    .clone()
                    .unwrap_or_else(|| "没有找到充电站设备".into())
            };
            return panel()
                .h(px(if compact { 292. } else { 332. }))
                .flex_none()
                .px(px(16.))
                .pt(px(13.))
                .pb(px(12.))
                .child(
                    h_flex()
                        .items_start()
                        .justify_between()
                        .child(
                            v_flex()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(px(13.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child("充电站 · 功率分配"),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(ink3())
                                        .child("云端 MIoT"),
                                ),
                        )
                        .when(true, |s| s),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(px(14.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(ink2())
                                .child("充电站数据不可用"),
                        )
                        .child(
                            div()
                                .w(px(380.))
                                .text_size(px(12.))
                                .line_height(relative(1.55))
                                .text_color(ink3())
                                .child(msg),
                        )
                        .child(
                            action_button("station-retry", "重新读取", false).on_click(
                                cx.listener(|this, _: &ClickEvent, _window, cx| {
                                    this.refresh(cx);
                                }),
                            ),
                        ),
                )
                .into_any_element();
        };

        // ── 场景分段 ──
        let station_enabled = self.state.station_controls_enabled();
        let mut seg_children: Vec<AnyElement> = Vec::new();
        for (i, scene) in Scene::ALL.iter().enumerate() {
            let scene = *scene;
            let active = self.state.scene() == scene;
            seg_children.push(
                div()
                    .id(("scene", i))
                    .h(px(23.))
                    .px(px(9.))
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(station_enabled, |s| s.cursor_pointer())
                    .when(!station_enabled, |s| s.opacity(0.45))
                    .text_size(px(11.5))
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(if active { ink() } else { ink2() })
                    .when(active, |s| s.bg(card_solid()))
                    .when(station_enabled, |s| s.hover(|s| s.bg(card_solid())))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                        let live = this.state.snapshot.live;
                        // 离线 / 数据未加载 / 上一次写入仍在回读时不允许再发写请求。
                        if !this.state.station_controls_enabled() {
                            return;
                        }
                        if this.state.scene() != scene {
                            this.state.set_scene(scene);
                            if live {
                                this.state.station_busy = true;
                                this.backend.send(Cmd::StationSetScene { scene });
                            }
                        }
                        cx.notify();
                    }))
                    .child(scene.label())
                    .into_any_element(),
            );
        }
        let seg = h_flex()
            .items_center()
            .gap(px(1.))
            .p(px(2.))
            .rounded(px(7.))
            .bg(rgba(0x0000000B))
            .children(seg_children);

        // ── 端口卡 ──
        let mut port_cards: Vec<AnyElement> = Vec::new();
        for i in 0..4 {
            let fallback = StationPort {
                index: i,
                name: ["C1", "C2", "C3", "USB-A"][i].into(),
                switch_on: false,
                live: false,
                watt: 0.0,
                volt: None,
                amp: None,
                proto: String::new(),
            };
            let p = station.ports.get(i).unwrap_or(&fallback);
            let on = p.switch_on;
            let live = p.live;
            let w = if live { p.watt } else { 0.0 };
            let accent = if i == 3 { okg() } else { cy() };
            let accent_line = if i == 3 { green_line() } else { cy_line() };
            let tint = if i == 3 {
                rgba(0x1F9D5512)
            } else {
                rgba(0x0A8BBD13)
            };
            let card_bg = if live {
                tint
            } else if on {
                rgba(0xF0EEE799)
            } else {
                rgba(0xFFFFFF8C)
            };
            let state_text = if live {
                "输出中"
            } else if on {
                "启用 · 空载"
            } else {
                "空闲"
            };
            let frac = p.load_frac(station.total_power);
            let proto_color = if live { accent } else { ink3() };
            let proto_line = if live {
                if i == 3 { green_line() } else { rgba(0x0A8BBD40) }
            } else {
                line()
            };
            let proto_bg = if live {
                if i == 3 { green_soft() } else { cy_soft() }
            } else {
                rgba(0x00000000)
            };
            let proto_text = p.proto_text();
            let metric_text = p.metric_text();
            let port_name = p.name.clone();
            port_cards.push(
                v_flex()
                    .flex_1()
                    .min_w(px(0.))
                    .rounded(px(9.))
                    .border_1()
                    .border_color(if live { accent_line } else { line() })
                    .bg(card_bg)
                    .px(px(if compact { 8. } else { 10. }))
                    .pt(px(if compact { 8. } else { 9. }))
                    .pb(px(if compact { 7. } else { 8. }))
                    .child(
                        h_flex()
                            .h(px(20.))
                            .items_center()
                            .justify_between()
                            .gap(px(4.))
                            .child(
                                div()
                                    .font_family(FONT_MONO)
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(ink2())
                                    .whitespace_nowrap()
                                    .child(port_name),
                            )
                            .child(
                                div()
                                    .px(px(4.))
                                    .rounded(px(4.))
                                    .border_1()
                                    .border_color(proto_line)
                                    .bg(proto_bg)
                                    .font_family(FONT_MONO)
                                    .text_size(px(9.5))
                                    .line_height(relative(1.55))
                                    .text_color(proto_color)
                                    .whitespace_nowrap()
                                    .child(proto_text),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_end()
                            .gap(px(3.))
                            .mt(px(5.))
                            .child(
                                div()
                                    .font_family(FONT_NUM)
                                    .text_size(px(if compact { 22. } else { 25. }))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .line_height(relative(1.1))
                                    .text_color(if live { ink() } else { ink3() })
                                    .child(format!("{:.1}", w)),
                            )
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .line_height(relative(1.6))
                                    .text_color(ink2())
                                    .child("W"),
                            ),
                    )
                    .child(
                        div()
                            .mt(px(3.))
                            .font_family(FONT_MONO)
                            .text_size(px(10.5))
                            .text_color(ink3())
                            .whitespace_nowrap()
                            .child(metric_text),
                    )
                    .child(
                        div()
                            .h(px(3.))
                            .w_full()
                            .mt(px(if compact { 6. } else { 9. }))
                            .rounded(px(2.))
                            .bg(rgba(0x0000000F))
                            .overflow_hidden()
                            .child(
                                div()
                                    .h(px(3.))
                                    .w(relative(frac))
                                    .rounded(px(2.))
                                    .bg(accent),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .justify_between()
                            .mt(px(if compact { 6. } else { 8. }))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .font_weight(if live {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::NORMAL
                                    })
                                    .text_color(if live { accent } else { ink3() })
                                    .child(state_text),
                            )
                            .child(
                                div()
                                    .id(("port-switch", i))
                                    .when(station_enabled, |s| s.cursor_pointer())
                                    .when(!station_enabled, |s| s.opacity(0.45))
                                    .rounded(px(9.))
                                    .on_click(cx.listener(
                                        move |this, _: &ClickEvent, _window, cx| {
                                            let live = this.state.snapshot.live;
                                            if !this.state.station_controls_enabled() {
                                                return;
                                            }
                                            let next_on = !this.state.port_switch(i);
                                            this.state.toggle_port_local(i);
                                            if live && this.state.snapshot.station.is_some() {
                                                this.state.station_busy = true;
                                                this.backend.send(Cmd::StationSetPort {
                                                    index: i,
                                                    on: next_on,
                                                });
                                            }
                                            cx.notify();
                                        },
                                    ))
                                    .child(switch_visual(on, accent)),
                            ),
                    )
                    .into_any_element(),
            );
        }

        let station_total = station.total_power;
        let scene = self.state.scene();
        let live_ports = station.live_ports();
        let port_count = station.ports.len();
        let sub_title = if live_mode {
            format!("{} · {}", station.name, station.model)
        } else {
            "酷态科桌面充电站显示屏 · njcuk.enstor.ap01".to_string()
        };
        let offline_note = if live_mode && !station.online {
            " · 离线"
        } else {
            ""
        };

        panel()
            .h(px(if compact { 292. } else { 332. }))
            .flex_none()
            .px(px(if compact { 12. } else { 16. }))
            .pt(px(if compact { 10. } else { 13. }))
            .pb(px(if compact { 9. } else { 12. }))
            .child(
                h_flex()
                    .items_start()
                    .justify_between()
                    .gap(px(12.))
                    .flex_none()
                    .child(
                        v_flex()
                            .gap(px(2.))
                            .min_w(px(0.))
                            .child(
                                div()
                                    .text_size(px(13.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("充电站 · 功率分配"),
                            )
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .text_size(px(12.))
                                    .text_color(ink3())
                                    .child(sub_title)
                                    .when(!offline_note.is_empty(), |s| {
                                        s.child(
                                            div()
                                                .text_color(am())
                                                .child(offline_note.to_string()),
                                        )
                                    }),
                            ),
                    )
                    .child(seg),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h(px(0.))
                    .mt(px(if compact { 4. } else { 6. }))
                    .w_full()
                    .child(
                        v_flex()
                            .w(px(if compact { 152. } else { 196. }))
                            .flex_none()
                            .pr(px(if compact { 10. } else { 13. }))
                            .justify_center()
                            .border_r_1()
                            .border_color(line())
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(ink3())
                                    .child("实时总输出"),
                            )
                            .child(
                                h_flex()
                                    .items_end()
                                    .gap(px(5.))
                                    .mt(px(1.))
                                    .child(big_number(
                                        &format!("{:.1}", station_total),
                                        if compact { 40. } else { 51. },
                                        1.08,
                                        ink(),
                                    ))
                                    .child(
                                        div()
                                            .text_size(px(if compact { 13. } else { 15. }))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .line_height(relative(1.6))
                                            .text_color(ink2())
                                            .child("W"),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(if compact { 4. } else { 6. }))
                                    .mt(px(2.))
                                    .child(dot(cy(), 6.))
                                    .child(
                                        div()
                                            .text_size(px(if compact { 11. } else { 12. }))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(ink2())
                                            .whitespace_nowrap()
                                            .child(format!(
                                                "{} / {} 口在输出",
                                                live_ports, port_count
                                            )),
                                    )
                                    .when(!compact, |s| {
                                        s.child(div().text_size(px(12.)).text_color(ink3()).child("·"))
                                            .child(
                                                div()
                                                    .text_size(px(12.))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(ink2())
                                                    .child(scene.label()),
                                            )
                                    }),
                            )
                            .child(
                                div()
                                    .mt(px(if compact { 5. } else { 8. }))
                                    .w(px(if compact { 136. } else { 176. }))
                                    .text_size(px(if compact { 11. } else { 11.5 }))
                                    .line_height(relative(1.55))
                                    .text_color(ink3())
                                    .child(scene.note()),
                            ),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.))
                            .pl(px(if compact { 10. } else { 14. }))
                            .justify_center()
                            .child(
                                h_flex()
                                    .items_center()
                                    .w_full()
                                    .child(dot(cy(), 6.))
                                    .child(
                                        div()
                                            .h(px(1.))
                                            .flex_1()
                                            .ml(px(4.))
                                            .bg(rgba(0x0A8BBD3D)),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .gap(px(if compact { 6. } else { 8. }))
                                    .mt(px(6.))
                                    .w_full()
                                    .children(port_cards),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .mt(px(if compact { 5. } else { 8. }))
                    .pt(px(if compact { 5. } else { 8. }))
                    .border_t_1()
                    .border_color(line())
                    .child(
                        h_flex()
                            .id("screen-settings-open")
                            .items_center()
                            .gap(px(5.))
                            .min_w(px(0.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(|s| s.bg(hover()))
                            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                this.state.screen_panel = true;
                                cx.notify();
                            }))
                            .child(dot(cy(), 6.))
                            .child(
                                div()
                                    .text_size(px(if compact { 11. } else { 11.5 }))
                                    .text_color(ink3())
                                    .whitespace_nowrap()
                                    .truncate()
                                    .child(station.screen_note.clone()),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(if compact { 10.5 } else { 11. }))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(cy())
                                    .whitespace_nowrap()
                                    .child("调整 ›"),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(4.))
                            .flex_none()
                            .child(div().text_size(px(11.5)).text_color(ink3()).child("固件"))
                            .child(
                                div()
                                    .font_family(FONT_MONO)
                                    .text_size(px(10.))
                                    .text_color(ink2())
                                    .child(if station.firmware.is_empty() {
                                        "—".to_string()
                                    } else {
                                        station.firmware.clone()
                                    }),
                            ),
                    ),
            )
            .into_any_element()
    }

    pub(crate) fn chart_card(&self, cx: &mut Context<Self>, compact: bool) -> AnyElement {
        let live = self.state.snapshot.live;
        let series = self.overview_series();
        let cloud_mode = series.cloud;
        let (st, pl, total) = (series.station, series.plug, series.total);
        let has_data = total.len() >= 2;
        let peak = total.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
        let avg = if total.is_empty() {
            0.0
        } else {
            total.iter().sum::<f32>() / total.len() as f32
        };
        let y_max = if !live {
            100.0
        } else {
            ((peak.max(25.0) * 1.15 / 25.0).ceil() * 25.0).max(50.0)
        };
        let labels: Vec<String> = if compact {
            vec![
                format_axis(y_max),
                format_axis(y_max * 0.5),
                "0".into(),
            ]
        } else {
            vec![
                format_axis(y_max),
                format_axis(y_max * 0.75),
                format_axis(y_max * 0.5),
                format_axis(y_max * 0.25),
                "0".into(),
            ]
        };
        let y_axis = v_flex()
            .w(px(42.))
            .h_full()
            .flex_none()
            .items_end()
            .justify_between()
            .pr(px(6.))
            .pb(px(if compact { 10. } else { 15. }))
            .font_family(FONT_MONO)
            .text_size(px(9.5))
            .line_height(relative(1.2))
            .text_color(ink3())
            .whitespace_nowrap()
            .children(labels.into_iter().map(|l| div().child(l)));

        let plot: AnyElement = if has_data {
            let bind = self.chart_bind(cx, "chart-main", total.len());
            let tip_st = st.clone();
            let tip_pl = pl.clone();
            let tip_total = total.clone();
            charts::main_chart(
                "chart-main",
                st,
                pl,
                total.clone(),
                y_max,
                Some(bind),
                charts::TipStyle::follow(),
                move |i| {
                    let at = |v: &Vec<f32>| v.get(i).copied().unwrap_or(0.0);
                    charts::ChartTip::rows(
                        series_time_label(i, tip_total.len(), live, cloud_mode),
                        vec![
                            charts::TipRow::new(
                                Some(ink3()),
                                Some("合计".into()),
                                format!("{:.1} W", at(&tip_total)),
                            ),
                            charts::TipRow::new(
                                Some(cy()),
                                Some("充电站".into()),
                                format!("{:.1} W", at(&tip_st)),
                            ),
                            charts::TipRow::new(
                                Some(am()),
                                Some("插座".into()),
                                format!("{:.1} W", at(&tip_pl)),
                            ),
                        ],
                    )
                },
            )
        } else {
            v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap(px(3.))
                .child(
                    div()
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(ink2())
                        .child(if self.state.loading {
                            "正在读取真实采样…"
                        } else {
                            "曲线采样中"
                        }),
                )
                .child(
                    div()
                        .max_w(px(360.))
                        .text_size(px(11.))
                        .line_height(relative(1.5))
                        .text_color(ink3())
                        .text_center()
                        .child(
                            self.state
                                .snapshot
                                .power_history_error
                                .clone()
                                .map(|e| format!("云端功率历史读取失败：{e}"))
                                .unwrap_or_else(|| {
                                    "正在读取云端功率历史；没有历史时按本机采样累积".into()
                                }),
                        ),
                )
                .into_any_element()
        };

        let x_labels: Vec<String> = if live && cloud_mode {
            vec!["−30 分".into(), "−22 分".into(), "−15 分".into(), "−7 分".into(), "现在".into()]
        } else if live {
            vec![
                "最早采样".into(),
                String::new(),
                String::new(),
                String::new(),
                "最新采样".into(),
            ]
        } else {
            vec![
                "11:34".into(),
                "11:41".into(),
                "11:49".into(),
                "11:56".into(),
                "12:04".into(),
            ]
        };
        let samples = if !live {
            format!("{} 点", total.len())
        } else if has_data {
            if cloud_mode {
                format!("{} 格", total.len())
            } else {
                format!("{} 点", total.len())
            }
        } else {
            "0 点".to_string()
        };
        let samples_label = if cloud_mode { "时间格" } else { "采样点" };
        let title = if live && !cloud_mode {
            "本机采样功率"
        } else {
            "近 30 分钟功率"
        };
        let avg_label = if live && !cloud_mode {
            "采样均值"
        } else {
            "30 分钟均值"
        };

        panel()
            .flex_1()
            .min_h(px(0.))
            .px(px(if compact { 12. } else { 16. }))
            .pt(px(if compact { 9. } else { 13. }))
            .pb(px(if compact { 6. } else { 9. }))
            .child(
                h_flex()
                    .items_start()
                    .justify_between()
                    .gap(px(12.))
                    .flex_none()
                    .child(
                        v_flex()
                            .gap(px(2.))
                            .min_w(px(0.))
                            .child(
                                div()
                                    .text_size(px(13.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .when(!compact, |s| {
                                s.child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(ink3())
                                        .child(if !live {
                                            "本地采样 · 演示数据 · 5 秒一帧"
                                        } else if cloud_mode {
                                            "云端历史 · 近 30 分钟 · 每分钟一格"
                                        } else {
                                            "本机采样 · 非云端历史 · 按真实采样点累积"
                                        }),
                                )
                            }),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(if compact { 8. } else { 12. }))
                            .pt(px(3.))
                            .flex_none()
                            .child(legend_item(ink3(), "站 + 插座合计"))
                            .child(legend_item(cy(), "充电站"))
                            .child(legend_item(am(), "插座")),
                    ),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h(px(0.))
                    .mt(px(if compact { 2. } else { 6. }))
                    .w_full()
                    .child(y_axis)
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .min_w(px(0.))
                            .child(plot),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .justify_between()
                    .pl(px(42.))
                    .pt(px(if compact { 0. } else { 2. }))
                    .font_family(FONT_MONO)
                    .text_size(px(9.5))
                    .text_color(ink3())
                    .children(x_labels.into_iter().map(|l| div().child(l))),
            )
            .child(
                h_flex()
                    .flex_none()
                    .items_start()
                    .mt(px(if compact { 4. } else { 7. }))
                    .pt(px(if compact { 4. } else { 8. }))
                    .border_t_1()
                    .border_color(line())
                    .child(chart_stat(
                        "当前合计",
                        &if has_data {
                            format!("{:.1} W", self.state.total_w())
                        } else {
                            "—".into()
                        },
                        true,
                    ))
                    .when(!compact, |s| {
                        s.child(chart_stat(
                            avg_label,
                            &if has_data {
                                format!("{:.1} W", avg)
                            } else {
                                "—".into()
                            },
                            false,
                        ))
                    })
                    .child(chart_stat(
                        "峰值",
                        &if has_data {
                            format!("{:.1} W", peak)
                        } else {
                            "—".into()
                        },
                        compact,
                    ))
                    .when(!compact, |s| {
                        s.child(chart_stat(samples_label, &samples, false))
                    }),
            )
            .into_any_element()
    }

    /// 总览设备栏选中非充电站设备时，中间区域的设备聚焦视图。
    fn device_focus(&self, cx: &mut Context<Self>, compact: bool, role: Role) -> AnyElement {
        let snap = &self.state.snapshot;
        let dev = snap.devices.get(self.state.selected_device);
        let name = dev.map(|d| d.name.clone()).unwrap_or_else(|| "设备".into());
        let subtitle = dev
            .map(|d| {
                let place = d.place();
                if place == "—" {
                    d.model.clone()
                } else {
                    format!("{} · {}", d.model, place)
                }
            })
            .unwrap_or_default();
        let online = dev.map(|d| d.online).unwrap_or(false);
        let (image, contain) = role_asset(role);
        let tone = role_tone(role);
        let page = role_page(role);
        let page_label = match page {
            Page::Energy => "打开能源页",
            Page::Health => "打开健康页",
            Page::Devices => "打开设备页",
            _ => "打开",
        };
        let thumb = div()
            .size(px(if compact { 38. } else { 44. }))
            .flex_none()
            .rounded(px(8.))
            .border_1()
            .border_color(line())
            .bg(device_tile())
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center();
        let thumb = if contain {
            thumb.child(
                img(image)
                    .size(px(if compact { 28. } else { 32. }))
                    .object_fit(ObjectFit::Contain),
            )
        } else {
            thumb.child(img(image).size_full().object_fit(ObjectFit::Cover))
        };
        let header = h_flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .w_full()
            .flex_none()
            .child(
                h_flex()
                    .items_center()
                    .gap(px(10.))
                    .min_w(px(0.))
                    .child(thumb)
                    .child(
                        v_flex()
                            .min_w(px(0.))
                            .gap(px(2.))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .min_w(px(0.))
                                    .child(
                                        div()
                                            .text_size(px(if compact { 16. } else { 18. }))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .truncate()
                                            .child(name),
                                    )
                                    .child(
                                        div()
                                            .px(px(6.))
                                            .py(px(1.5))
                                            .rounded(px(4.))
                                            .bg(hover())
                                            .text_size(px(10.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(tone)
                                            .child(role_name(role)),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(ink3())
                                    .truncate()
                                    .child(subtitle),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(8.))
                    .flex_none()
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(5.))
                            .child(dot(
                                if online { okg() } else { rgba(0x00000038) },
                                6.,
                            ))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(ink2())
                                    .child(if online { "在线" } else { "离线" }),
                            ),
                    )
                    .child(
                        action_button("focus-open-page", page_label, false).on_click(
                            cx.listener(move |this, _: &ClickEvent, _window, cx| {
                                this.state.go(page);
                                this.ensure_selected_generic();
                                cx.notify();
                            }),
                        ),
                    ),
            );

        let mut body: Vec<AnyElement> = Vec::new();
        match role {
            Role::Plug => {
                let plug = snap.plug.as_ref();
                let on = self.state.plug_on();
                let controls_enabled = self.state.plug_controls_enabled();
                let value = if plug.is_some() {
                    format!("{:.1}", self.state.plug_w())
                } else {
                    "—".into()
                };
                let sub = match plug {
                    Some(p) => format!(
                        "{:.1} V · {:.3} A · 累计 {:.3} kWh",
                        p.voltage,
                        p.current,
                        p.energy / 1000.0
                    ),
                    None => snap
                        .plug_error
                        .clone()
                        .unwrap_or_else(|| "等待插座状态…".into()),
                };
                let mut switch = div().id("focus-plug-switch").rounded(px(10.));
                if controls_enabled {
                    switch = switch.cursor_pointer();
                } else {
                    switch = switch.opacity(0.45);
                }
                let switch = switch
                    .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                        let live = this.state.snapshot.live;
                        // 没读到插座状态或上一次写入仍在回读时，真实会话不允许写。
                        if live && !this.state.plug_controls_enabled() {
                            return;
                        }
                        let next_on = !this.state.plug_on();
                        this.state.toggle_plug_local();
                        if live {
                            this.state.plug_busy = true;
                            this.backend.send(Cmd::PlugSet { on: next_on });
                        }
                        cx.notify();
                    }))
                    .child(switch_visual(on, am()));
                body.push(
                    h_flex()
                        .items_end()
                        .justify_between()
                        .w_full()
                        .flex_none()
                        .child(
                            v_flex()
                                .gap(px(2.))
                                .min_w(px(0.))
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(ink3())
                                        .child("实时功率"),
                                )
                                .child(
                                    h_flex()
                                        .items_end()
                                        .gap(px(4.))
                                        .child(big_number(
                                            &value,
                                            if compact { 40. } else { 56. },
                                            1.04,
                                            ink(),
                                        ))
                                        .child(unit_text("W", 14., ink2())),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(ink3())
                                        .truncate()
                                        .child(sub),
                                ),
                        )
                        .child(
                            v_flex()
                                .items_end()
                                .gap(px(5.))
                                .flex_none()
                                .child(switch)
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(if on && plug.is_some() { am() } else { ink3() })
                                        .child(if snap.live && plug.is_none() {
                                            "开关 · —"
                                        } else if on {
                                            "开关 · 开"
                                        } else {
                                            "开关 · 关"
                                        }),
                                ),
                        )
                        .into_any_element(),
                );
                let (v, a, e) = match plug {
                    Some(p) => (
                        format!("{:.1}", p.voltage),
                        format!("{:.3}", p.current),
                        format!("{:.3}", p.energy / 1000.0),
                    ),
                    None => ("—".into(), "—".into(), "—".into()),
                };
                let (hist, cloud_mode) = self.plug_curve();
                let sample_label = if cloud_mode { "云端记录" } else { "本机采样" };
                let sample_count = if cloud_mode {
                    format!("{}", snap.plug_cloud.len())
                } else {
                    format!("{}", hist.len())
                };
                body.push(
                    h_flex()
                        .gap(px(8.))
                        .w_full()
                        .flex_none()
                        .child(focus_stat("电压", &v, "V", am(), compact))
                        .child(focus_stat("电流", &a, "A", am(), compact))
                        .child(focus_stat("累计电量", &e, "kWh", am(), compact))
                        .child(focus_stat(sample_label, &sample_count, "点", ink3(), compact))
                        .into_any_element(),
                );
                let plug_plot = if hist.len() >= 2 {
                    Some(hist.clone())
                } else {
                    None
                };
                let plug_bind = plug_plot
                    .as_ref()
                    .map(|_| self.chart_bind(cx, "chart-focus-plug", hist.len()));
                let plug_tip = {
                    let vals = hist.clone();
                    let live = snap.live;
                    move |i: usize| {
                        let v = vals.get(i).copied().unwrap_or(0.0);
                        charts::ChartTip::single_colored(
                            series_time_label(i, vals.len(), live, cloud_mode),
                            format!("{:.1} W", v),
                            am(),
                        )
                    }
                };
                let (plot_title, plot_sub, plot_empty) = if cloud_mode {
                    (
                        "插座功率 · 云端历史",
                        format!(
                            "近 30 分钟 · {} 个上报点 · 每分钟一格",
                            snap.plug_cloud.len()
                        ),
                        "云端暂时没有插座功率历史，稍后自动刷新会再取",
                    )
                } else {
                    (
                        "插座功率 · 本机采样",
                        format!("{} 个采样点", hist.len()),
                        "刷新几次后，这里会绘制本机采样到的功率曲线",
                    )
                };
                body.push(focus_plot(
                    plot_title,
                    &plot_sub,
                    plug_plot,
                    am(),
                    false,
                    plot_empty,
                    compact,
                    "chart-focus-plug",
                    plug_bind,
                    plug_tip,
                ));
            }
            Role::Band => {
                let h = snap.health.as_ref();
                let steps_text = h
                    .map(|h| model::fmt_int(h.today_steps as u64))
                    .unwrap_or_else(|| "—".into());
                let sub = match h {
                    Some(h) => format!(
                        "最近心率 {} bpm · 睡眠 {} h · 体重 {} kg",
                        h.heart
                            .map(|v| format!("{:.0}", v))
                            .unwrap_or_else(|| "—".into()),
                        h.sleep_hours
                            .map(|v| format!("{:.1}", v))
                            .unwrap_or_else(|| "—".into()),
                        h.weight
                            .map(|v| format!("{:.1}", v))
                            .unwrap_or_else(|| "—".into()),
                    ),
                    None => snap
                        .health_error
                        .clone()
                        .unwrap_or_else(|| "等待健康数据…".into()),
                };
                body.push(
                    h_flex()
                        .items_end()
                        .justify_between()
                        .w_full()
                        .flex_none()
                        .child(
                            v_flex()
                                .gap(px(2.))
                                .min_w(px(0.))
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(ink3())
                                        .child("今日步数"),
                                )
                                .child(
                                    h_flex()
                                        .items_end()
                                        .gap(px(4.))
                                        .child(big_number(
                                            &steps_text,
                                            if compact { 40. } else { 56. },
                                            1.04,
                                            ink(),
                                        ))
                                        .child(unit_text("步", 14., ink2())),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(ink3())
                                        .truncate()
                                        .child(sub),
                                ),
                        )
                        .child(
                            v_flex()
                                .items_end()
                                .gap(px(2.))
                                .flex_none()
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(ink3())
                                        .child(if snap.live {
                                            "手环 · 健康云端"
                                        } else {
                                            "手环 · 演示快照"
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .text_color(ink3())
                                        .child(format!("近 {} 天", self.state.health_days)),
                                ),
                        )
                        .into_any_element(),
                );
                let days = self.state.health_days as usize;
                let mut steps_pts: Vec<(String, f32)> = h
                    .map(|h| {
                        h.steps_series
                            .iter()
                            .filter(|(_, v)| *v > 0.0)
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default();
                if steps_pts.len() > days {
                    steps_pts = steps_pts.split_off(steps_pts.len() - days);
                }
                let steps_vals: Vec<f32> = steps_pts.iter().map(|(_, v)| *v).collect();
                let heart = h
                    .and_then(|h| h.heart)
                    .map(|v| format!("{:.0}", v))
                    .unwrap_or_else(|| "—".into());
                let sleep = h
                    .and_then(|h| h.sleep_hours)
                    .map(|v| format!("{:.1}", v))
                    .unwrap_or_else(|| "—".into());
                let weight = h
                    .and_then(|h| h.weight)
                    .map(|v| format!("{:.1}", v))
                    .unwrap_or_else(|| "—".into());
                let records = format!("{}", steps_vals.len());
                body.push(
                    h_flex()
                        .gap(px(8.))
                        .w_full()
                        .flex_none()
                        .child(focus_stat("最近心率", &heart, "bpm", rose(), compact))
                        .child(focus_stat("最近睡眠", &sleep, "h", rose(), compact))
                        .child(focus_stat("体重", &weight, "kg", rose(), compact))
                        .child(focus_stat("记录天数", &records, "天", ink3(), compact))
                        .into_any_element(),
                );
                let plot_vals = if steps_vals.len() >= 2 {
                    Some(steps_vals.clone())
                } else {
                    None
                };
                let band_bind = plot_vals
                    .as_ref()
                    .map(|_| self.chart_bind(cx, "chart-focus-band", steps_pts.len()));
                let band_tip = {
                    let pts = steps_pts.clone();
                    move |i: usize| {
                        let (label, v) = pts
                            .get(i)
                            .cloned()
                            .unwrap_or_else(|| (String::new(), 0.0));
                        charts::ChartTip::single_colored(
                            label,
                            format!("{} 步", model::fmt_int(v.round().max(0.0) as u64)),
                            rose(),
                        )
                    }
                };
                body.push(focus_plot(
                    &format!("近 {} 天步数", self.state.health_days),
                    &format!("{} 天有记录", steps_vals.len()),
                    plot_vals,
                    rose(),
                    true,
                    "暂无步数记录 · 佩戴手环记录活动后会显示",
                    compact,
                    "chart-focus-band",
                    band_bind,
                    band_tip,
                ));
            }
            Role::Charger => {
                let c = snap.charger.as_ref();
                let value = c
                    .filter(|c| c.ok && c.connected)
                    .map(|c| format!("{:.1}", c.total_power))
                    .unwrap_or_else(|| "—".into());
                let connected = c.map(|c| c.ok && c.connected).unwrap_or(false);
                let sub = match c {
                    Some(c) => {
                        if c.connected {
                            format!(
                                "{} / {} 口在输出 · 固件 {}",
                                c.active_ports, c.total_ports, c.firmware
                            )
                        } else if !c.message.is_empty() {
                            c.message.clone()
                        } else {
                            "BLE 未连接".into()
                        }
                    }
                    None => snap
                        .charger_error
                        .clone()
                        .unwrap_or_else(|| "等待充电器状态…".into()),
                };
                body.push(
                    h_flex()
                        .items_end()
                        .justify_between()
                        .w_full()
                        .flex_none()
                        .child(
                            v_flex()
                                .gap(px(2.))
                                .min_w(px(0.))
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(ink3())
                                        .child("实时总功率"),
                                )
                                .child(
                                    h_flex()
                                        .items_end()
                                        .gap(px(4.))
                                        .child(big_number(
                                            &value,
                                            if compact { 40. } else { 56. },
                                            1.04,
                                            ink(),
                                        ))
                                        .child(unit_text("W", 14., ink2())),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(ink3())
                                        .truncate()
                                        .child(sub),
                                ),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(5.))
                                .flex_none()
                                .child(dot(
                                    if connected { okg() } else { rgba(0x00000038) },
                                    6.,
                                ))
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(ink2())
                                        .child(if connected {
                                            "BLE 已连接"
                                        } else {
                                            "BLE 未连接"
                                        }),
                                ),
                        )
                        .into_any_element(),
                );
                let (ports, fw, link) = match c {
                    Some(c) => (
                        format!("{} / {}", c.active_ports, c.total_ports),
                        if c.firmware.is_empty() {
                            "—".into()
                        } else {
                            c.firmware.clone()
                        },
                        if c.connected { "已连接" } else { "未连接" }.to_string(),
                    ),
                    None => ("—".into(), "—".into(), "—".into()),
                };
                body.push(
                    h_flex()
                        .gap(px(8.))
                        .w_full()
                        .flex_none()
                        .child(focus_stat("在输出口", &ports, "口", okg(), compact))
                        .child(focus_stat("蓝牙链路", &link, "", okg(), compact))
                        .child(focus_stat("固件", &fw, "", okg(), compact))
                        .child(focus_stat("设备来源", "BLE 直连", "", ink3(), compact))
                        .into_any_element(),
                );
                let hint = match c {
                    Some(c) if !c.message.is_empty() => c.message.clone(),
                    Some(_) => "10 号 Ultra 通过本机 BLE 直连读取；完整端口与功率信息见「能源」页".into(),
                    None => "等待 BLE 读取 10 号 Ultra".into(),
                };
                body.push(focus_plot(
                    "10 号 Ultra",
                    "本机 BLE 直连",
                    None,
                    okg(),
                    false,
                    &hint,
                    compact,
                    "chart-focus-charger",
                    None,
                    |_| charts::ChartTip::single("", ""),
                ));
            }
            _ => {
                let place = dev.map(|d| d.place()).unwrap_or_else(|| "—".into());
                let fw = dev
                    .map(|d| d.firmware.clone())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "—".into());
                let state_text = if online { "在线" } else { "离线" };
                body.push(
                    v_flex()
                        .gap(px(2.))
                        .w_full()
                        .flex_none()
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(ink3())
                                .child("设备状态"),
                        )
                        .child(
                            div()
                                .text_size(px(if compact { 30. } else { 38. }))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if online { okg() } else { ink3() })
                                .child(state_text),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(ink3())
                                .child("这台设备不在方向 01 仪表台的四类主设备里"),
                        )
                        .into_any_element(),
                );
                body.push(
                    h_flex()
                        .gap(px(8.))
                        .w_full()
                        .flex_none()
                        .child(focus_stat("类型", "其他设备", "", ink3(), compact))
                        .child(focus_stat("位置", &place, "", ink3(), compact))
                        .child(focus_stat("固件", &fw, "", ink3(), compact))
                        .child(focus_stat("数据来源", "云端 MIoT", "", ink3(), compact))
                        .into_any_element(),
                );
                body.push(focus_plot(
                    "设备信息",
                    "基础信息视图",
                    None,
                    ink3(),
                    false,
                    "这台设备没有仪表读数。到「设备」页可查看完整列表与详情。",
                    compact,
                    "chart-focus-other",
                    None,
                    |_| charts::ChartTip::single("", ""),
                ));
            }
        }

        panel()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .px(px(if compact { 14. } else { 18. }))
            .pt(px(if compact { 12. } else { 16. }))
            .pb(px(if compact { 10. } else { 14. }))
            .gap(px(if compact { 8. } else { 12. }))
            .child(header)
            .children(body)
            .into_any_element()
    }

    fn right_column(&self, cx: &mut Context<Self>) -> AnyElement {
        v_flex()
            .w(px(288.))
            .h_full()
            .flex_none()
            .gap(px(10.))
            .child(self.band_card())
            .child(self.plug_card(cx))
            .child(self.log_card())
            .into_any_element()
    }

    fn band_card(&self) -> AnyElement {
        let snap = &self.state.snapshot;
        let health = snap.health.as_ref();
        let band_dev = snap.device_by_role(Role::Band);
        let subtitle = if snap.live {
            match band_dev {
                Some(d) => format!("{} · {}", d.name, d.model),
                None => "等待读取手环设备".to_string(),
            }
        } else {
            "小米手环 10 Pro 陶瓷版".to_string()
        };
        let online = band_dev.map(|d| d.online).unwrap_or(!snap.live);
        let steps_text = health
            .map(|h| h.today_steps.to_string())
            .unwrap_or_else(|| "—".into());
        let heart_text = health
            .and_then(|h| h.heart)
            .map(|v| format!("{:.0}", v))
            .unwrap_or_else(|| "—".into());
        let weight_text = health
            .and_then(|h| h.weight)
            .map(|v| format!("{:.1}", v))
            .unwrap_or_else(|| "—".into());
        let sync_line = if let Some(h) = health {
            if snap.live {
                // 健康数据自己的 updated（秒）——不能用全局 state.sync：
                // 那个字段会被每 5 秒的站/插座轮询不断刷新，造成「健康每 5 秒更新」的假象。
                let when = h
                    .updated
                    .map(model::fmt_local_time)
                    .unwrap_or_else(|| "—".into());
                format!("{} 个采样日 · 更新于 {}", h.steps_series.len(), when)
            } else {
                "08:42 同步 · 云端健康".into()
            }
        } else if let Some(e) = &snap.health_error {
            truncate_text(e, 26)
        } else if self.state.loading {
            "正在读取健康数据…".into()
        } else {
            "等待手环健康数据".into()
        };

        let bars: Vec<(String, f32, bool)> = health
            .map(|h| {
                let tail: Vec<(String, f32)> = h
                    .steps_series
                    .iter()
                    .rev()
                    .take(7)
                    .cloned()
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect();
                let max = tail.iter().map(|(_, v)| *v).fold(0.0f32, f32::max);
                let len = tail.len();
                tail.into_iter()
                    .enumerate()
                    .map(|(i, (label, v))| {
                        let hgt = if max <= 0.0 || v <= 0.0 {
                            4.0
                        } else {
                            ((v / max) * 37.0).max(4.0)
                        };
                        // 真实数据标签是 "12-15" 这种 MM-DD；总览 7 根柱只显示日号，
                        // 否则 7 个 5 字符标签在 188px 宽度里会挤到裁切。
                        let short = if label.len() >= 5 && label.contains('-') {
                            label[label.len() - 2..].to_string()
                        } else {
                            label
                        };
                        (short, hgt, i + 1 == len)
                    })
                    .collect()
            })
            .unwrap_or_default();

        let week_area: AnyElement = if bars.is_empty() {
            v_flex()
                .flex_1()
                .h_full()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(ink3())
                        .child("暂无步数序列"),
                )
                .into_any_element()
        } else {
            h_flex()
                .flex_1()
                .h_full()
                .items_end()
                .gap(px(5.))
                .children(
                    bars.into_iter()
                        .map(|(label, hgt, today)| week_col(&label, hgt, today)),
                )
                .into_any_element()
        };

        panel()
            .h(px(306.))
            .flex_none()
            .px(px(16.))
            .pt(px(13.))
            .pb(px(11.))
            .child(
                h_flex()
                    .items_start()
                    .justify_between()
                    .flex_none()
                    .child(
                        v_flex()
                            .gap(px(2.))
                            .min_w(px(0.))
                            .child(
                                div()
                                    .text_size(px(13.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("手环 · 今日"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(ink3())
                                    .truncate()
                                    .child(subtitle),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(5.))
                            .pt(px(3.))
                            .flex_none()
                            .child(dot(if online { okg() } else { ink3() }, 6.))
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(if online { okg() } else { ink3() })
                                    .child(if online { "在线" } else { "未同步" }),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(12.))
                    .mt(px(9.))
                    .flex_none()
                    .child(
                        div()
                            .size(px(86.))
                            .flex_none()
                            .rounded(px(10.))
                            .border_1()
                            .border_color(line())
                            .bg(band_tile())
                            .overflow_hidden()
                            .child(
                                img(asset("band-face.webp"))
                                    .size_full()
                                    .object_fit(ObjectFit::Cover),
                            ),
                    )
                    .child(
                        v_flex()
                            .min_w(px(0.))
                            .gap(px(1.))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(ink3())
                                    .child("今日步数"),
                            )
                            .child(
                                h_flex()
                                    .items_end()
                                    .gap(px(4.))
                                    .child(big_number(&steps_text, 40., 1.05, ink()))
                                    .child(unit_text("步", 12., ink2())),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(ink3())
                                    .truncate()
                                    .child(sync_line),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .gap(px(8.))
                    .mt(px(10.))
                    .flex_none()
                    .child(band_stat(
                        icons::HEART,
                        rose(),
                        rose_soft(),
                        "最近心率",
                        &heart_text,
                        "bpm",
                    ))
                    .child(band_stat(
                        icons::SCALE,
                        ink2(),
                        rgba(0x0000000D),
                        "最近体重",
                        &weight_text,
                        "kg",
                    )),
            )
            .child(
                h_flex()
                    .items_end()
                    .gap(px(10.))
                    .mt(px(9.))
                    .h(px(54.))
                    .flex_none()
                    .child(
                        v_flex()
                            .w(px(62.))
                            .flex_none()
                            .gap(px(0.))
                            .pb(px(3.))
                            .text_size(px(12.))
                            .line_height(relative(1.35))
                            .text_color(ink3())
                            .child("近 7 天")
                            .child("步数"),
                    )
                    .child(week_area),
            )
            .into_any_element()
    }

    pub(crate) fn plug_card(&self, cx: &mut Context<Self>) -> AnyElement {
        let snap = &self.state.snapshot;
        let plug = snap.plug.as_ref();
        let plug_dev = snap.device_by_role(Role::Plug);
        let plug_on = self.state.plug_on();
        let plug_w = self.state.plug_w();
        let subtitle = if snap.live {
            plug_dev
                .map(|d| {
                    if d.model.is_empty() {
                        d.name.clone()
                    } else {
                        format!("{} · {}", d.name, d.model)
                    }
                })
                .unwrap_or_else(|| "等待插座设备".into())
        } else {
            "禹泰电工智能插座计量版".to_string()
        };
        let power_text = if plug.is_some() {
            format!("{:.1}", plug_w)
        } else {
            "—".into()
        };
        let metric_line = match plug {
            Some(p) => format!("{:.1} V · {:.3} A", p.voltage, p.current),
            None => "— V · — A".into(),
        };
        let energy_text = match plug {
            Some(p) => format!("{:.3}", p.energy / 1000.0),
            None => "—".into(),
        };
        let (curve, cloud_mode) = self.plug_curve();
        let spark: Vec<f32> = if !snap.live || cloud_mode || snap.plug_history.len() >= 2 {
            // 演示：按当前开关 / 功率缩放的合成波形；真实云端：4.2 的 30 格；
            // 真实本机：已积累的采样点。
            curve
        } else {
            vec![if plug_on { plug_w } else { 0.0 }; 12]
        };
        let spark_hover = !snap.live || cloud_mode || snap.plug_history.len() >= 2;
        let spark_bind = spark_hover.then(|| self.chart_bind(cx, "chart-plug-card", spark.len()));
        let spark_tip = {
            let vals = spark.clone();
            let live = snap.live;
            move |i: usize| {
                let v = vals.get(i).copied().unwrap_or(0.0);
                charts::ChartTip::single_colored(
                    series_time_label(i, vals.len(), live, cloud_mode),
                    format!("{:.1} W", v),
                    am(),
                )
            }
        };
        let controls_enabled = self.state.plug_controls_enabled();
        let mut switch = div().id("plug-switch").rounded(px(9.));
        if controls_enabled {
            switch = switch.cursor_pointer();
        } else {
            switch = switch.opacity(0.45);
        }
        let switch = switch
            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                let live = this.state.snapshot.live;
                if live && !this.state.plug_controls_enabled() {
                    return;
                }
                let next_on = !this.state.plug_on();
                this.state.toggle_plug_local();
                if live {
                    this.state.plug_busy = true;
                    this.backend.send(Cmd::PlugSet { on: next_on });
                }
                cx.notify();
            }))
            .child(switch_visual(plug_on, am()));

        panel()
            .h(px(142.))
            .flex_none()
            .px(px(16.))
            .pt(px(13.))
            .pb(px(9.))
            .child(
                h_flex()
                    .items_start()
                    .justify_between()
                    .flex_none()
                    .child(
                        v_flex()
                            .gap(px(2.))
                            .min_w(px(0.))
                            .child(
                                div()
                                    .text_size(px(13.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("插座"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(ink3())
                                    .truncate()
                                    .child(subtitle),
                            ),
                    )
                    .child(switch),
            )
            .child(
                h_flex()
                    .items_end()
                    .justify_between()
                    .gap(px(10.))
                    .mt(px(2.))
                    .flex_none()
                    .child(
                        v_flex()
                            .gap(px(0.))
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(ink3())
                                    .child("实时功率"),
                            )
                            .child(
                                h_flex()
                                    .items_end()
                                    .gap(px(4.))
                                    .child(big_number(&power_text, 31., 1.1, ink()))
                                    .child(unit_text("W", 12., ink2())),
                            ),
                    )
                    .child(
                        v_flex()
                            .items_end()
                            .gap(px(2.))
                            .pb(px(3.))
                            .text_size(px(11.5))
                            .line_height(relative(1.35))
                            .text_color(ink3())
                            .child(metric_line)
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .child("累计")
                                    .child(
                                        div()
                                            .font_family(FONT_MONO)
                                            .text_size(px(11.5))
                                            .text_color(ink2())
                                            .child(energy_text),
                                    )
                                    .child("kWh"),
                            ),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .h(px(24.))
                    .mt(px(2.))
                    .child(charts::sparkline(
                        "chart-plug-card",
                        spark,
                        am(),
                        false,
                        spark_bind,
                        charts::TipStyle::above_right(28.),
                        spark_tip,
                    )),
            )
            .into_any_element()
    }

    fn log_card(&self) -> AnyElement {
        let snap = &self.state.snapshot;
        // 这不是事件日志，而是从当前快照派生的状态摘要；演示模式也走同一份派生逻辑，
        // 不再展示写死的「12:04:26 已同步…」之类假活动记录。
        let logs: Vec<(String, String)> = {
            let mut rows = vec![
                (
                    self.state.sync.clone(),
                    format!(
                        "已同步 {} 台设备 · {} 在线",
                        snap.devices.len(),
                        snap.online_count()
                    ),
                ),
                (
                    "能源".into(),
                    format!(
                        "充电站 {:.1} W · 插座 {:.1} W",
                        self.state.station_w(),
                        self.state.plug_w()
                    ),
                ),
                (
                    "健康".into(),
                    format!(
                        "今日 {} 步 · 心率 {}",
                        self.state.band_steps(),
                        snap.health
                            .as_ref()
                            .and_then(|h| h.heart)
                            .map(|v| format!("{:.0} bpm", v))
                            .unwrap_or_else(|| "—".into())
                    ),
                ),
                (
                    "会话".into(),
                    if snap.live {
                        "真实会话 · 本机直连 mi.tu 云".into()
                    } else {
                        "演示快照 · 未连接账号".into()
                    },
                ),
            ];
            if let Some(e) = &snap.station_error {
                rows.push(("充电站".into(), truncate_text(e, 30)));
            }
            if let Some(e) = &snap.plug_error {
                rows.push(("插座".into(), truncate_text(e, 30)));
            }
            rows.truncate(4);
            rows
        };
        let mut rows_ui: Vec<AnyElement> = Vec::new();
        for (i, (time, text)) in logs.iter().enumerate() {
            rows_ui.push(
                h_flex()
                    .items_center()
                    .gap(px(8.))
                    .py(px(6.))
                    .when(i > 0, |s| s.border_t_1().border_color(line()))
                    .flex_none()
                    .child(
                        div()
                            .w(px(50.))
                            .flex_none()
                            .font_family(FONT_MONO)
                            .text_size(px(10.))
                            .text_color(ink3())
                            .whitespace_nowrap()
                            .child(time.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(12.))
                            .text_color(ink2())
                            .truncate()
                            .child(text.clone()),
                    )
                    .into_any_element(),
            );
        }

        panel()
            .flex_1()
            .min_h(px(0.))
            .px(px(16.))
            .pt(px(13.))
            .pb(px(8.))
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .flex_none()
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("状态摘要"),
                    ),
            )
            .child(v_flex().mt(px(4.)).flex_none().children(rows_ui))
            .into_any_element()
    }

    // ───────────────────────── 登录页 ─────────────────────────

    fn login_page(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let compact = self.state.compact;
        let left_w = if compact { 286. } else { 380. };
        let left = v_flex()
            .w(px(left_w))
            .h_full()
            .flex_none()
            .relative()
            .overflow_hidden()
            .items_start()
            .px(px(if compact { 24. } else { 34. }))
            .pt(px(if compact { 24. } else { 32. }))
            .pb(px(20.))
            .bg(orange_soft())
            .border_r_1()
            .border_color(line())
            .child(
                h_flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        img(asset("mi-logo.png"))
                            .w(px(32.))
                            .h(px(32.))
                            .rounded(px(8.)),
                    )
                    .child(
                        v_flex()
                            .gap(px(1.))
                            .child(
                                div()
                                    .text_size(px(17.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("米家设备"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(ink3())
                                    .child("非官方客户端 · 本机仪器台"),
                            ),
                    ),
            )
            .child(
                div()
                    .mt(px(if compact { 22. } else { 34. }))
                    .text_size(px(if compact { 25. } else { 31. }))
                    .font_weight(FontWeight::SEMIBOLD)
                    .line_height(relative(1.26))
                    .child("把家里的电，\n放上桌面。"),
            )
            .child(
                div()
                    .mt(px(12.))
                    .w(px(if compact { 230. } else { 292. }))
                    .text_size(px(if compact { 12. } else { 12.5 }))
                    .line_height(relative(1.75))
                    .text_color(ink2())
                    .child("登录后读取充电站、插座、手环和 10 号 Ultra 的真实读数；所有请求从本机直连小米云。"),
            )
            .child(
                div()
                    .mt(px(16.))
                    .w_full()
                    .h(px(if compact { 132. } else { 168. }))
                    .rounded(px(11.))
                    .border_1()
                    .border_color(line())
                    .bg(rgba(0xFFFFFFB8))
                    .flex()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .child(
                        img(asset("station-hero.webp"))
                            .size_full()
                            .object_fit(ObjectFit::Contain),
                    ),
            )
            .when(!compact, |s| {
                s.child(
                    v_flex()
                        .mt(px(16.))
                        .gap(px(7.))
                        .child(feature_line("扫码 / 账号密码两种登录方式"))
                        .child(feature_line("会话默认 DPAPI 加密，只保存在本机"))
                        .child(feature_line("登录与设备读写由本机 Rust 协议库直连小米云")),
                )
            })
            .child(div().flex_1())
            .child(
                div()
                    .text_size(px(10.5))
                    .text_color(ink3())
                    .line_height(relative(1.6))
                    .child("本应用与小米 / 米家官方无关；账号凭据只在本机使用。"),
            );

        let mut right_bits: Vec<AnyElement> = Vec::new();
        if self.state.booting {
            right_bits.push(
                v_flex()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(ink2())
                            .child("正在检查本机保存的会话…"),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(ink3())
                            .child("有可用凭证时会自动恢复登录；否则进入扫码页。"),
                    )
                    .into_any_element(),
            );
        } else {
            // 顶部标题 + 演示入口
            right_bits.push(
                h_flex()
                    .items_start()
                    .justify_between()
                    .gap(px(12.))
                    .flex_none()
                    .child(
                        v_flex()
                            .gap(px(3.))
                            .child(
                                div()
                                    .text_size(px(19.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("登录小米账号"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(ink3())
                                    .child("登录成功后读取你的设备、充电站与健康数据。"),
                            ),
                    )
                    .child(
                        action_button("login-demo", "先看演示", false).on_click(
                            cx.listener(|this, _: &ClickEvent, _window, cx| {
                                this.state.enter_demo();
                                cx.notify();
                            }),
                        ),
                    )
                    .into_any_element(),
            );

            // 页签
            let tab = self.state.login.tab;
            let mut tabs: Vec<AnyElement> = Vec::new();
            for (i, (t, label)) in [
                (LoginTab::Qr, "扫码登录"),
                (LoginTab::Password, "账号密码"),
            ]
            .into_iter()
            .enumerate()
            {
                let active = tab == t;
                tabs.push(
                    div()
                        .id(("login-tab", i))
                        .h(px(30.))
                        .flex_1()
                        .rounded(px(6.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .text_size(px(12.5))
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if active { ink() } else { ink2() })
                        .when(active, |s| s.bg(card_solid()))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                            this.state.login.tab = t;
                            this.state.login.hint.clear();
                            this.state.login.hint_error = false;
                            if t == LoginTab::Password {
                                // 离开扫码页时立即取消正在进行的二维码轮询（同步推进代号），
                                // 在途的旧 poll 即使稍后返回 done 也不会写入会话。
                                if matches!(
                                    this.state.login.qr_status,
                                    QrStatus::Loading
                                        | QrStatus::Ready
                                        | QrStatus::Waiting
                                ) {
                                    this.backend.cancel_qr();
                                }
                                if this.state.login.qr_status != QrStatus::Done {
                                    this.state.login.qr_status = QrStatus::Idle;
                                    this.state.login.qr_path = None;
                                    this.state.login.busy = false;
                                    this.state.login.qr_message.clear();
                                }
                            }
                            cx.notify();
                        }))
                        .child(label)
                        .into_any_element(),
                );
            }
            right_bits.push(
                h_flex()
                    .items_center()
                    .gap(px(2.))
                    .p(px(2.))
                    .rounded(px(8.))
                    .bg(rgba(0x0000000B))
                    .mt(px(16.))
                    .flex_none()
                    .children(tabs)
                    .into_any_element(),
            );

            // 登录方式内容
            let content: AnyElement = match tab {
                LoginTab::Qr => {
                    let l = &self.state.login;
                    let has_image = l.qr_path.is_some()
                        && matches!(
                            l.qr_status,
                            QrStatus::Ready | QrStatus::Waiting | QrStatus::Done
                        );
                    let mut col = v_flex()
                        .w_full()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            div()
                                .w_full()
                                .text_size(px(12.))
                                .text_color(ink3())
                                .child("用米家 App 或小米账号 App 扫描二维码"),
                        );
                    if has_image {
                        let path = PathBuf::from(l.qr_path.clone().unwrap_or_default());
                        col = col.child(
                            div()
                                .size(px(if compact { 172. } else { 196. }))
                                .rounded(px(12.))
                                .border_1()
                                .border_color(line())
                                .bg(wht())
                                .p(px(7.))
                                .child(
                                    img(path)
                                        .size_full()
                                        .object_fit(ObjectFit::Contain),
                                ),
                        );
                    } else {
                        let placeholder_text = match l.qr_status {
                            QrStatus::Loading => "正在生成二维码…",
                            QrStatus::Expired => "二维码已过期",
                            QrStatus::Error => "二维码获取失败",
                            _ => "还没有二维码",
                        };
                        col = col.child(
                            v_flex()
                                .size(px(if compact { 172. } else { 196. }))
                                .rounded(px(12.))
                                .border_1()
                                .border_color(line2())
                                .bg(rgba(0xFFFFFF73))
                                .items_center()
                                .justify_center()
                                .gap(px(8.))
                                .child(icons::icon(
                                    icons::REFRESH,
                                    30.,
                                    if matches!(l.qr_status, QrStatus::Error | QrStatus::Expired) {
                                        danger()
                                    } else {
                                        ink3()
                                    },
                                ))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(ink2())
                                        .child(placeholder_text),
                                ),
                        );
                    }
                    let status_text = match l.qr_status {
                        QrStatus::Ready | QrStatus::Waiting => {
                            if l.qr_message.is_empty() {
                                "等待扫码…".to_string()
                            } else {
                                l.qr_message.clone()
                            }
                        }
                        QrStatus::Loading => "正在向小米账号申请二维码…".to_string(),
                        QrStatus::Expired => l.qr_message.clone(),
                        QrStatus::Error => l.qr_message.clone(),
                        QrStatus::Done => "扫码成功，正在读取设备…".to_string(),
                        QrStatus::Idle => "点击下方按钮获取登录二维码".to_string(),
                    };
                    col = col.child(
                        div()
                            .text_size(px(12.))
                            .font_weight(if matches!(
                                l.qr_status,
                                QrStatus::Ready | QrStatus::Waiting | QrStatus::Loading
                            ) {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if matches!(l.qr_status, QrStatus::Error | QrStatus::Expired) {
                                danger()
                            } else if matches!(l.qr_status, QrStatus::Ready | QrStatus::Waiting) {
                                ink2()
                            } else {
                                ink3()
                            })
                            .child(status_text),
                    );
                    let busy = l.busy || l.qr_status == QrStatus::Done;
                    let btn_label = if has_image { "重新获取" } else if l.qr_status == QrStatus::Loading { "正在获取…" } else { "获取二维码" };
                    let mut btn = action_button("login-qr", btn_label, true).px(px(22.));
                    if !busy {
                        let _ = &mut btn;
                        let mut b = btn;
                        b = b.on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                            if !this.state.login.busy
                                && this.state.login.qr_status != QrStatus::Done
                            {
                                this.open_qr();
                                cx.notify();
                            }
                        }));
                        btn = b;
                    }
                    col = col.child(btn).child(
                        div()
                            .text_size(px(11.))
                            .text_color(ink3())
                            .child(format!(
                                "二维码约 {} 秒内有效，扫码后请在手机上确认",
                                l.qr_timeout.max(60)
                            )),
                    );
                    col.into_any_element()
                }
                LoginTab::Password => {
                    let pwd_busy = self.state.login.pwd_busy;
                    let otp = self.state.login.otp_method.clone();
                    let mut col = v_flex().w_full().gap(px(7.));
                    col = col
                        .child(input_label("小米账号"))
                        .child(Input::new(&self.user_input).w_full().h(px(40.)))
                        .child(input_label("密码"))
                        .child(Input::new(&self.pwd_input).w_full().h(px(40.)));
                    if let Some(method) = &otp {
                        let label = if method == "Email" {
                            "邮箱验证码"
                        } else {
                            "短信验证码"
                        };
                        col = col
                            .child(input_label(label))
                            .child(Input::new(&self.code_input).w_full().h(px(40.)))
                            .when(!self.state.login.otp_message.is_empty(), |s| {
                                s.child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(okg())
                                        .child(self.state.login.otp_message.clone()),
                                )
                            })
                            .child(
                                h_flex()
                                    .w_full()
                                    .gap(px(8.))
                                    .child(
                                        action_button("login-code-submit", "提交验证码", true)
                                            .flex_1()
                                            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                                if !this.state.login.pwd_busy {
                                                    this.submit_code(cx);
                                                    cx.notify();
                                                }
                                            })),
                                    )
                                    .child(
                                        action_button("login-code-resend", "重发验证码", false)
                                            .flex_1()
                                            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                                if !this.state.login.pwd_busy {
                                                    this.resend_code(cx);
                                                }
                                            })),
                                    ),
                            );
                    }
                    // 验证码待填时只显示「提交验证码 / 重发验证码」，避免两个主按钮并列时
                    // 误点「登录」重新提交密码、再发一次验证码。
                    if otp.is_none() {
                        col = col.child(
                            action_button(
                                "login-submit",
                                if pwd_busy { "登录中…" } else { "登录" },
                                true,
                            )
                            .w_full()
                            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                if !this.state.login.pwd_busy {
                                    this.pwd_login(cx);
                                    cx.notify();
                                }
                            })),
                        );
                    }
                    col.into_any_element()
                }
            };
            right_bits.push(
                v_flex()
                    .flex_1()
                    .min_h(px(0.))
                    .mt(px(18.))
                    .w_full()
                    .child(content)
                    .into_any_element(),
            );

            if !self.state.login.hint.is_empty() {
                right_bits.push(
                    v_flex()
                        .flex_none()
                        .mt(px(8.))
                        .gap(px(3.))
                        .child(
                            div()
                                .text_size(px(12.))
                                .line_height(relative(1.5))
                                .text_color(if self.state.login.hint_error {
                                    danger()
                                } else {
                                    ink2()
                                })
                                .child(self.state.login.hint.clone()),
                        )
                        .into_any_element(),
                );
            }

            right_bits.push(
                div()
                    .mt(px(10.))
                    .flex_none()
                    .text_size(px(11.))
                    .text_color(ink3())
                    .child("登录即表示同意小米账号的服务条款；本应用为非官方客户端。")
                    .into_any_element(),
            );
        }

        let right = v_flex()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .px(px(if compact { 26. } else { 40. }))
            .py(px(if compact { 22. } else { 32. }))
            .gap(px(0.))
            .children(right_bits);

        let card = h_flex()
            .w(px(if compact { 900. } else { 1010. }))
            .h(px(if compact { 548. } else { 600. }))
            .rounded(px(16.))
            .border_1()
            .border_color(line())
            .bg(card())
            .overflow_hidden()
            .child(left)
            .child(right);

        v_flex()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .items_center()
            .justify_center()
            .px(px(24.))
            .child(card)
            .into_any_element()
    }

    // ───────────────────────── 智慧屏设置（官方插件口径） ─────────────────────────

    /// 写一项智慧屏属性（siid=3，与官方插件 `setPropertiesValue` 的写法一致）。
    /// 写入 + 回读由后台串行完成，期间控件置灰防连点；界面以回读到的设备值为准。
    pub(crate) fn set_screen_prop(
        &mut self,
        cx: &mut Context<Self>,
        piid: u32,
        value: serde_json::Value,
    ) {
        if !self.state.snapshot.live {
            self.state.toast = Some("演示视图只展示屏幕设置，不写入真实设备".into());
            cx.notify();
            return;
        }
        if self.state.screen_busy {
            self.state.toast = Some("正在写入并等待云端回读，请稍候…".into());
            cx.notify();
            return;
        }
        if !self.state.snapshot.station.as_ref().map(|s| s.online).unwrap_or(false) {
            self.state.toast = Some("充电站离线，暂时无法写入屏幕设置".into());
            cx.notify();
            return;
        }
        self.state.screen_busy = true;
        self.backend.send(Cmd::StationSetProp { siid: 3, piid, value });
        cx.notify();
    }

    /// 「智慧屏设置」面板：半透明遮罩 + 居中卡片，覆盖在总览 / 能源页之上。
    /// 选项文案、取值、显示条件全部照米家官方插件 `com.cuktech.ap01` v69
    /// （`ScreenSettingPage` + `ScreenSaverSettingPage`），不按属性名猜。
    pub(crate) fn screen_settings_overlay(&self, cx: &mut Context<Self>, compact: bool) -> AnyElement {
        let snap = &self.state.snapshot;
        let Some(station) = snap.station.as_ref() else {
            return div().into_any_element();
        };
        let sc = station.screen.clone();
        let online = station.online;
        let busy = self.state.screen_busy;
        let editable = self.state.screen_editable();
        let mut rows: Vec<AnyElement> = Vec::new();

        // ① 熄屏时间（3.2）
        rows.push(screen_row(
            "熄屏时间",
            "无操作后自动熄屏",
            screen_seg(cx, 2, sc.screen_off, &model::SCREEN_OFF_OPTIONS, editable, compact),
            compact,
        ));

        // ② 屏幕保护（3.3：0 关；1/2/3 = 3/10/30 分钟）—— 开关打开后写 1，并出现「屏幕保护时间」
        let saver_on = sc.saver_on();
        let saver_ctl = h_flex()
            .items_center()
            .gap(px(10.))
            .child(screen_switch(cx, "screen-saver-switch", saver_on, cy(), editable, 3, !saver_on))
            .when(saver_on, |s| {
                s.child(
                    div()
                        .text_size(px(if compact { 11. } else { 11.5 }))
                        .text_color(ink3())
                        .whitespace_nowrap()
                        .child("屏幕保护时间"),
                )
                .child(screen_seg(cx, 3, sc.saver_time, &model::SAVER_TIME_OPTIONS, editable, compact))
            })
            .into_any_element();
        rows.push(screen_row(
            "屏幕保护",
            if saver_on { "到时间后进入屏保画面" } else { "已关闭" },
            saver_ctl,
            compact,
        ));

        // ③ 屏幕保护设置（3.10）—— 官方插件只在屏幕保护开启时显示这一项
        if saver_on {
            rows.push(screen_row(
                "屏幕保护设置",
                "进入屏保后显示什么",
                screen_seg(cx, 10, sc.saver_mode, &model::SAVER_MODE_OPTIONS, editable, compact),
                compact,
            ));
            // 只有选中「屏幕轮播」才出现轮播间隔与轮播画面选择（插件 _renderSlideshowOptions）
            if sc.slideshow() {
                rows.push(screen_row(
                    "轮播间隔时间",
                    "",
                    screen_seg(cx, 12, sc.saver_interval, &model::SAVER_INTERVAL_OPTIONS, editable, compact),
                    compact,
                ));
                let mut chips = Vec::new();
                for (bit, label) in model::SLIDESHOW_OPTIONS {
                    let selected = sc.slideshow_bit_enabled(bit);
                    let next = sc.toggled_slideshow_param(bit);
                    chips.push(
                        div()
                            .id(format!("screen-slide-{bit}"))
                            .h(px(if compact { 24. } else { 26. }))
                            .px(px(if compact { 7. } else { 9. }))
                            .rounded(px(7.))
                            .border_1()
                            .border_color(if selected { cy_line() } else { line() })
                            .bg(if selected { cy_soft() } else { rgba(0x00000000) })
                            .flex()
                            .items_center()
                            .gap(px(3.))
                            .cursor_pointer()
                            .text_size(px(if compact { 11. } else { 11.5 }))
                            .text_color(if selected { cy() } else { ink2() })
                            .hover(|s| s.bg(hover()))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| match next {
                                Some(mask) => this.set_screen_prop(cx, 11, serde_json::json!(mask)),
                                None => {
                                    // 官方插件 toggleParam：只有已选个数 > 2 时才允许取消
                                    this.state.toast = Some("至少选择 2 个界面".into());
                                    cx.notify();
                                }
                            }))
                            .child(if selected {
                                format!("✓ {label}")
                            } else {
                                label.to_string()
                            })
                            .into_any_element(),
                    );
                }
                rows.push(screen_row(
                    "轮播画面选择",
                    &format!("已选 {} 个 · 至少选择 2 个界面", sc.slideshow_count()),
                    h_flex().flex_1().items_center().gap(px(5.)).children(chips).into_any_element(),
                    compact,
                ));
            }
        }

        // ④ 功率界面主题（3.14）：1 功率主题 1 / 2 功率主题 2；0 = 未设置（设备不显示值）
        rows.push(screen_row(
            "功率界面主题",
            if sc.power_theme == 0 { "设备尚未设置" } else { "" },
            screen_seg(cx, 14, sc.power_theme, &model::POWER_THEME_OPTIONS, editable, compact),
            compact,
        ));

        // ⑤ 屏幕亮度（3.1）：官方插件滑杆只有 10..100 共 10 档，步进 10
        let current_bl = sc.backlight;
        let mut steps = Vec::new();
        for level in model::BACKLIGHT_STEPS {
            let filled = current_bl >= level;
            steps.push(
                div()
                    .id(format!("screen-bright-{level}"))
                    .flex_1()
                    .h(px(if compact { 22. } else { 24. }))
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_size(px(9.5))
                    .font_family(FONT_MONO)
                    .text_color(if filled { wht() } else { ink3() })
                    .bg(if filled { cy() } else { rgba(0x0000000F) })
                    .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                        if current_bl == level {
                            return;
                        }
                        this.set_screen_prop(cx, 1, serde_json::json!(level));
                    }))
                    .child(format!("{level}"))
                    .into_any_element(),
            );
        }
        rows.push(screen_row(
            "屏幕亮度",
            &format!("当前 {}% · 每档 10%", sc.backlight),
            h_flex().flex_1().items_center().gap(px(4.)).children(steps).into_any_element(),
            compact,
        ));

        // ⑥ 蜂鸣器开关（3.9）：官方插件文案「蜂鸣器开关」
        rows.push(screen_row(
            "蜂鸣器开关",
            if sc.beep { "开" } else { "关" },
            screen_switch(cx, "screen-beep-switch", sc.beep, orange(), editable, 9, !sc.beep),
            compact,
        ));

        let status_line = if !snap.live {
            "演示视图 · 仅展示官方插件的选项与布局，不写入设备"
        } else if !online {
            "充电站离线 · 仅可查看当前值"
        } else if busy {
            "正在写入并等待云端回读…"
        } else {
            "写入后立即回读设备确认 · 选项与文案取自官方插件 v69"
        };
        let title = v_flex()
            .gap(px(2.))
            .min_w(px(0.))
            .child(
                div()
                    .text_size(px(if compact { 16. } else { 17.5 }))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(ink())
                    .child("智慧屏设置"),
            )
            .child(div().text_size(px(11.)).text_color(ink3()).child(status_line));
        let close = action_button("screen-close", "完成", true).on_click(cx.listener(
            |this, _: &ClickEvent, _window, cx| {
                this.state.screen_panel = false;
                cx.notify();
            },
        ));
        let footer = h_flex()
            .w_full()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .pt(px(if compact { 6. } else { 8. }))
            .border_t_1()
            .border_color(line())
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .text_size(px(10.5))
                    .line_height(relative(1.45))
                    .text_color(ink3())
                    .child("官方插件还有「夜间屏幕模式」（米家定时场景：夜间/日间亮度与熄屏、起止时间）与「天气位置」（地址选择），不是单属性直写，本页暂未提供。"),
            );
        let card = v_flex()
            .w(px(if compact { 800. } else { 860. }))
            .rounded(px(14.))
            .border_1()
            .border_color(line2())
            .bg(card_solid())
            .px(px(if compact { 20. } else { 24. }))
            .pt(px(if compact { 13. } else { 16. }))
            .pb(px(if compact { 11. } else { 14. }))
            .gap(px(if compact { 7. } else { 10. }))
            .child(h_flex().w_full().items_center().justify_between().gap(px(12.)).child(title).child(close))
            .child(h_flex().w_full().h(px(1.)).bg(line()))
            .children(rows)
            .child(footer);
        v_flex()
            .id("screen-overlay")
            .occlude()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .items_center()
            .justify_center()
            .bg(rgba(0x0B122059))
            .child(card)
            .into_any_element()
    }

    /// 「退出登录」二次确认弹窗：退出会清除本机会话文件，不能一点就执行。
    fn logout_overlay(&self, cx: &mut Context<Self>, compact: bool) -> AnyElement {
        let cancel = action_button("logout-cancel", "取消", false).on_click(cx.listener(
            |this, _: &ClickEvent, _window, cx| {
                this.state.logout_confirm = false;
                cx.notify();
            },
        ));
        let confirm = action_button("logout-confirm", "退出登录", true).on_click(cx.listener(
            |this, _: &ClickEvent, window, cx| {
                this.state.logout_confirm = false;
                this.confirm_logout(window, cx);
            },
        ));
        let card = v_flex()
            .w(px(if compact { 380. } else { 420. }))
            .rounded(px(14.))
            .border_1()
            .border_color(line2())
            .bg(card_solid())
            .px(px(if compact { 18. } else { 22. }))
            .pt(px(16.))
            .pb(px(14.))
            .gap(px(10.))
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(ink())
                    .child("退出登录？"),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .line_height(relative(1.6))
                    .text_color(ink2())
                    .child("退出会清除本机保存的会话文件，下次需要重新登录小米账号；正在读取的设备数据也会停止刷新。"),
            )
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .justify_end()
                    .gap(px(8.))
                    .pt(px(4.))
                    .child(cancel)
                    .child(confirm),
            );
        v_flex()
            .id("logout-overlay")
            .occlude()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .items_center()
            .justify_center()
            .bg(rgba(0x0B122059))
            .child(card)
            .into_any_element()
    }
}

/// 智慧屏设置面板里的一行：左边标题 + 次要说明，右边控件。
fn screen_row(label: &str, hint: &str, control: AnyElement, compact: bool) -> AnyElement {
    h_flex()
        .w_full()
        .flex_none()
        .items_center()
        .justify_between()
        .gap(px(14.))
        .child(
            v_flex()
                .flex_none()
                .w(px(if compact { 108. } else { 128. }))
                .gap(px(1.))
                .child(
                    div()
                        .text_size(px(if compact { 12. } else { 12.5 }))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(ink())
                        .whitespace_nowrap()
                        .child(label.to_string()),
                )
                .when(!hint.is_empty(), |s| {
                    s.child(
                        div()
                            .text_size(px(if compact { 9.5 } else { 10. }))
                            .line_height(relative(1.35))
                            .text_color(ink3())
                            .child(hint.to_string()),
                    )
                }),
        )
        .child(
            h_flex()
                .flex_1()
                .min_w(px(0.))
                .items_center()
                .justify_end()
                .child(control),
        )
        .into_any_element()
}

/// 智慧屏设置的互斥分段控件：点选即写 `siid=3, piid` 的选项值（官方插件的单选对话框）。
fn screen_seg(
    cx: &mut Context<InstrumentApp>,
    piid: u32,
    current: u32,
    options: &[(u32, &'static str)],
    enabled: bool,
    compact: bool,
) -> AnyElement {
    let mut children: Vec<AnyElement> = Vec::new();
    for (value, label) in options {
        let value = *value;
        let label = *label;
        let active = current == value;
        children.push(
            div()
                .id(format!("screen-seg-{piid}-{value}"))
                .h(px(if compact { 23. } else { 25. }))
                .px(px(if compact { 8. } else { 10. }))
                .rounded(px(6.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_size(px(if compact { 10.5 } else { 11. }))
                .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                .text_color(if active {
                    ink()
                } else if enabled {
                    ink2()
                } else {
                    ink3()
                })
                .when(active, |s| s.bg(card_solid()))
                .when(enabled && !active, |s| s.hover(|s| s.bg(card_solid())))
                .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                    if active {
                        return;
                    }
                    this.set_screen_prop(cx, piid, serde_json::json!(value));
                }))
                .child(label)
                .into_any_element(),
        );
    }
    h_flex()
        .items_center()
        .gap(px(1.))
        .p(px(2.))
        .rounded(px(8.))
        .bg(rgba(0x0000000B))
        .children(children)
        .into_any_element()
}

/// 智慧屏设置的布尔开关：点一下写目标状态（1/0）。`enabled` 只影响配色，拦截在 `set_screen_prop`。
fn screen_switch(
    cx: &mut Context<InstrumentApp>,
    id: &'static str,
    on: bool,
    accent: Rgba,
    enabled: bool,
    piid: u32,
    target_on: bool,
) -> AnyElement {
    let track = if enabled && on {
        accent
    } else if on {
        rgba(0x8E92A066)
    } else {
        rgba(0x00000024)
    };
    div()
        .id(id)
        .cursor_pointer()
        .rounded(px(10.))
        .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
            if on == target_on {
                return;
            }
            this.set_screen_prop(cx, piid, serde_json::json!(if target_on { 1 } else { 0 }));
        }))
        .child(switch_visual(on, track))
        .into_any_element()
}

impl Render for InstrumentApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let vp = window.viewport_size();
        self.state.compact = vp.width < px(1220.) || vp.height < px(760.);
        let compact = self.state.compact;
        let is_login = self.state.page == Page::Login;

        let mut root = v_flex()
            .relative()
            .size_full()
            .font_family(FONT_UI)
            .text_size(px(13.5))
            .line_height(relative(1.4))
            .text_color(ink());
        root = if self.state.mica_active {
            root.bg(mica_tint())
        } else {
            root.bg(linear_gradient(
                180.,
                linear_color_stop(window_top(), 0.),
                linear_color_stop(window_bottom(), 1.),
            ))
        };

        let toast = self.state.toast.clone();
        let toast_bottom = if compact { 36. } else { 42. };

        if is_login {
            return root
                .child(self.titlebar(true, cx))
                .child(self.login_page(cx))
                .when_some(toast, |this, msg| this.child(toast_bubble(msg, toast_bottom)));
        }

        let work = v_flex()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .gap(px(if compact { 8. } else { 10. }))
            .px(px(if compact { 12. } else { 16. }))
            .pt(px(if compact { 10. } else { 12. }))
            .pb(px(if compact { 8. } else { 10. }));
        let work = match self.state.page {
            Page::Overview => work
                .child(self.vitals(cx, compact))
                .child(self.overview_body(cx, compact)),
            Page::Devices => work.child(self.page_devices(cx, compact)),
            Page::Health => work.child(self.page_health(cx, compact)),
            Page::Energy => work.child(self.page_energy(cx, compact)),
            Page::Settings => work.child(self.page_settings(cx, compact, window)),
            Page::Login => work,
        };

        // 智慧屏设置面板：盖在总览 / 能源页之上（遮罩 occlude，底层不再响应鼠标）。
        let overlay = (self.state.screen_panel
            && matches!(self.state.page, Page::Overview | Page::Energy))
            .then(|| self.screen_settings_overlay(cx, compact));
        let logout_overlay = (self.state.logout_confirm && self.state.page == Page::Settings)
            .then(|| self.logout_overlay(cx, compact));
        // AI 设置页的下拉列表：作为根级浮层渲染，脱离设置右列滚动容器，
        // 滚轮只翻列表本身，不再「跟随整段一起翻动」。
        let ai_dropdown = (self.state.page == Page::Settings
            && (self.available_models_open || self.ai_presets_open))
            .then(|| self.ai_dropdown_overlay(vp, compact, cx))
            .flatten();

        root.child(self.titlebar(false, cx))
            .child(self.navbar(cx))
            .child(work)
            .child(self.statusbar(compact))
            .when_some(overlay, |this, el| this.child(el))
            .when_some(logout_overlay, |this, el| this.child(el))
            .when_some(ai_dropdown, |this, el| this.child(el))
            .when_some(toast, |this, msg| this.child(toast_bubble(msg, toast_bottom)))
    }
}

// ───────────────────────── 小部件（总览 / 子页面共用） ─────────────────────────

pub(crate) fn asset(name: &str) -> PathBuf {
    brand_dir().join(name)
}

/// 品牌素材目录：发布版按「exe 所在目录 → 各级父目录」查找 `assets/brand`，
/// 找到即用（zip 解压目录与开发时的仓库 target/debug 都适用）；都找不到时
/// 退回编译期源码目录，方便直接 cargo run 调试。
fn brand_dir() -> &'static PathBuf {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        if let Ok(exe) = std::env::current_exe() {
            for anc in exe.ancestors().skip(1).take(8) {
                for candidate in [
                    anc.join("assets").join("brand"),
                    anc.join("Resources").join("assets").join("brand"),
                ] {
                    if candidate.join("mi-logo.png").is_file() {
                        return candidate;
                    }
                }
            }
        }
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("assets")
            .join("brand")
    })
}

pub(crate) fn panel() -> Div {
    div()
        .flex()
        .flex_col()
        .rounded(px(11.))
        .border_1()
        .border_color(line())
        .bg(card())
        .overflow_hidden()
}

pub(crate) fn dot(color: Rgba, size: f32) -> impl IntoElement {
    div().size(px(size)).rounded_full().bg(color).flex_none()
}

pub(crate) fn switch_visual(on: bool, accent: Rgba) -> Div {
    div()
        .relative()
        .w(px(28.))
        .h(px(16.))
        .rounded(px(9.))
        .bg(if on { accent } else { rgba(0x00000024) })
        .child(
            div()
                .absolute()
                .top(px(2.))
                .left(px(if on { 14. } else { 2. }))
                .size(px(12.))
                .rounded_full()
                .bg(wht()),
        )
}

pub(crate) fn big_number(text: &str, size: f32, lh: f32, color: Rgba) -> impl IntoElement {
    div()
        .font_family(FONT_NUM)
        .text_size(px(size))
        .font_weight(FontWeight::SEMIBOLD)
        .line_height(relative(lh))
        .text_color(color)
        .child(text.to_string())
}

pub(crate) fn unit_text(text: &str, size: f32, color: Rgba) -> impl IntoElement {
    div()
        .text_size(px(size))
        .font_weight(FontWeight::SEMIBOLD)
        .line_height(relative(1.6))
        .text_color(color)
        .child(text.to_string())
}

pub(crate) fn action_button(
    id: &'static str,
    label: &str,
    primary: bool,
) -> Stateful<Div> {
    let base = h_flex()
        .id(id)
        .h(px(34.))
        .px(px(14.))
        .rounded(px(7.))
        .items_center()
        .justify_center()
        .gap(px(6.))
        .cursor_pointer()
        .text_size(px(12.5))
        .font_weight(FontWeight::SEMIBOLD);
    let base = if primary {
        base.bg(orange())
            .text_color(wht())
            .hover(|s| s.bg(rgb(0xE85F00)))
    } else {
        base.border_1()
            .border_color(line2())
            .bg(rgba(0xFFFFFFB8))
            .text_color(ink())
            .hover(|s| s.bg(wht()))
    };
    base.child(label.to_string())
}

/// 统一的空/错误提示块，子页面复用。
pub(crate) fn empty_block(title: &str, detail: &str) -> AnyElement {
    let col = v_flex()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .child(
            div()
                .text_size(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(ink2())
                .child(title.to_string()),
        )
        .child(
            div()
                .w(px(400.))
                .text_size(px(12.))
                .line_height(relative(1.55))
                .text_color(ink3())
                .child(detail.to_string()),
        );
    col.into_any_element()
}

pub(crate) fn tag(text: &str, fg: Rgba, bg: Rgba) -> Div {
    div()
        .px(px(6.))
        .py(px(1.))
        .rounded(px(5.))
        .bg(bg)
        .text_size(px(10.5))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(fg)
        .whitespace_nowrap()
        .child(text.to_string())
}

// ───────────────────────── 总览内部辅助 ─────────────────────────

fn role_asset(role: Role) -> (PathBuf, bool) {
    match role {
        Role::Station => (asset("station-screen.webp"), false),
        Role::Plug => (asset("plug.png"), true),
        Role::Band => (asset("band-face.webp"), false),
        Role::Charger => (asset("charger-ultra.png"), true),
        Role::Camera => (asset("camera.png"), true),
        Role::Other => (asset("mi-logo.png"), true),
    }
}

fn role_tone(role: Role) -> Rgba {
    match role {
        Role::Station => cy(),
        Role::Plug => am(),
        Role::Band => rose(),
        Role::Charger => okg(),
        Role::Camera => orange(),
        Role::Other => ink3(),
    }
}

fn truncate_text(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn format_axis(v: f32) -> String {
    if v <= 0.0 {
        "0".into()
    } else if (v - v.round()).abs() < 0.01 {
        format!("{:.0} W", v)
    } else {
        format!("{:.0} W", v)
    }
}

fn resample(values: &[f32], n: usize) -> Vec<f32> {
    if values.is_empty() || n == 0 {
        return vec![0.0; n];
    }
    if values.len() == 1 {
        return vec![values[0]; n];
    }
    (0..n)
        .map(|i| {
            let idx = if n <= 1 {
                0.0
            } else {
                (i as f32) * (values.len() - 1) as f32 / (n - 1) as f32
            };
            let lo = idx.floor() as usize;
            let hi = (lo + 1).min(values.len() - 1);
            let t = idx - lo as f32;
            values[lo] * (1.0 - t) + values[hi] * t
        })
        .collect()
}

/// 30 分钟功率序列第 i 个采样点的 x 标签：演示数据是具体时刻（11:34 → 12:04），
/// 真实数据是本机采样的相对分钟（−N 分 / 现在）。
fn power_time_label(i: usize, n: usize, live: bool) -> String {
    let last = n.saturating_sub(1).max(1);
    if live {
        if i + 1 >= n {
            "现在".into()
        } else {
            let mins = (30.0 * (last - i) as f32 / last as f32).round() as i32;
            if mins <= 0 {
                "刚刚".into()
            } else {
                format!("−{mins} 分")
            }
        }
    } else {
        let offset = (30.0 * i as f32 / last as f32).round() as i32;
        let total = 11 * 60 + 34 + offset;
        format!("{:02}:{:02}", (total / 60) % 24, total % 60)
    }
}

/// 本机采样序列的时间标签：没有云端时间戳就不冒充「−N 分」，只标采样序号。
fn local_sample_label(i: usize, n: usize) -> String {
    if n <= 1 || i + 1 >= n {
        "最新采样".into()
    } else if i == 0 {
        "最早采样".into()
    } else {
        format!("采样 #{}/{}", i + 1, n)
    }
}

/// 按图表数据来源选择悬停时间标签：演示用设计稿时刻，云端用相对分钟，本机采样用序号。
fn series_time_label(i: usize, n: usize, live: bool, cloud: bool) -> String {
    if !live {
        power_time_label(i, n, false)
    } else if cloud {
        power_time_label(i, n, true)
    } else {
        local_sample_label(i, n)
    }
}

fn mean(values: &[f32]) -> f32 {
    if values.is_empty() {
        0.0
    } else {
        values.iter().sum::<f32>() / values.len() as f32
    }
}

fn dot_square(color: Rgba) -> impl IntoElement {
    div().size(px(7.)).rounded(px(2.)).bg(color)
}

#[allow(clippy::too_many_arguments)]
fn vital_cell(
    compact: bool,
    grow: f32,
    tone: Rgba,
    first: bool,
    label: &str,
    tip: &str,
    value: AnyElement,
    sub: String,
    right_bottom: AnyElement,
) -> AnyElement {
    v_flex()
        .relative()
        .h_full()
        .flex_grow(grow)
        .flex_shrink_1()
        .flex_basis(relative(0.))
        .overflow_hidden()
        .px(px(if compact { 10. } else { 14. }))
        .pt(px(if compact { 9. } else { 11. }))
        .pb(px(if compact { 8. } else { 10. }))
        .when(!first, |s| s.border_l_1().border_color(line()))
        .child(
            div()
                .absolute()
                .top_0()
                .left(px(if compact { 11. } else { 15. }))
                .right(px(if compact { 11. } else { 15. }))
                .h(px(1.5))
                .bg(tone.opacity(0.55)),
        )
        .child(
            h_flex()
                .h(px(18.))
                .items_center()
                .justify_between()
                .gap(px(6.))
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(6.))
                        .child(dot(tone, 6.))
                        .child(
                            div()
                                .text_size(px(if compact { 11.5 } else { 12.5 }))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(ink2())
                                .whitespace_nowrap()
                                .child(label.to_string()),
                        ),
                )
                .when(!compact, |s| {
                    s.child(
                        div()
                            .text_size(px(11.))
                            .text_color(ink3())
                            .whitespace_nowrap()
                            .child(tip.to_string()),
                    )
                }),
        )
        .child(div().mt(px(if compact { 0. } else { 2. })).child(value))
        .child(
            div()
                .mt(px(if compact { 0. } else { 2. }))
                .w_full()
                .text_size(px(if compact { 11. } else { 12. }))
                .line_height(relative(1.35))
                .text_color(ink3())
                .truncate()
                .child(sub),
        )
        .when(!compact, |s| s.child(right_bottom))
        .into_any_element()
}

fn role_name(role: Role) -> &'static str {
    match role {
        Role::Station => "充电站",
        Role::Plug => "计量插座",
        Role::Band => "手环",
        Role::Charger => "充电器",
        Role::Camera => "摄像头",
        Role::Other => "其他设备",
    }
}

fn role_page(role: Role) -> Page {
    match role {
        Role::Station | Role::Plug | Role::Charger => Page::Energy,
        Role::Band => Page::Health,
        Role::Camera => Page::Devices,
        Role::Other => Page::Devices,
    }
}

fn focus_stat(label: &str, value: &str, unit: &str, tone: Rgba, compact: bool) -> AnyElement {
    v_flex()
        .flex_1()
        .min_w(px(0.))
        .gap(px(2.))
        .rounded(px(9.))
        .border_1()
        .border_color(line())
        .bg(rgba(0xFFFFFF80))
        .px(px(if compact { 10. } else { 12. }))
        .py(px(if compact { 8. } else { 10. }))
        .child(
            h_flex()
                .items_center()
                .gap(px(5.))
                .child(dot(tone, 5.))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(ink3())
                        .whitespace_nowrap()
                        .child(label.to_string()),
                ),
        )
        .child(
            h_flex()
                .items_end()
                .gap(px(3.))
                .min_w(px(0.))
                .child(
                    div()
                        .min_w(px(0.))
                        .truncate()
                        .child(big_number(
                            value,
                            if compact { 18. } else { 22. },
                            1.2,
                            ink(),
                        )),
                )
                .when(!unit.is_empty(), |s| {
                    s.child(unit_text(unit, 10.5, ink2()))
                }),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn focus_plot(
    title: &str,
    subtitle: &str,
    values: Option<Vec<f32>>,
    color: Rgba,
    bars: bool,
    empty_hint: &str,
    compact: bool,
    key: &'static str,
    hover: Option<charts::HoverBind>,
    tip_for: impl Fn(usize) -> charts::ChartTip,
) -> AnyElement {
    let plot: AnyElement = match values {
        Some(v) if v.len() >= 2 => div()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .h_full()
            .child(charts::sparkline(
                key,
                v,
                color,
                bars,
                hover,
                charts::TipStyle::follow(),
                tip_for,
            ))
            .into_any_element(),
        _ => v_flex()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .items_center()
            .justify_center()
            .px(px(10.))
            .child(
                div()
                    .text_size(px(11.5))
                    .line_height(relative(1.55))
                    .text_color(ink3())
                    .text_center()
                    .child(empty_hint.to_string()),
            )
            .into_any_element(),
    };
    v_flex()
        .flex_1()
        .min_h(px(0.))
        .w_full()
        .rounded(px(9.))
        .border_1()
        .border_color(line())
        .bg(rgba(0xFFFFFF73))
        .px(px(if compact { 10. } else { 12. }))
        .pt(px(if compact { 8. } else { 10. }))
        .pb(px(if compact { 6. } else { 9. }))
        .child(
            h_flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .flex_none()
                .child(
                    div()
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .whitespace_nowrap()
                        .child(title.to_string()),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(ink3())
                        .whitespace_nowrap()
                        .child(subtitle.to_string()),
                ),
        )
        .child(
            div()
                .mt(px(if compact { 4. } else { 6. }))
                .flex()
                .flex_col()
                .flex_1()
                .min_h(px(0.))
                .w_full()
                .child(plot),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn device_row(
    compact: bool,
    selected: bool,
    image: PathBuf,
    contain: bool,
    name: &str,
    model: &str,
    meta: &str,
    meta_color: Rgba,
    value: &str,
    unit: &str,
) -> AnyElement {
    let thumb_size = if compact { 40. } else { 46. };
    let img_size = if compact { 30. } else { 34. };
    let thumb = {
        let tile = div()
            .size(px(thumb_size))
            .flex_none()
            .rounded(px(8.))
            .border_1()
            .border_color(line())
            .bg(device_tile())
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center();
        if contain {
            tile.child(
                img(image)
                    .w(px(img_size))
                    .h(px(img_size))
                    .object_fit(ObjectFit::Contain),
            )
        } else {
            tile.child(img(image).size_full().object_fit(ObjectFit::Cover))
        }
    };

    let value_el = h_flex()
        .items_end()
        .gap(px(2.))
        .flex_none()
        .child(
            div()
                .font_family(FONT_NUM)
                .text_size(px(if compact { 14. } else { 16. }))
                .font_weight(FontWeight::SEMIBOLD)
                .line_height(relative(1.2))
                .text_color(ink())
                .child(value.to_string()),
        )
        .when(!unit.is_empty(), |s| {
            s.child(
                div()
                    .text_size(px(10.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .line_height(relative(1.8))
                    .text_color(ink3())
                    .child(unit.to_string()),
            )
        });

    h_flex()
        .relative()
        .h(px(if compact { 60. } else { 70. }))
        .w_full()
        .items_center()
        .gap(px(if compact { 7. } else { 9. }))
        .pl(px(if compact { 6. } else { 9. }))
        .pr(px(if compact { 6. } else { 8. }))
        .rounded(px(8.))
        .border_1()
        .border_color(if selected {
            orange_line()
        } else {
            rgba(0x00000000)
        })
        .bg(if selected {
            orange_soft()
        } else {
            rgba(0x00000000)
        })
        .when(selected, |s| {
            s.child(
                div()
                    .absolute()
                    .left(px(0.))
                    .top(px(16.))
                    .bottom(px(16.))
                    .w(px(2.5))
                    .rounded(px(1.25))
                    .bg(orange()),
            )
        })
        .child(thumb)
        .child(
            v_flex()
                .flex_1()
                .min_w(px(0.))
                .gap(px(1.))
                .child(
                    div()
                        .text_size(px(if compact { 12. } else { 13. }))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(ink())
                        .truncate()
                        .child(name.to_string()),
                )
                .child(
                    div()
                        .font_family(FONT_MONO)
                        .text_size(px(9.5))
                        .text_color(ink3())
                        .truncate()
                        .child(model.to_string()),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(4.))
                        .child(dot(meta_color, 6.))
                        .child(
                            div()
                                .text_size(px(if compact { 10.5 } else { 11.5 }))
                                .text_color(ink2())
                                .truncate()
                                .child(meta.to_string()),
                        ),
                ),
        )
        .when(!compact, |s| s.child(value_el))
        .when(compact, |s| {
            s.child(
                v_flex()
                    .flex_none()
                    .items_end()
                    .gap(px(0.))
                    .child(
                        div()
                            .font_family(FONT_NUM)
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(ink())
                            .child(value.to_string()),
                    )
                    .child(
                        div()
                            .text_size(px(9.5))
                            .text_color(ink3())
                            .child(unit.to_string()),
                    ),
            )
        })
        .into_any_element()
}

fn legend_item(color: Rgba, label: &str) -> impl IntoElement {
    h_flex()
        .items_center()
        .gap(px(5.))
        .child(div().w(px(9.)).h(px(2.)).rounded(px(1.)).bg(color))
        .child(
            div()
                .text_size(px(11.5))
                .text_color(ink2())
                .child(label.to_string()),
        )
}

fn chart_stat(label: &str, value: &str, first: bool) -> AnyElement {
    v_flex()
        .flex_1()
        .min_w(px(0.))
        .gap(px(1.))
        .when(!first, |s| {
            s.pl(px(11.)).border_l_1().border_color(line())
        })
        .child(
            div()
                .text_size(px(11.5))
                .text_color(ink3())
                .whitespace_nowrap()
                .child(label.to_string()),
        )
        .child(
            div()
                .font_family(FONT_NUM)
                .text_size(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .line_height(relative(1.25))
                .text_color(ink())
                .whitespace_nowrap()
                .child(value.to_string()),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn band_stat(
    svg: &'static str,
    icon_color: Rgba,
    icon_bg: Rgba,
    label: &str,
    value: &str,
    unit: &str,
) -> AnyElement {
    h_flex()
        .flex_1()
        .min_w(px(0.))
        .items_center()
        .gap(px(8.))
        .px(px(9.))
        .py(px(7.))
        .rounded(px(8.))
        .border_1()
        .border_color(line())
        .bg(rgba(0xFFFFFF73))
        .child(
            div()
                .size(px(26.))
                .flex_none()
                .rounded(px(7.))
                .bg(icon_bg)
                .flex()
                .items_center()
                .justify_center()
                .child(icons::icon(svg, 14., icon_color)),
        )
        .child(
            v_flex()
                .min_w(px(0.))
                .gap(px(0.))
                .child(
                    div()
                        .text_size(px(11.5))
                        .line_height(relative(1.3))
                        .text_color(ink3())
                        .whitespace_nowrap()
                        .child(label.to_string()),
                )
                .child(
                    h_flex()
                        .items_end()
                        .gap(px(1.))
                        .child(
                            div()
                                .font_family(FONT_NUM)
                                .text_size(px(16.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .line_height(relative(1.25))
                                .text_color(ink())
                                .child(value.to_string()),
                        )
                        .child(
                            div()
                                .text_size(px(9.5))
                                .line_height(relative(1.8))
                                .text_color(ink3())
                                .child(unit.to_string()),
                        ),
                ),
        )
        .into_any_element()
}

fn week_col(label: &str, bar_h: f32, today: bool) -> AnyElement {
    let short: String = if label.chars().count() > 5 {
        label.chars().rev().take(4).collect::<String>().chars().rev().collect()
    } else {
        label.to_string()
    };
    let short = if label == "今天" { "今天".to_string() } else { short };
    v_flex()
        .flex_1()
        .h_full()
        .items_center()
        .justify_end()
        .gap(px(3.))
        .child(
            div()
                .w(px(10.))
                .h(px(bar_h))
                .rounded_t(px(2.))
                .bg(if today { rose() } else { rose().opacity(0.24) }),
        )
        .child(
            div()
                .text_size(px(9.))
                .line_height(relative(1.1))
                .text_color(if today { rose() } else { ink3() })
                .font_weight(if today {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .whitespace_nowrap()
                .child(short),
        )
        .into_any_element()
}

fn feature_line(text: &str) -> AnyElement {
    h_flex()
        .items_center()
        .gap(px(7.))
        .child(dot(orange(), 5.))
        .child(div().text_size(px(11.5)).text_color(ink2()).child(text.to_string()))
        .into_any_element()
}

fn input_label(text: &str) -> AnyElement {
    div()
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(ink2())
        .child(text.to_string())
        .into_any_element()
}

fn toast_bubble(msg: String, bottom: f32) -> AnyElement {
    div()
        .absolute()
        .bottom(px(bottom))
        .left(px(0.))
        .right(px(0.))
        .flex()
        .justify_center()
        .child(
            div()
                .bg(rgba(0x1B1C22EB))
                .rounded(px(8.))
                .px(px(14.))
                .py(px(8.))
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(wht())
                .child(msg),
        )
        .into_any_element()
}

/// 真正把窗口设为置顶 / 取消置顶（SetWindowPos + HWND_TOPMOST / HWND_NOTOPMOST）。
fn apply_topmost(window: &Window, on: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use std::ffi::c_void;
        #[link(name = "user32")]
        extern "system" {
            fn SetWindowPos(
                hwnd: *mut c_void,
                insert_after: *mut c_void,
                x: i32,
                y: i32,
                cx: i32,
                cy: i32,
                flags: u32,
            ) -> i32;
        }
        let handle = HasWindowHandle::window_handle(window).map_err(|e| format!("{e}"))?;
        let RawWindowHandle::Win32(w) = handle.as_raw() else {
            return Err("当前窗口不是 Win32 窗口".into());
        };
        let hwnd = w.hwnd.get() as *mut c_void;
        // HWND_TOPMOST = -1, HWND_NOTOPMOST = -2；SWP_NOSIZE|SWP_NOMOVE|SWP_NOACTIVATE
        let insert_after = if on {
            -1isize as *mut c_void
        } else {
            -2isize as *mut c_void
        };
        let ok = unsafe { SetWindowPos(hwnd, insert_after, 0, 0, 0, 0, 0x0001 | 0x0002 | 0x0010) };
        if ok != 0 {
            Ok(())
        } else {
            Err(std::io::Error::last_os_error().to_string())
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (window, on);
        Err("当前平台暂不支持窗口置顶".into())
    }
}

#[cfg(test)]
mod tests {
    use super::{local_sample_label, power_time_label, series_time_label};

    #[test]
    fn power_time_labels_match_axis() {
        // 演示序列 44 点对应 x 轴 11:34 → 12:04。
        assert_eq!(power_time_label(0, 44, false), "11:34");
        assert_eq!(power_time_label(21, 44, false), "11:49");
        assert_eq!(power_time_label(43, 44, false), "12:04");
        // 真实采样按相对分钟标注。
        assert_eq!(power_time_label(0, 2, true), "−30 分");
        assert_eq!(power_time_label(1, 2, true), "现在");
        assert_eq!(power_time_label(0, 1, true), "现在");
    }

    #[test]
    fn local_sampling_labels_never_claim_thirty_minutes() {
        assert_eq!(local_sample_label(0, 2), "最早采样");
        assert_eq!(local_sample_label(1, 2), "最新采样");
        assert_eq!(local_sample_label(1, 4), "采样 #2/4");
        assert_eq!(series_time_label(0, 2, true, false), "最早采样");
        assert_eq!(series_time_label(1, 2, true, false), "最新采样");
        assert_eq!(series_time_label(29, 30, true, true), "现在");
        assert_eq!(series_time_label(0, 30, true, true), "−30 分");
        assert_eq!(series_time_label(0, 44, false, false), "11:34");
    }
}
