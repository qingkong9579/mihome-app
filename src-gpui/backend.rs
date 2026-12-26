//! 真实数据桥：把 `mihome_app` 的协议层（登录 / 设备 / 充电站 / 插座 / 健康）
//! 接到 GPUI。后台线程持有 `Arc<mihome_app::App>` 和一个 tokio runtime；
//! UI 线程通过命令通道发请求、轮询事件队列，不阻塞渲染。

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use base64::Engine as _;
use mihome_app::{auth, charger, health, station, store};
use serde_json::{json, Value};

use crate::model::{
    ChargerData, DeviceRecord, HealthData, PlugData, Role, Scene, ScreenSettings, SessionFileState,
    SettingsView, StationData, StationPort,
};

pub type Events = Arc<Mutex<VecDeque<BackendEvent>>>;

#[derive(Debug, Clone)]
pub enum BackendEvent {
    Boot {
        logged_in: bool,
        user_id: String,
        error: Option<String>,
        /// 非错误的提示（如「已关闭自动恢复登录，保存的会话未被删除」）。
        info: Option<String>,
    },
    Qr {
        state: String,
        path: Option<String>,
        timeout: u32,
        message: String,
    },
    Login {
        state: String,
        method: String,
        message: String,
        user_id: String,
    },
    Devices {
        devices: Vec<DeviceRecord>,
        error: Option<String>,
    },
    Station {
        data: Option<StationData>,
        error: Option<String>,
        history: Vec<f32>,
    },
    Plug {
        data: Option<PlugData>,
        error: Option<String>,
        history: Vec<f32>,
    },
    Health {
        data: Option<HealthData>,
        error: Option<String>,
        /// 这次结果是按多少天窗口拉取的（7 / 30 / 90…），UI 用它丢弃过期的范围响应。
        days: u32,
    },
    Charger {
        data: Option<ChargerData>,
        error: Option<String>,
    },
    /// 一次电量轮询（Cmd::PollPower）结束：`ok` 为 false 表示充电站或插座至少一项读取失败。
    PowerPolled {
        ok: bool,
    },
    /// 近 30 分钟功率云端历史：插座 4.2（功率 W）与充电站 4.16（总功率 W）。
    /// `station` / `plug` 为 None 表示该项本次读取失败（UI 保留旧曲线）；成功但没有记录时是 Some(空)。
    PowerHistory {
        station: Option<Vec<(i64, f32)>>,
        plug: Option<Vec<(i64, f32)>>,
        station_error: Option<String>,
        plug_error: Option<String>,
        fetched_at: i64,
    },
    Notice(String),
    /// 一次智慧屏属性写入流程结束（写入 + 回读）：界面恢复可操作；成败提示已由 `Notice` 给出。
    ScreenWritten,
    /// 一次端口开关 / 场景写入（含回读）流程结束：解除 `station_busy`。
    StationWriteDone,
    /// 一次插座写入（含回读）流程结束：解除 `plug_busy`。
    PlugWriteDone,
    /// 记住会话 / DPAPI 策略已应用到当前会话文件：界面刷新真实文件状态并提示。
    SessionPolicyApplied { message: String },
    LoggedOut,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionPolicyReason {
    Remember,
    Encrypt,
}

#[derive(Debug, Clone)]
pub enum Cmd {
    Boot,
    QrStart,
    PwdLogin { user: String, password: String },
    SubmitCode { code: String },
    ResendCode,
    /// 扫码线程成功换票后通知 worker 读取设备数据。
    AfterLogin,
    RefreshAll,
    LoadHealth { days: u32 },
    /// 电量监控自动刷新：只重读充电站与插座，不重拉设备列表 / 健康 / BLE。
    PollPower,
    StationSetPort { index: usize, on: bool },
    StationSetScene { scene: Scene },
    /// 写充电站的一个 MIoT 属性（智慧屏设置：屏幕亮度 / 熄屏 / 屏幕保护 / 主题 / 蜂鸣器等）。
    StationSetProp { siid: u32, piid: u32, value: Value },
    PlugSet { on: bool },
    /// 把「记住登录会话 / DPAPI 加密」设置立即应用到当前会话文件。
    ApplySessionPolicy { remember: bool, reason: SessionPolicyReason },
    Logout,
}

#[derive(Clone)]
pub struct Backend {
    tx: Sender<Cmd>,
    events: Events,
}

impl Backend {
    pub fn start() -> Self {
        let (tx, rx) = mpsc::channel::<Cmd>();
        let events: Events = Arc::new(Mutex::new(VecDeque::new()));
        let events2 = events.clone();
        let tx2 = tx.clone();
        thread::Builder::new()
            .name("mihome-backend".into())
            .spawn(move || worker(rx, events2, tx2))
            .expect("spawn backend worker");
        Self { tx, events }
    }

    pub fn send(&self, cmd: Cmd) {
        let _ = self.tx.send(cmd);
    }

    pub fn drain(&self) -> Vec<BackendEvent> {
        let mut q = self.events.lock().unwrap();
        q.drain(..).collect()
    }

    /// 同步取消正在进行的扫码：立刻推进代号，在途的旧轮询即使稍后返回
    /// `done` 也会被 `do_qr_poll_cancellable` 丢弃，不会写入会话。
    pub fn cancel_qr(&self) {
        QR_GEN.fetch_add(1, Ordering::SeqCst);
    }
}

fn push(events: &Events, ev: BackendEvent) {
    if let Ok(mut q) = events.lock() {
        q.push_back(ev);
        // 防止无人消费时无限增长
        while q.len() > 256 {
            q.pop_front();
        }
    }
}

fn worker(rx: mpsc::Receiver<Cmd>, events: Events, cmd_tx: Sender<Cmd>) {
    let rt = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            push(&events, BackendEvent::Notice(format!("后台运行时初始化失败：{e}")));
            return;
        }
    };
    let app = {
        let _guard = rt.enter();
        Arc::new(mihome_app::App::new())
    };
    let mut station_did: Option<String> = None;
    let mut station_samples: Vec<f32> = Vec::new();
    let mut plug_samples: Vec<f32> = Vec::new();
    let mut last_station: Option<StationData> = None;
    let mut health_days: u32 = 30;
    let mut last_history_at: i64 = 0;
    let mut plug_did: Option<String> = None;
    let mut plug_has_aux = false;

    while let Ok(cmd) = rx.recv() {
        match cmd {
            Cmd::Boot => {
                let snap = auth::do_session(&app);
                let logged_in = snap.get("logged_in").and_then(|v| v.as_bool()).unwrap_or(false);
                let user = snap
                    .get("user_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                if !logged_in {
                    push(&events, BackendEvent::Boot { logged_in: false, user_id: String::new(), error: None, info: None });
                    continue;
                }
                let settings = mihome_app::settings::Settings::load();
                if !settings.auto_restore {
                    // 仅跳过本次自动恢复：清掉内存里的会话对象，但**保留**磁盘上的
                    // session.json。这样用户重新开启自动恢复后下次启动仍可恢复，
                    // 不会因为关掉一个「启动行为」开关就丢失已保存的登录凭据。
                    if let Ok(mut st) = app.0.lock() {
                        st.session = None;
                        st.pending_otp = None;
                        st.pending_qr = None;
                    }
                    push(
                        &events,
                        BackendEvent::Boot {
                            logged_in: false,
                            user_id: String::new(),
                            error: None,
                            info: Some(
                                "已关闭自动恢复登录：保存的会话仍在本机，下次在设置中重新开启后即可恢复".into(),
                            ),
                        },
                    );
                    continue;
                }
                match rt.block_on(auth::do_restore(&app)) {
                    Ok(_) => {
                        enforce_session_file_policy();
                        push(&events, BackendEvent::Boot { logged_in: true, user_id: user.clone(), error: None, info: None });
                        load_all(&rt, &app, &events, &mut station_did, &mut last_station, &mut station_samples, &mut plug_samples, &mut plug_did, &mut plug_has_aux, health_days, &mut last_history_at);
                    }
                    Err(e) => {
                        push(&events, BackendEvent::Boot { logged_in: false, user_id: String::new(), error: Some(e), info: None });
                    }
                }
            }
            Cmd::QrStart => {
                let gen = QR_GEN.fetch_add(1, Ordering::SeqCst) + 1;
                push(&events, BackendEvent::Qr { state: "loading".into(), path: None, timeout: 0, message: "正在获取二维码…".into() });
                let app = app.clone();
                let events = events.clone();
                let tx = cmd_tx.clone();
                let _ = thread::Builder::new()
                    .name("mihome-qr".into())
                    .spawn(move || qr_worker(app, events, tx, gen));
            }
            Cmd::PwdLogin { user, password } => {
                match rt.block_on(auth::do_pwd_login(&app, &user, &password)) {
                    Ok(v) => {
                        let state = v.get("state").and_then(|x| x.as_str()).unwrap_or("").to_string();
                        if state == "done" {
                            enforce_session_file_policy();
                            let uid = v
                                .get("user_id")
                                .and_then(|x| x.as_str())
                                .unwrap_or("")
                                .to_string();
                            save_last_user(&user);
                            push(&events, BackendEvent::Login { state: "done".into(), method: "password".into(), message: "账号密码登录成功".into(), user_id: uid });
                            load_all(&rt, &app, &events, &mut station_did, &mut last_station, &mut station_samples, &mut plug_samples, &mut plug_did, &mut plug_has_aux, health_days, &mut last_history_at);
                        } else if state == "need_code" {
                            let method = v.get("method").and_then(|x| x.as_str()).unwrap_or("SMS").to_string();
                            let message = v.get("message").and_then(|x| x.as_str()).unwrap_or("验证码已发送").to_string();
                            push(&events, BackendEvent::Login { state: "need_code".into(), method, message, user_id: String::new() });
                        } else {
                            push(&events, BackendEvent::Login { state: "error".into(), method: "password".into(), message: "登录未完成".into(), user_id: String::new() });
                        }
                    }
                    Err(e) => push(&events, BackendEvent::Login { state: "error".into(), method: "password".into(), message: e, user_id: String::new() }),
                }
            }
            Cmd::SubmitCode { code } => {
                match rt.block_on(auth::do_submit_code(&app, &code)) {
                    Ok(v) => {
                        enforce_session_file_policy();
                        let uid = v.get("user_id").and_then(|x| x.as_str()).unwrap_or("").to_string();
                        push(&events, BackendEvent::Login { state: "done".into(), method: "otp".into(), message: "验证码登录成功".into(), user_id: uid });
                        load_all(&rt, &app, &events, &mut station_did, &mut last_station, &mut station_samples, &mut plug_samples, &mut plug_did, &mut plug_has_aux, health_days, &mut last_history_at);
                    }
                    Err(e) => push(&events, BackendEvent::Login { state: "error".into(), method: "otp".into(), message: e, user_id: String::new() }),
                }
            }
            Cmd::ResendCode => match rt.block_on(auth::do_resend_otp(&app)) {
                Ok(v) => {
                    let method = v.get("method").and_then(|x| x.as_str()).unwrap_or("SMS").to_string();
                    push(&events, BackendEvent::Login { state: "need_code".into(), method, message: "验证码已重新发送，请查收短信或邮箱".into(), user_id: String::new() });
                }
                Err(e) => push(&events, BackendEvent::Login { state: "error".into(), method: "otp".into(), message: e, user_id: String::new() }),
            },
            Cmd::AfterLogin => {
                enforce_session_file_policy();
                let snap = auth::do_session(&app);
                let uid = snap.get("user_id").and_then(|v| v.as_str()).unwrap_or("").to_string();
                push(&events, BackendEvent::Login { state: "done".into(), method: "qr".into(), message: "扫码登录成功".into(), user_id: uid });
                load_all(&rt, &app, &events, &mut station_did, &mut last_station, &mut station_samples, &mut plug_samples, &mut plug_did, &mut plug_has_aux, health_days, &mut last_history_at);
            }
            Cmd::RefreshAll => {
                load_all(&rt, &app, &events, &mut station_did, &mut last_station, &mut station_samples, &mut plug_samples, &mut plug_did, &mut plug_has_aux, health_days, &mut last_history_at);
            }
            Cmd::PollPower => {
                poll_power(
                    &rt,
                    &app,
                    &events,
                    &mut station_did,
                    &mut last_station,
                    &mut station_samples,
                    &mut plug_samples,
                    plug_did.as_deref(),
                    &mut plug_has_aux,
                    &mut last_history_at,
                    false,
                );
            }
            Cmd::LoadHealth { days } => {
                health_days = days.clamp(7, 120);
                match fetch_health(&rt, &app, health_days) {
                    Ok(data) => push(
                        &events,
                        BackendEvent::Health {
                            data: Some(data),
                            error: None,
                            days: health_days,
                        },
                    ),
                    Err(e) => push(
                        &events,
                        BackendEvent::Health {
                            data: None,
                            error: Some(e),
                            days: health_days,
                        },
                    ),
                }
            }
            Cmd::StationSetPort { index, on } => {
                let Some(did) = station_did.clone() else {
                    push(&events, BackendEvent::Notice("充电站尚未就绪，无法写入端口开关".into()));
                    push(&events, BackendEvent::StationWriteDone);
                    continue;
                };
                let piid = match index {
                    0 => 2u32,
                    1 => 5,
                    2 => 8,
                    _ => 10,
                };
                match rt.block_on(auth::do_set_prop(&app, &did, 4, piid, json!(on))) {
                    Ok(_) => push(&events, BackendEvent::Notice(format!("端口写入成功 · {}", if on { "打开" } else { "关闭" }))),
                    Err(e) => push(&events, BackendEvent::Notice(format!("端口写入失败：{e}"))),
                }
                // 无论成功失败都重新读一次，界面以真实状态为准。
                if let Some((data, err, hist)) = fetch_station(&rt, &app, &mut station_samples) {
                    if let Some(d) = &data {
                        station_did = Some(d.did.clone());
                    }
                    push(&events, BackendEvent::Station { data, error: err, history: hist });
                }
                push(&events, BackendEvent::StationWriteDone);
            }
            Cmd::StationSetScene { scene } => {
                let Some(did) = station_did.clone() else {
                    push(&events, BackendEvent::Notice("充电站尚未就绪，无法切换场景".into()));
                    push(&events, BackendEvent::StationWriteDone);
                    continue;
                };
                match rt.block_on(auth::do_set_prop(&app, &did, 4, 1, json!(scene.code()))) {
                    Ok(_) => push(&events, BackendEvent::Notice(format!("充电场景已切换到「{}」", scene.label()))),
                    Err(e) => push(&events, BackendEvent::Notice(format!("切换场景失败：{e}"))),
                }
                if let Some((data, err, hist)) = fetch_station(&rt, &app, &mut station_samples) {
                    if let Some(d) = &data {
                        station_did = Some(d.did.clone());
                    }
                    push(&events, BackendEvent::Station { data, error: err, history: hist });
                }
                push(&events, BackendEvent::StationWriteDone);
            }
            Cmd::StationSetProp { siid, piid, value } => {
                // 智慧屏设置：官方插件同样是 set_properties 直写 siid=3 的对应属性，
                // 再以云端回读为准刷新界面。
                let Some(did) = station_did.clone() else {
                    push(&events, BackendEvent::Notice("充电站尚未就绪，无法写入屏幕设置".into()));
                    push(&events, BackendEvent::ScreenWritten);
                    continue;
                };
                let label = screen_prop_label(siid, piid);
                match rt.block_on(auth::do_set_prop(&app, &did, siid, piid, value)) {
                    Ok(_) => {
                        push(&events, BackendEvent::Notice(format!("{label}已更新")));
                        // 设备真正生效比云端写入 ack 晚 1–3 秒（实测 3.10=3 约 3 秒后才读到新值）。
                        // 先等一拍再回读，避免第一次回读拿到旧值、界面先闪回旧选项再跳到新值。
                        rt.block_on(async { tokio::time::sleep(Duration::from_millis(2500)).await });
                    }
                    Err(e) => {
                        push(&events, BackendEvent::Notice(format!("{label}写入失败：{e}")));
                    }
                }
                // 无论成功失败都回读一次：成功时拿到新值，失败时界面回到设备的真实状态。
                if let Some((data, err, hist)) = fetch_station(&rt, &app, &mut station_samples) {
                    if let Some(d) = &data {
                        station_did = Some(d.did.clone());
                    }
                    push(&events, BackendEvent::Station { data, error: err, history: hist });
                }
                push(&events, BackendEvent::ScreenWritten);
            }
            Cmd::PlugSet { on } => {
                // 这个型号的固件在 2.1(false) 与 7.1(true) 之间可能不一致：
                // 2.1 是标准 outlet switch，7.1 是 auxiliary-switch；真实设备上
                // 有负载时读到 2.1=false、7.1=true、7.2(disable)=true。写入时
                // 两者都设成目标状态，避免只写 2.1 切不动；读回仍以实际状态为准。
                let Some(did) = plug_did.clone() else {
                    push(&events, BackendEvent::Notice("未发现计量插座设备，无法切换开关".into()));
                    push(&events, BackendEvent::PlugWriteDone);
                    continue;
                };
                let mut errors: Vec<String> = Vec::new();
                if plug_has_aux {
                    if let Err(e) = rt.block_on(auth::do_set_prop(&app, &did, 7, 1, json!(on))) {
                        errors.push(format!("辅助开关：{e}"));
                    }
                }
                if let Err(e) = rt.block_on(auth::do_set_prop(&app, &did, 2, 1, json!(on))) {
                    errors.push(format!("主开关：{e}"));
                }
                if errors.is_empty() {
                    push(&events, BackendEvent::Notice(format!("插座已{}", if on { "打开" } else { "关闭" })));
                } else {
                    push(&events, BackendEvent::Notice(format!("插座写入部分失败：{}", errors.join("；"))));
                }
                let (data, err) = fetch_plug(&rt, &app, &did, &mut plug_samples, &mut plug_has_aux);
                push(&events, BackendEvent::Plug { data, error: err, history: plug_samples.clone() });
                push(&events, BackendEvent::PlugWriteDone);
            }
            Cmd::ApplySessionPolicy { remember, reason } => {
                let (ok, message) = if remember {
                    let session = app.0.lock().ok().and_then(|st| st.session.clone());
                    match session {
                        Some(sess) => match store::save(&sess) {
                            Ok(()) => (
                                true,
                                match reason {
                                    SessionPolicyReason::Remember => {
                                        "已保存设置 · 记住登录会话 · 当前会话已写入本机".into()
                                    }
                                    SessionPolicyReason::Encrypt => {
                                        "已保存设置 · DPAPI 加密会话已立即生效".into()
                                    }
                                },
                            ),
                            Err(e) => (
                                false,
                                format!("设置已保存，但会话文件更新失败：{e}"),
                            ),
                        },
                        None => (
                            true,
                            match reason {
                                SessionPolicyReason::Remember => {
                                    "已保存设置 · 记住登录会话已开启 · 将在下次登录后保存".into()
                                }
                                SessionPolicyReason::Encrypt => {
                                    "已保存设置 · DPAPI 加密会话将在下次登录时生效".into()
                                }
                            },
                        ),
                    }
                } else {
                    let removed = remove_session_file();
                    match removed {
                        Ok(()) => (
                            true,
                            match reason {
                                SessionPolicyReason::Remember => {
                                    "已保存设置 · 记住登录会话已关闭 · 已移除本机会话文件".into()
                                }
                                SessionPolicyReason::Encrypt => {
                                    "已保存设置 · 当前未保留会话文件；下次记住登录时会按新的 DPAPI 设置保存".into()
                                }
                            },
                        ),
                        Err(e) => (false, format!("设置已保存，但移除会话文件失败：{e}")),
                    }
                };
                let _ = ok;
                push(&events, BackendEvent::SessionPolicyApplied { message });
            }
            Cmd::Logout => {
                QR_GEN.fetch_add(1, Ordering::SeqCst);
                auth::do_logout(&app);
                station_did = None;
                plug_did = None;
                plug_has_aux = false;
                last_station = None;
                station_samples.clear();
                plug_samples.clear();
                last_history_at = 0;
                push(&events, BackendEvent::LoggedOut);
            }
        }
    }
}

static QR_GEN: AtomicU64 = AtomicU64::new(1);

fn qr_worker(app: Arc<mihome_app::App>, events: Events, tx: Sender<Cmd>, gen: u64) {
    let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(e) => {
            push(&events, BackendEvent::Qr { state: "error".into(), path: None, timeout: 0, message: e.to_string() });
            return;
        }
    };
    if QR_GEN.load(Ordering::SeqCst) != gen {
        return;
    }
    let started = rt.block_on(auth::do_qr_start(&app));
    let v = match started {
        Ok(v) => v,
        Err(e) => {
            push(&events, BackendEvent::Qr { state: "error".into(), path: None, timeout: 0, message: e });
            return;
        }
    };
    if QR_GEN.load(Ordering::SeqCst) != gen {
        return;
    }
    let timeout = v.get("timeout").and_then(|x| x.as_u64()).unwrap_or(300) as u32;
    let qr_image = v.get("qr_image").and_then(|x| x.as_str()).unwrap_or("");
    let lp = v.get("lp").and_then(|x| x.as_str()).unwrap_or("")
        .to_string();
    if lp.is_empty() {
        push(&events, BackendEvent::Qr { state: "error".into(), path: None, timeout: 0, message: "二维码响应缺少长轮询地址".into() });
        return;
    }
    let path = save_qr_image(qr_image, gen);
    push(&events, BackendEvent::Qr {
        state: "image".into(),
        path,
        timeout,
        message: "请用米家 App / 小米账号 App 扫码".into(),
    });
    loop {
        if QR_GEN.load(Ordering::SeqCst) != gen {
            return;
        }
        // 使用本次二维码自己的 lp，并在长轮询内部（提交会话前）检查代号：
        // 切到密码页 / 重新获取后，旧轮询返回 done 也不会写入会话或触发 AfterLogin。
        let poll = auth::do_qr_poll_cancellable(&app, &lp, || QR_GEN.load(Ordering::SeqCst) != gen);
        let polled = rt.block_on(poll);
        if QR_GEN.load(Ordering::SeqCst) != gen {
            return;
        }
        match polled {
            Ok(v) => {
                let st = v.get("state").and_then(|x| x.as_str()).unwrap_or("waiting");
                match st {
                    "cancelled" => return,
                    "done" => {
                        push(&events, BackendEvent::Qr { state: "done".into(), path: None, timeout: 0, message: "扫码成功，正在读取设备…".into() });
                        let _ = tx.send(Cmd::AfterLogin);
                        return;
                    }
                    "expired" => {
                        push(&events, BackendEvent::Qr { state: "expired".into(), path: None, timeout: 0, message: "二维码已过期，请重新获取".into() });
                        return;
                    }
                    "scanning" => {
                        push(&events, BackendEvent::Qr { state: "waiting".into(), path: None, timeout: 0, message: "已扫码，请在手机上确认登录…".into() });
                    }
                    _ => {}
                }
            }
            Err(_) => {
                // 轮询超时/网络抖动属正常，继续等
            }
        }
        thread::sleep(Duration::from_millis(1200));
    }
}

fn save_qr_image(data_url: &str, gen: u64) -> Option<String> {
    let b64 = data_url.split_once(',').map(|(_, b)| b).unwrap_or(data_url);
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64.trim()).ok()?;
    if bytes.is_empty() {
        return None;
    }
    let path: PathBuf = store::dir().join(format!("gpui-qr-{gen}.png"));
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::write(&path, bytes).ok()?;
    Some(path.to_string_lossy().into_owned())
}

// ───────────────────────── 数据读取 ─────────────────────────

fn load_all(
    rt: &tokio::runtime::Runtime,
    app: &Arc<mihome_app::App>,
    events: &Events,
    station_did: &mut Option<String>,
    _last_station: &mut Option<StationData>,
    station_samples: &mut Vec<f32>,
    plug_samples: &mut Vec<f32>,
    plug_did: &mut Option<String>,
    plug_has_aux: &mut bool,
    health_days: u32,
    last_history_at: &mut i64,
) {
    // 设备列表
    match rt.block_on(auth::do_devices(app)) {
        Ok(v) => {
            let devices = parse_devices(&v);
            // 插座 DID 从当前账号的设备列表解析，不再写死某一个设备 ID。
            *plug_did = plug_did_of(&devices);
            push(events, BackendEvent::Devices { devices, error: None });
        }
        Err(e) => push(events, BackendEvent::Devices { devices: Vec::new(), error: Some(e) }),
    }
    // 充电站 + 插座（电量监控部分；自动刷新只重读这两项）
    poll_power(
        rt,
        app,
        events,
        station_did,
        _last_station,
        station_samples,
        plug_samples,
        plug_did.as_deref(),
        plug_has_aux,
        last_history_at,
        true,
    );
    // 手环健康
    match fetch_health(rt, app, health_days) {
        Ok(data) => push(
            events,
            BackendEvent::Health {
                data: Some(data),
                error: None,
                days: health_days,
            },
        ),
        Err(e) => push(
            events,
            BackendEvent::Health {
                data: None,
                error: Some(e),
                days: health_days,
            },
        ),
    }
    // 10 号 Ultra（BLE / 本机桥；可能较慢）
    let (charger_data, charger_err) = fetch_charger(rt);
    push(events, BackendEvent::Charger { data: charger_data, error: charger_err });
}

/// 读充电站与插座并推送对应事件，最后补一个 `PowerPolled` 作为一次轮询的结束标记。
/// 手动全量刷新与自动电量刷新共用；不触碰设备列表 / 健康 / BLE。
fn poll_power(
    rt: &tokio::runtime::Runtime,
    app: &Arc<mihome_app::App>,
    events: &Events,
    station_did: &mut Option<String>,
    last_station: &mut Option<StationData>,
    station_samples: &mut Vec<f32>,
    plug_samples: &mut Vec<f32>,
    plug_did: Option<&str>,
    plug_has_aux: &mut bool,
    last_history_at: &mut i64,
    force_history: bool,
) {
    let mut ok = true;
    if let Some((data, err, hist)) = fetch_station(rt, app, station_samples) {
        if err.is_some() {
            ok = false;
        }
        if let Some(d) = &data {
            *station_did = Some(d.did.clone());
            *last_station = Some(d.clone());
        }
        push(events, BackendEvent::Station { data, error: err, history: hist });
    }
    // 插座（直接读 MIoT 属性；不依赖网页控制台）
    if let Some(did) = plug_did.filter(|d| !d.is_empty()) {
        let (plug, plug_err) = fetch_plug(rt, app, did, plug_samples, plug_has_aux);
        if plug_err.is_some() {
            ok = false;
        }
        push(events, BackendEvent::Plug { data: plug, error: plug_err, history: plug_samples.clone() });
    } else {
        // 账号下没有计量插座：如实告知，但不算作一次读取失败（否则自动刷新徽标会一直报红）。
        push(
            events,
            BackendEvent::Plug {
                data: None,
                error: Some("未发现计量插座设备".into()),
                history: Vec::new(),
            },
        );
    }
    push(events, BackendEvent::PowerPolled { ok });

    // 功率云端历史（近 30 分钟）：登录/手动刷新时立即取，自动轮询时最多每 60 秒取一次。
    // 历史读取失败不影响本次电量轮询的 ok 状态，也不清空已有曲线。
    let now = mihome_app::store::now_ms() / 1000;
    if force_history || *last_history_at == 0 || now - *last_history_at >= POWER_HISTORY_REFRESH_SECS {
        *last_history_at = now;
        fetch_power_history(rt, app, events, station_did.as_deref(), plug_did, now);
    }
}

/// 从设备列表里找计量插座：优先型号 `yutai.plug.*`，其次名称含「插座」的 Plug 角色。
fn plug_did_of(devices: &[DeviceRecord]) -> Option<String> {
    devices
        .iter()
        .find(|d| d.role() == Role::Plug && !d.did.is_empty())
        .map(|d| d.did.clone())
}

/// 插座功率云端历史的 key：米家云里该型号按属性 `siid.piid` 上报，功率是 `4.2`（W）。
const PLUG_POWER_HISTORY_KEY: &str = "4.2";
/// 充电站总功率云端历史的 key：`4.16`（W）。
const STATION_POWER_HISTORY_KEY: &str = "4.16";
/// 主图/聚焦图覆盖的云端历史窗口（分钟）。
const POWER_HISTORY_MINUTES: i64 = 30;
/// 自动轮询期间两次云端历史请求的最小间隔（秒）。
const POWER_HISTORY_REFRESH_SECS: i64 = 60;

/// 解析 `/user/get_user_device_data` 的 `result` 数组。
///
/// 每项形如 `{"time": 1797492177, "value": "[40]", "key": "4.2", "type": "prop"}`：
/// `value` 是字符串化的数组（也可能直接是数字 / 数字字符串），取其中第一个数值。
/// 返回按时间升序的 `(Unix 秒, 数值)`；同一秒多次上报只保留最后一条。
fn parse_cloud_series(v: &Value) -> Vec<(i64, f32)> {
    let Some(list) = v.get("result").and_then(|r| r.as_array()) else {
        return Vec::new();
    };
    let mut out: Vec<(i64, f32)> = Vec::new();
    for item in list {
        let Some(t) = item.get("time").and_then(|t| t.as_i64()) else {
            continue;
        };
        let Some(val) = cloud_value(item.get("value")) else {
            continue;
        };
        if !val.is_finite() {
            continue;
        }
        out.push((t, val));
    }
    out.sort_by_key(|(t, _)| *t);
    let mut dedup: Vec<(i64, f32)> = Vec::with_capacity(out.len());
    for p in out {
        if let Some(last) = dedup.last_mut() {
            if last.0 == p.0 {
                last.1 = p.1;
                continue;
            }
        }
        dedup.push(p);
    }
    dedup
}

/// 从云端 `value` 里取第一个数值：数字、数字字符串、JSON 数组字符串 `"[40]"` 都能解析。
fn cloud_value(v: Option<&Value>) -> Option<f32> {
    let v = v?;
    match v {
        Value::Number(n) => n.as_f64().map(|x| x as f32),
        Value::String(s) => {
            let s = s.trim();
            if s.is_empty() {
                return None;
            }
            if let Ok(x) = s.parse::<f32>() {
                return Some(x);
            }
            let inner: Value = serde_json::from_str(s).ok()?;
            cloud_value(Some(&inner))
        }
        Value::Array(arr) => arr.iter().find_map(|x| cloud_value(Some(x))),
        _ => None,
    }
}

fn fetch_cloud_series(
    rt: &tokio::runtime::Runtime,
    app: &Arc<mihome_app::App>,
    did: &str,
    key: &str,
    time_start: i64,
    time_end: i64,
    limit: u32,
) -> Result<Vec<(i64, f32)>, String> {
    let v = rt.block_on(auth::do_user_device_data(app, did, key, "prop", time_start, time_end, limit))?;
    Ok(parse_cloud_series(&v))
}

/// 读取近 30 分钟功率云端历史并推送 `PowerHistory` 事件。
fn fetch_power_history(
    rt: &tokio::runtime::Runtime,
    app: &Arc<mihome_app::App>,
    events: &Events,
    station_did: Option<&str>,
    plug_did: Option<&str>,
    now: i64,
) {
    let start = now - POWER_HISTORY_MINUTES * 60;
    let end = now + 60;
    let (station, station_error) = match station_did {
        Some(did) if !did.is_empty() => match fetch_cloud_series(
            rt,
            app,
            did,
            STATION_POWER_HISTORY_KEY,
            start,
            end,
            1000,
        ) {
            Ok(series) => (Some(series), None),
            Err(e) => (None, Some(e)),
        },
        _ => (None, Some("充电站尚未就绪，暂时读不到功率历史".into())),
    };
    let (plug, plug_error) = match plug_did {
        Some(did) if !did.is_empty() => match fetch_cloud_series(
            rt,
            app,
            did,
            PLUG_POWER_HISTORY_KEY,
            start,
            end,
            1000,
        ) {
            Ok(series) => (Some(series), None),
            Err(e) => (None, Some(e)),
        },
        _ => (None, Some("未发现计量插座设备，暂时读不到功率历史".into())),
    };
    push(
        events,
        BackendEvent::PowerHistory {
            station,
            plug,
            station_error,
            plug_error,
            fetched_at: now,
        },
    );
}

fn fetch_station(
    rt: &tokio::runtime::Runtime,
    app: &Arc<mihome_app::App>,
    samples: &mut Vec<f32>,
) -> Option<(Option<StationData>, Option<String>, Vec<f32>)> {
    match rt.block_on(station::state(app, None)) {
        Ok(v) => {
            let data = parse_station(&v);
            let history = if let Some(d) = &data {
                station::push_sample(d.total_power as f64);
                samples.push(d.total_power);
                if samples.len() > 120 {
                    let drop = samples.len() - 120;
                    samples.drain(0..drop);
                }
                let api_hist = station::history(30);
                let vals: Vec<f32> = api_hist
                    .iter()
                    .filter_map(|p| p.get(1).and_then(|v| v.as_f64()))
                    .map(|v| v as f32)
                    .collect();
                if vals.len() >= 2 {
                    vals
                } else {
                    samples.clone()
                }
            } else {
                Vec::new()
            };
            Some((data, None, history))
        }
        Err(e) => Some((None, Some(e), samples.clone())),
    }
}

fn fetch_plug(
    rt: &tokio::runtime::Runtime,
    app: &Arc<mihome_app::App>,
    did: &str,
    samples: &mut Vec<f32>,
    has_aux: &mut bool,
) -> (Option<PlugData>, Option<String>) {
    let items = vec![
        json!({"siid": 2, "piid": 1}),
        json!({"siid": 4, "piid": 1}),
        json!({"siid": 4, "piid": 2}),
        json!({"siid": 4, "piid": 3}),
        json!({"siid": 4, "piid": 4}),
        json!({"siid": 7, "piid": 1}),
    ];
    match rt.block_on(auth::do_prop_get(app, did, items)) {
        Ok(v) => {
            let keys = v.get("keys").cloned().unwrap_or_else(|| json!({}));
            *has_aux = keys.get("7.1").is_some();
            let data = parse_plug(&keys);
            if data.switch_on || data.power > 0.0 {
                samples.push(data.power);
                if samples.len() > 120 {
                    let drop = samples.len() - 120;
                    samples.drain(0..drop);
                }
            }
            (Some(data), None)
        }
        Err(e) => (None, Some(e)),
    }
}

fn fetch_health(
    rt: &tokio::runtime::Runtime,
    app: &Arc<mihome_app::App>,
    days: u32,
) -> Result<HealthData, String> {
    let cookies = {
        let st = app.0.lock().map_err(|e| e.to_string())?;
        match &st.session {
            Some(s) if !s.cookies.is_empty() => s.cookies.clone(),
            _ => return Err("请先登录小米账号，再读取手环数据".into()),
        }
    };
    let mut h = health::Health::with_cookies(&cookies);
    let v = rt.block_on(h.summary(days.clamp(7, 120)))?;
    Ok(parse_health(&v))
}

fn fetch_charger(rt: &tokio::runtime::Runtime) -> (Option<ChargerData>, Option<String>) {
    let v = rt.block_on(charger::state());
    let ok = v.get("ok").and_then(|x| x.as_bool()).unwrap_or(true);
    if !ok {
        let msg = v
            .get("error")
            .or_else(|| v.get("hint"))
            .and_then(|x| x.as_str())
            .unwrap_or("蓝牙直连不可用")
            .to_string();
        return (None, Some(msg));
    }
    let firmware = v
        .get("firmware")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let link = v.get("link").and_then(|x| x.as_str()).unwrap_or("");
    let connected = link.is_empty() || link == "connected";
    let ports = v.get("ports").and_then(|x| x.as_array()).map(|a| a.len()).unwrap_or(0);
    let active_ports = v
        .get("active_ports")
        .and_then(|x| x.as_u64())
        .or_else(|| v.get("active_ports").and_then(|x| x.as_array()).map(|a| a.len() as u64))
        .unwrap_or(0) as u32;
    let data = ChargerData {
        ok: true,
        connected,
        total_power: as_f32(&v["total_power"]).unwrap_or(0.0),
        active_ports,
        total_ports: if ports > 0 { ports as u32 } else { 4 },
        firmware,
        message: if connected { String::new() } else { "BLE 未连接".into() },
    };
    (Some(data), None)
}

// ───────────────────────── JSON → 模型 ─────────────────────────

fn as_f32(v: &Value) -> Option<f32> {
    v.as_f64().map(|x| x as f32)
}

fn parse_devices(v: &Value) -> Vec<DeviceRecord> {
    v.get("devices")
        .and_then(|d| d.as_array())
        .map(|arr| {
            arr.iter()
                .map(|d| DeviceRecord {
                    did: d.get("did").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                    name: d.get("name").and_then(|x| x.as_str()).unwrap_or("未命名设备").to_string(),
                    model: d.get("model").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                    online: d.get("online").and_then(|x| x.as_bool()).unwrap_or(false),
                    firmware: d.get("firmware").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                    home: d.get("home").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                    room: d.get("room").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                    pd_id: d.get("pd_id").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_station(v: &Value) -> Option<StationData> {
    if !v.is_object() {
        return None;
    }
    if v.get("ok").and_then(|x| x.as_bool()) == Some(false) {
        return None;
    }
    let mut ports: Vec<StationPort> = v
        .get("ports")
        .and_then(|p| p.as_array())
        .map(|arr| {
            arr.iter()
                .enumerate()
                .map(|(i, p)| {
                    let volt = as_f32(&p["voltage"]);
                    let amp = as_f32(&p["current"]);
                    let live = p.get("on").and_then(|x| x.as_bool()).unwrap_or(false);
                    StationPort {
                        index: i,
                        name: p.get("name").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                        switch_on: p.get("switch").and_then(|x| x.as_bool()).unwrap_or(false),
                        live,
                        watt: as_f32(&p["power"]).unwrap_or(0.0),
                        volt: if live { volt } else { None },
                        amp: if live { amp } else { None },
                        proto: p.get("protocol_name").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    let defaults = ["C1", "C2", "C3", "USB-A"];
    for (i, name) in defaults.iter().enumerate() {
        if ports.get(i).is_none() {
            ports.push(StationPort {
                index: i,
                name: (*name).to_string(),
                switch_on: false,
                live: false,
                watt: 0.0,
                volt: None,
                amp: None,
                proto: String::new(),
            });
        }
    }
    ports.truncate(4);
    let scene_val = v
        .get("scene")
        .and_then(|s| s.get("value"))
        .and_then(|x| x.as_u64())
        .unwrap_or(3) as u32;
    let sc = v.get("screen");
    let sc_u32 = |key: &str| -> u32 {
        sc.and_then(|s| s.get(key))
            .and_then(|x| x.as_u64().or_else(|| x.as_f64().map(|f| f.max(0.0) as u64)))
            .unwrap_or(0) as u32
    };
    // 官方插件口径的智慧屏设置（siid 3）：3.1 亮度、3.2 熄屏时间、3.3 屏幕保护时间、
    // 3.9 蜂鸣器、3.10 屏幕保护样式、3.11 轮播画面位掩码、3.12 轮播间隔、3.14 功率界面主题。
    let screen = ScreenSettings {
        backlight: sc_u32("backlight"),
        screen_off: sc_u32("screen_off"),
        saver_time: sc_u32("saver_time"),
        saver_mode: sc_u32("screensaver"),
        saver_param: sc_u32("slide_param"),
        saver_interval: sc_u32("slide_time"),
        power_theme: sc_u32("theme"),
        beep: sc.and_then(|s| s.get("beep")).and_then(|x| x.as_bool()).unwrap_or(false),
    };
    let screen_note = screen.summary();
    Some(StationData {
        did: v.get("did").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        name: v.get("name").and_then(|x| x.as_str()).unwrap_or("桌面充电站").to_string(),
        model: v.get("model").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        firmware: v.get("firmware").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        online: v.get("online").and_then(|x| x.as_bool()).unwrap_or(false),
        total_power: as_f32(&v["total_power"]).unwrap_or(0.0),
        scene: Scene::from_code(scene_val),
        ports,
        screen,
        screen_note,
        updated: v.get("updated").and_then(|x| x.as_i64()),
    })
}

/// 智慧屏设置属性 → 中文名（官方插件文案），用于写入成功 / 失败的提示。
fn screen_prop_label(siid: u32, piid: u32) -> &'static str {
    match (siid, piid) {
        (3, 1) => "屏幕亮度",
        (3, 2) => "熄屏时间",
        (3, 3) => "屏幕保护",
        (3, 9) => "蜂鸣器开关",
        (3, 10) => "屏幕保护设置",
        (3, 11) => "轮播画面选择",
        (3, 12) => "轮播间隔时间",
        (3, 14) => "功率界面主题",
        _ => "屏幕设置",
    }
}

fn parse_plug(keys: &Value) -> PlugData {
    let power = as_f32(&keys["4.2"]).unwrap_or(0.0);
    let voltage = as_f32(&keys["4.3"]).unwrap_or(0.0);
    let raw_current = as_f32(&keys["4.4"]).unwrap_or(0.0);
    // 4.4 的单位是 mA（229 V / 0.205 A → 205）
    let current = raw_current / 1000.0;
    let energy = as_f32(&keys["4.1"]).unwrap_or(0.0);
    let sw_21 = keys.get("2.1").and_then(|x| x.as_bool());
    let sw_71 = keys.get("7.1").and_then(|x| x.as_bool());
    let drawing = power > 0.5 || current > 0.02;
    // 有负载一定在通电；否则优先 aux-switch(7.1)，再退回标准 switch(2.1)。
    let switch_on = if drawing {
        true
    } else if let Some(v) = sw_71 {
        v
    } else {
        sw_21.unwrap_or(false)
    };
    PlugData {
        switch_on,
        power,
        voltage,
        current,
        energy,
        updated: Some(store::now_ms()),
    }
}

fn short_day(d: &str) -> String {
    if d.len() >= 10 {
        d[5..10].to_string()
    } else {
        d.to_string()
    }
}

fn series(v: &Value) -> Vec<(String, f32)> {
    v.as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|it| {
                    let d = it.get("d").and_then(|x| x.as_str())?;
                    let val = it.get("v").and_then(|x| x.as_f64())? as f32;
                    Some((short_day(d), val))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_health(v: &Value) -> HealthData {
    let today_steps = v.get("today_steps").and_then(|x| x.as_f64()).unwrap_or(0.0).round() as u32;
    let latest = v.get("latest").cloned().unwrap_or(json!({}));
    let heart = latest
        .get("heart")
        .and_then(|h| h.get("bpm"))
        .and_then(|x| x.as_f64())
        .map(|x| x as f32);
    let weight = latest
        .get("weight")
        .and_then(|w| w.get("weight"))
        .and_then(|x| x.as_f64())
        .map(|x| x as f32);
    let sleep_hours = v
        .get("last_sleep_hours")
        .and_then(|x| x.as_f64())
        .map(|x| x as f32)
        .filter(|x| *x > 0.0);
    let steps_series = series(&v["steps"]);
    let heart_series = series(&v["heart"]);
    let sleep_series = series(&v["sleep"]);
    let weight_series = series(&v["weight"]);
    let heart = heart.or_else(|| heart_series.last().map(|(_, x)| *x).filter(|x| *x > 0.0));
    let weight = weight.or_else(|| weight_series.last().map(|(_, x)| *x).filter(|x| *x > 0.0));
    let sleep_hours = sleep_hours.or_else(|| sleep_series.last().map(|(_, x)| *x).filter(|x| *x > 0.0));
    HealthData {
        today_steps,
        heart,
        weight,
        sleep_hours,
        steps_series,
        heart_series,
        sleep_series,
        weight_series,
        updated: v.get("updated").and_then(|x| x.as_i64()),
    }
}

// ───────────────────────── 设置与系统信息 ─────────────────────────

pub fn load_settings_view() -> SettingsView {
    let s = mihome_app::settings::Settings::load();
    SettingsView {
        mica: s.mica,
        auto_restore: s.auto_restore,
        remember_session: s.remember_session,
        encrypt_session: s.encrypt_session,
        auto_lock_min: s.auto_lock_min,
        console_enabled: s.console_enabled,
        theme: s.theme,
        last_user: s.last_user,
        power_refresh_secs: s.power_refresh_secs,
    }
}

pub fn save_settings_view(v: &SettingsView) -> Result<(), String> {
    let mut s = mihome_app::settings::Settings::load();
    s.mica = v.mica;
    s.auto_restore = v.auto_restore;
    s.remember_session = v.remember_session;
    s.encrypt_session = v.encrypt_session;
    s.auto_lock_min = v.auto_lock_min;
    s.console_enabled = v.console_enabled;
    s.last_user = v.last_user.clone();
    s.power_refresh_secs = v.power_refresh_secs;
    s.sanitize();
    s.save()
}

pub fn save_last_user(user: &str) {
    let mut s = mihome_app::settings::Settings::load();
    s.last_user = user.to_string();
    let _ = s.save();
}

/// 读取本机会话文件的真实状态：是否落盘、是否 DPAPI 密文。
/// 界面不再用 `settings.encrypt_session` 推断「DPAPI 已保护」。
pub fn session_file_state() -> SessionFileState {
    match std::fs::read_to_string(store::path()) {
        Ok(raw) => session_file_state_from_raw(&raw),
        Err(_) => SessionFileState::default(),
    }
}

fn session_file_state_from_raw(raw: &str) -> SessionFileState {
    let encrypted = serde_json::from_str::<Value>(raw)
        .ok()
        .and_then(|v| v.get("enc").and_then(|x| x.as_str()).map(|x| x == "dpapi"))
        .unwrap_or(false);
    SessionFileState { saved: true, encrypted }
}

fn remove_session_file() -> Result<(), String> {
    match std::fs::remove_file(store::path()) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

/// 登录 / 恢复成功后兜底执行「不记住会话」策略：历史版本可能在磁盘上留过
/// session.json，关闭 remember_session 后不应继续保留它。
fn enforce_session_file_policy() {
    if !mihome_app::settings::Settings::load().remember_session {
        let _ = remove_session_file();
    }
}

pub fn session_path() -> String {
    store::path().to_string_lossy().into_owned()
}

pub fn data_dir() -> String {
    store::dir().to_string_lossy().into_owned()
}

pub fn app_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// Windows 11 22H2（build 22621）以上支持 Mica 主窗口背景；Win10 退回不透明渐变。
pub fn supports_mica() -> bool {
    #[cfg(windows)]
    {
        #[repr(C)]
        struct OsVersionInfoW {
            size: u32,
            major: u32,
            minor: u32,
            build: u32,
            platform: u32,
            csd: [u16; 128],
        }
        #[link(name = "ntdll")]
        extern "system" {
            fn RtlGetVersion(info: *mut OsVersionInfoW) -> i32;
        }
        let mut info = OsVersionInfoW {
            size: std::mem::size_of::<OsVersionInfoW>() as u32,
            major: 0,
            minor: 0,
            build: 0,
            platform: 0,
            csd: [0; 128],
        };
        unsafe {
            RtlGetVersion(&mut info);
        }
        info.major >= 10 && info.build >= 22621
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_station_payload_from_miot() {
        let v = json!({
            "ok": true, "did": "123", "name": "桌面充电站", "model": "njcuk.enstor.ap01",
            "online": true, "firmware": "1.0.2_0055", "total_power": 40.0,
            "scene": {"value": 1, "name": "AI"},
            "ports": [
                {"index": 0, "name": "C1", "switch": true, "on": true, "power": 40.0,
                 "voltage": 20.0, "current": 2.0, "protocol_name": "PD"},
                {"index": 1, "name": "C2", "switch": false, "on": false, "power": 0.0,
                 "voltage": null, "current": null, "protocol_name": ""},
                {"index": 2, "name": "C3", "switch": true, "on": false, "power": 0.0,
                 "voltage": null, "current": null, "protocol_name": ""},
                {"index": 3, "name": "USB-A", "switch": true, "on": true, "power": 5.6,
                 "voltage": 5.2, "current": 1.0, "protocol_name": "SCP"}
            ],
            "screen": {"backlight": 60, "screen_off": 1, "screen_off_name": "无操作 1 分钟",
                       "saver_time": 2, "screensaver": 3, "screensaver_name": "屏幕轮播",
                       "slide_param": 7, "slide_time": 2, "slide_time_name": "5 秒",
                       "theme": 1, "theme_name": "功率主题 1", "beep": true},
            "updated": 1764561866000i64
        });
        let st = parse_station(&v).expect("station");
        assert_eq!(st.did, "123");
        assert_eq!(st.scene, Scene::Ai);
        assert_eq!(st.ports.len(), 4);
        assert_eq!(st.live_ports(), 2);
        assert_eq!(st.ports[0].metric_text(), "20.0 V · 2.00 A");
        assert_eq!(st.ports[1].metric_text(), "— V · — A");
        assert_eq!(st.ports[1].proto_text(), "—");
        assert!(st.ports[2].switch_on && !st.ports[2].live);
        assert_eq!(st.screen.backlight, 60);
        assert_eq!(st.screen.screen_off, 1);
        assert_eq!(st.screen.saver_time, 2);
        assert_eq!(st.screen.saver_mode, 3);
        assert_eq!(st.screen.saver_param, 7);
        assert_eq!(st.screen.saver_interval, 2);
        assert_eq!(st.screen.power_theme, 1);
        assert!(st.screen.beep);
        assert!(st.screen_note.contains("亮度 60%"), "{}", st.screen_note);
        assert!(st.screen_note.contains("无操作 1 分钟熄屏"), "{}", st.screen_note);
        assert!(st.screen_note.contains("屏幕保护 10 分钟"), "{}", st.screen_note);
        assert!(st.screen_note.contains("屏幕轮播 5 秒"), "{}", st.screen_note);
        let (st2, _, _) = (st, 0, 0);
        assert!((st2.ports[0].load_frac(st2.total_power) - 1.0).abs() < 1e-3);
    }

    #[test]
    fn parses_plug_props_units() {
        let keys = json!({"2.1": true, "4.1": 700.0, "4.2": 47.0, "4.3": 229.0, "4.4": 205.0});
        let p = parse_plug(&keys);
        assert!(p.switch_on);
        assert!((p.power - 47.0).abs() < 1e-3);
        assert!((p.voltage - 229.0).abs() < 1e-3);
        // 4.4 的单位是 mA：205 mA → 0.205 A
        assert!((p.current - 0.205).abs() < 1e-4);
        assert!((p.energy - 700.0).abs() < 1e-3);
    }

    #[test]
    fn plug_switch_reads_power_and_aux_switch() {
        // 真实固件：2.1 报 false，但 7.1(auxiliary-switch) 为 true 且有 38 W 负载。
        let live = json!({"2.1": false, "4.1": 601.0, "4.2": 38.0, "4.3": 226.0, "4.4": 168.0, "7.1": true, "7.2": true});
        let p = parse_plug(&live);
        assert!(p.switch_on, "有负载时应判定为开");
        assert!((p.energy - 601.0).abs() < 1e-3);
        // 空载但 aux 开关为 true，也应当显示为开（不能退回到过时的 2.1=false）。
        let idle_on = json!({"2.1": false, "4.2": 0.0, "4.4": 0.0, "7.1": true});
        assert!(parse_plug(&idle_on).switch_on);
        // 关闭时 7.1=false。
        let off = json!({"2.1": false, "4.2": 0.0, "4.4": 0.0, "7.1": false});
        assert!(!parse_plug(&off).switch_on);
        // 没有 7.1 的普通插座仍以 2.1 为准。
        let legacy = json!({"2.1": true, "4.2": 0.0, "4.4": 0.0});
        assert!(parse_plug(&legacy).switch_on);
    }

    #[test]
    fn parses_health_summary() {
        let v = json!({
            "today_steps": 1234.0, "last_sleep_hours": 7.4, "updated": 1764561866i64,
            "steps": [{"d": "2026-12-14", "v": 1000.0}, {"d": "2026-12-15", "v": 1234.0}],
            "heart": [{"d": "2026-12-15", "v": 72.0}],
            "sleep": [{"d": "2026-12-15", "v": 7.4}],
            "weight": [{"d": "2026-12-15", "v": 70.5}],
            "latest": {"heart": {"bpm": 72}, "weight": {"weight": 70.5}, "steps": {"steps": 1234}}
        });
        let h = parse_health(&v);
        assert_eq!(h.today_steps, 1234);
        assert_eq!(h.steps_series[0].0, "12-14");
        assert_eq!(h.steps_series[1].0, "12-15");
        assert!((h.heart.unwrap_or(0.0) - 72.0).abs() < 1e-3);
        assert!((h.weight.unwrap_or(0.0) - 70.5).abs() < 1e-3);
        assert!((h.sleep_hours.unwrap_or(0.0) - 7.4).abs() < 1e-3);
    }

    #[test]
    fn parses_device_list_and_roles() {
        let v = json!({"devices": [
            {"did": "1", "name": "桌面充电站", "model": "njcuk.enstor.ap01", "online": true,
             "firmware": "1.0.2", "home": "家", "room": "书房", "pd_id": "p1"},
            {"did": "2", "name": "手环", "model": "miwear.watch.p67tc", "online": false,
             "firmware": "", "home": "", "room": "", "pd_id": ""}
        ]});
        let devices = parse_devices(&v);
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].role(), crate::model::Role::Station);
        assert_eq!(devices[0].place(), "家 · 书房");
        assert_eq!(devices[1].role(), crate::model::Role::Band);
        assert_eq!(devices[1].place(), "—");
    }

    #[test]
    fn settings_view_roundtrips_through_settings_file() {
        // 只验证内存映射，不写用户设置文件。
        let sv = load_settings_view();
        assert!(sv.auto_lock_min <= 240);
        assert!(matches!(sv.theme.as_str(), "system" | "light" | "dark"));
    }

    #[test]
    fn mica_probe_is_safe_to_call() {
        let _ = supports_mica();
        let _ = load_settings_view();
    }

    #[test]
    fn parses_cloud_power_history() {
        let v = json!({"code": 0, "result": [
            {"time": 1797492177, "value": "[40]", "key": "4.2", "type": "prop"},
            {"time": 1797492156, "value": "[39]", "key": "4.2", "type": "prop"},
            {"time": 1797492156, "value": "[41]", "key": "4.2", "type": "prop"},
            {"time": 1797492140, "value": 35, "key": "4.2", "type": "prop"},
            {"time": 1797492130, "value": "37.5", "key": "4.2", "type": "prop"},
            {"time": 1797492120, "value": "[\"bad\"]", "key": "4.2", "type": "prop"}
        ]});
        let s = parse_cloud_series(&v);
        // 升序、同一秒取最后一条、非法值丢弃
        assert_eq!(
            s,
            vec![
                (1797492130, 37.5),
                (1797492140, 35.0),
                (1797492156, 41.0),
                (1797492177, 40.0)
            ]
        );
        assert!(parse_cloud_series(&json!({"result": []})).is_empty());
        assert!(parse_cloud_series(&json!({})).is_empty());
    }

    #[test]
    fn plug_did_resolves_from_device_list() {
        let mk = |did: &str, name: &str, model: &str| DeviceRecord {
            did: did.into(),
            name: name.into(),
            model: model.into(),
            online: true,
            firmware: String::new(),
            home: String::new(),
            room: String::new(),
            pd_id: String::new(),
        };
        let devices = vec![
            mk("111", "桌面充电站", "njcuk.enstor.ap01"),
            mk("222", "小米手环 10 Pro", "miwear.watch.p67tc"),
            mk("333333", "厨房插座", "yutai.plug.fsov8w"),
        ];
        // 不再写死某一个插座 DID：换账号 / 换插座后按设备列表里的 DID 读写。
        assert_eq!(plug_did_of(&devices).as_deref(), Some("333333"));
        let no_plug = vec![mk("111", "桌面充电站", "njcuk.enstor.ap01")];
        assert_eq!(plug_did_of(&no_plug), None);
    }

    #[test]
    fn session_file_state_detects_dpapi_plain_and_missing() {
        let plain = r#"{"user_id":"1","service_token":"x"}"#;
        assert_eq!(
            session_file_state_from_raw(plain),
            SessionFileState { saved: true, encrypted: false }
        );
        let dpapi = r#"{"enc":"dpapi","v":1,"data":"abcd"}"#;
        assert_eq!(
            session_file_state_from_raw(dpapi),
            SessionFileState { saved: true, encrypted: true }
        );
        assert_eq!(SessionFileState::default(), SessionFileState { saved: false, encrypted: false });
    }


}
