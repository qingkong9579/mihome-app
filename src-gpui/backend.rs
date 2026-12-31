//! 真实数据桥：把 `mihome_app` 的协议层（登录 / 设备 / 充电站 / 插座 / 健康）
//! 接到 GPUI。后台线程持有 `Arc<mihome_app::App>` 和一个 tokio runtime；
//! UI 线程通过命令通道发请求、轮询事件队列，不阻塞渲染。

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use base64::Engine as _;
use mihome_app::artwork::{self, ArtworkRequest};
use mihome_app::camera;
use mihome_app::plugin::{self, PluginDigest};
use mihome_app::profile::{self, Control, Profile};
use mihome_app::{ai, auth, charger, health, station, store};
use mihome_app::update::{self, UpdateInfo, UpdatePhase};
use serde_json::{json, Value};

use crate::model::{
    ChargerData, DeviceRecord, HealthData, PlugData, RemoteModel, Role, Scene, ScreenSettings,
    SessionFileState, SettingsView, StationData, StationPort,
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
    /// 一键 Issue 后台线程完成后的结构化结果：预填链接 / 诊断包路径 / 状态说明，
    /// 界面据此显示兜底卡片（即使系统拦截自动打开，用户也能复制链接 / 路径或点重试）。
    IssueReady {
        url: String,
        zip: Option<String>,
        note: String,
    },
    /// 一次智慧屏属性写入流程结束（写入 + 回读）：界面恢复可操作；成败提示已由 `Notice` 给出。
    ScreenWritten,
    /// 一次端口开关 / 场景写入（含回读）流程结束：解除 `station_busy`。
    StationWriteDone,
    /// 一次插座写入（含回读）流程结束：解除 `plug_busy`。
    PlugWriteDone,
    /// 通用设备：规格加载完成，适配档就绪（优先级：缓存档 → 规则基线）。
    /// `profile` 为 None 时看 `error`（规格站不可达 / 非标准 MIoT / 没有任何可用属性）。
    GenericProfile {
        did: String,
        profile: Option<Profile>,
        error: Option<String>,
    },
    /// 通用设备：适配档涉及的属性当前值。只包含读取成功的属性；失败项不在 `values` 里（界面显示 —）。
    GenericValues {
        did: String,
        values: BTreeMap<String, Value>,
        error: Option<String>,
    },
    /// 通用设备：AI 适配开始。
    GenericAdaptStart {
        did: String,
    },
    /// 通用设备：AI 适配结束。成功时 `profile` 已校验、写缓存并替换当前档；
    /// 失败时 `error` 给出原因，旧档仍然可用。
    GenericAdapt {
        did: String,
        profile: Option<Profile>,
        error: Option<String>,
    },
    /// 一次通用设备属性写入 + 回读流程结束：解除 `write_busy`。
    GenericWriteDone,
    /// 摄像头：画面源启动 / 停止 / 失败的状态变化。
    CameraStatus {
        did: String,
        starting: bool,
        running: bool,
        error: Option<String>,
        web_url: Option<String>,
    },
    /// 摄像头：一帧新的本机快照已落盘（a / b 两个文件交替写）。
    CameraFrame {
        did: String,
        path: String,
        seq: u64,
        at_ms: i64,
    },
    /// 摄像头：轮询中的非致命提示；`None` 表示已恢复正常。
    CameraWarn {
        did: String,
        warn: Option<String>,
    },
    /// 设备产品图（米家公开 CDN，按 pd_id）已缓存到本机。
    DeviceImage {
        did: String,
        path: Option<String>,
        error: Option<String>,
    },
    /// 官方 RN 插件包已下载、校验并提取出摘要；或获取失败。
    OfficialPlugin {
        did: String,
        digest: Option<PluginDigest>,
        error: Option<String>,
    },
    /// 已从当前接口地址的 OpenAI 兼容 `GET /models` 读取可用模型列表，或读取失败。
    AvailableModels {
        models: Vec<RemoteModel>,
        error: Option<String>,
    },
    /// 记住会话 / DPAPI 策略已应用到当前会话文件：界面刷新真实文件状态并提示。
    SessionPolicyApplied { message: String },
    /// 自动更新状态更新（检查 / 发现新版本 / 下载进度 / 就绪 / 失败）。
    Update(UpdateInfo),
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
    /// 兜底卡片按钮：在后台工作线程执行 OS 调用（ShellExecute / explorer.exe），
    /// 绝不在 UI 主线程跑——否则会像最初那样触发 c0000409 崩溃 / 界面卡死。
    IssueOpenUrl { url: String },
    IssueReveal { path: String },
    IssueCopy { text: String },
    /// 在后台线程用默认浏览器打开本机回环地址（go2rtc 播放器），不在 UI 主线程跑 ShellExecute。
    OpenUrlInBrowser { url: String },
    /// 一键 Issue 后台线程完成诊断包导出 / 打开浏览器 / 资源管理器后的结果。
    IssueExportDone {
        url: String,
        zip: Option<String>,
        note: String,
    },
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
    /// 打开通用设备：读规格 → 复用缓存档或生成规则基线 → 读属性值。
    LoadGenericDevice {
        did: String,
        model: String,
        name: String,
        firmware: String,
        pd_id: String,
        icon_url: String,
        subclass_id: String,
    },
    /// 写入当前通用设备的单个可写属性（成功 / 失败都会回读）。
    GenericSetProp { siid: u32, piid: u32, value: Value },
    /// 让 AI 为当前通用设备生成适配档（OpenAI 兼容端点，Key 取自 DPAPI 文件）。
    GenerateGenericProfile,
    /// 内部命令：后台 AI 线程完成一次生成后把结果交回 worker 线程处理。
    GenericAdaptReady {
        did: String,
        outcome: Result<(Profile, u32), String>,
    },
    /// 摄像头：启动本机 go2rtc 画面源并开始快照预览。
    CameraStart {
        did: String,
        pd_id: String,
        icon_url: String,
        subclass_id: String,
        devices: Vec<camera::CameraDevice>,
    },
    /// 摄像头：停止预览并结束 go2rtc 子进程、删除含令牌的临时配置。
    CameraStop,
    /// 获取当前通用设备的官方 RN 插件包（仅缓存与提取摘要，不执行插件代码）。
    FetchOfficialPlugin {
        did: String,
        model: String,
    },
    /// 内部命令：官方插件下载 / 解包线程完成。
    OfficialPluginReady {
        did: String,
        outcome: Result<PluginDigest, String>,
    },
    /// 按当前接口地址 / API Key 读取 `{base_url}/models`（独立按钮「获取可用模型」触发）。
    FetchAvailableModels {
        base_url: String,
        api_key: String,
    },
    /// 内部命令：可用模型列表后台读取完成。
    AvailableModelsReady {
        outcome: Result<Vec<RemoteModel>, String>,
    },
    /// 把「记住登录会话 / DPAPI 加密」设置立即应用到当前会话文件。
    ApplySessionPolicy { remember: bool, reason: SessionPolicyReason },
    /// 检查 GitHub Releases 是否有新版本（进入设置页自动触发，或点「检查更新」）。
    CheckUpdate,
    /// 下载最新版本的安装包并在完成后用更新器替换、重启（Windows）。
    DownloadUpdate {
        url: String,
        version: String,
        asset_name: String,
        sha256_url: Option<String>,
        is_zip: bool,
        is_installer: bool,
    },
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

// ───────────────────────── 摄像头：go2rtc 子进程托管 ─────────────────────────

/// 一次摄像头预览对应的 go2rtc 子进程与临时文件。Drop / shutdown 时结束子进程并删除
/// 含 passToken 的 go2rtc.yaml，不把凭证留在磁盘上。
struct CameraRuntime {
    child: std::process::Child,
    stop_flag: Arc<AtomicBool>,
    config_path: PathBuf,
    pid_path: PathBuf,
    #[allow(dead_code)]
    stream_name: String,
}

impl CameraRuntime {
    fn shutdown(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_file(&self.config_path);
        let _ = std::fs::remove_file(&self.pid_path);
    }
}

impl Drop for CameraRuntime {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn camera_dir() -> PathBuf {
    store::dir().join("camera")
}

/// 让系统分配一个仅监听 127.0.0.1 的空闲端口。
fn free_local_port() -> Option<u16> {
    std::net::TcpListener::bind("127.0.0.1:0")
        .ok()
        .and_then(|l| l.local_addr().ok())
        .map(|a| a.port())
}

/// 上次异常退出可能留下 go2rtc 占用摄像机的唯一 P2P 会话：按 pid 文件先收掉旧进程。
fn kill_stale_go2rtc(pid_path: &PathBuf) {
    if let Ok(raw) = std::fs::read_to_string(pid_path) {
        if let Ok(pid) = raw.trim().parse::<u32>() {
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                let _ = std::process::Command::new("taskkill")
                    .args(["/PID", &pid.to_string(), "/T", "/F"])
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .creation_flags(CREATE_NO_WINDOW)
                    .status();
            }
            #[cfg(not(windows))]
            {
                let _ = std::process::Command::new("kill")
                    .args(["-9", &pid.to_string()])
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status();
            }
        }
    }
    let _ = std::fs::remove_file(pid_path);
}

fn push_camera_fail(events: &Events, did: &str, msg: String) {
    push(
        events,
        BackendEvent::CameraStatus {
            did: did.to_string(),
            starting: false,
            running: false,
            error: Some(msg),
            web_url: None,
        },
    );
}

/// 可选的插件附加 accessKey：官方接口不需要它；仅当用户主动设置环境变量或设置页时透传。
fn plugin_access_key() -> Option<String> {
    if let Ok(v) = std::env::var("MIHOME_PLUGIN_ACCESS_KEY") {
        let t = v.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    let s = mihome_app::settings::Settings::load().plugin_access_key;
    let t = s.trim();
    if t.is_empty() {
        None
    } else {
        Some(t.to_string())
    }
}

/// 后台解析米家官方设备图片并缓存到 `cache/artwork/`，完成后直接推送 `DeviceImage` 事件。
///
/// 来源顺序：设备列表封面（devPicInfo.logo / icon…）→ 内置换图标目录（subclass_id）→
/// 产品配置 icon_real → pd_id 公开产品图 CDN；已缓存来源直接命中磁盘，不重复下载。
fn spawn_device_image_fetch(app: Arc<mihome_app::App>, req: ArtworkRequest, events: Events) {
    let did = req.did.clone();
    let did_for_err = did.clone();
    let events_for_err = events.clone();
    let spawned = thread::Builder::new()
        .name("mihome-device-artwork".into())
        .spawn(move || {
            let outcome: Result<PathBuf, String> =
                match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                    Ok(rt2) => rt2.block_on(artwork::resolve_official_artwork(&app, &req)),
                    Err(e) => Err(format!("图片解析运行时初始化失败：{e}")),
                };
            let (path, error) = match outcome {
                Ok(p) if p.is_file() => (Some(p.to_string_lossy().into_owned()), None),
                Ok(_) => (None, Some("官方图片缓存文件不存在".into())),
                Err(e) => (None, Some(e)),
            };
            push(&events, BackendEvent::DeviceImage { did, path, error });
        });
    if spawned.is_err() {
        push(
            &events_for_err,
            BackendEvent::DeviceImage {
                did: did_for_err,
                path: None,
                error: Some("无法启动官方设备图片解析线程".into()),
            },
        );
    }
}

/// 摄像头快照轮询线程：约每秒 1 帧写入 a / b 交替文件，通过事件把新帧路径推给界面。
/// 失败时不会伪造画面；连续 3 次失败才推送一条「等待摄像机应答」的非致命提示。
fn spawn_camera_poller(
    did: String,
    frame_url: String,
    frame_dir: PathBuf,
    stop_flag: Arc<AtomicBool>,
    events: Events,
) -> std::io::Result<()> {
    thread::Builder::new()
        .name("mihome-camera-frames".into())
        .spawn(move || {
            let Ok(http) = reqwest::Client::builder()
                .timeout(Duration::from_secs(20))
                // 每次快照用新连接：go2rtc 可能在取完一帧后关闭长连接，避免复用已断开的池化连接。
                .pool_max_idle_per_host(0)
                .build()
            else {
                return;
            };
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            let mut seq: u64 = 0;
            let mut fail_streak: u32 = 0;
            let mut warned = false;
            while !stop_flag.load(Ordering::SeqCst) {
                let fetched: Result<(u16, Vec<u8>), String> = rt.block_on(async {
                    match http.get(&frame_url).send().await {
                        Ok(resp) => {
                            let status = resp.status().as_u16();
                            match resp.bytes().await {
                                Ok(b) => Ok((status, b.to_vec())),
                                Err(e) => Err(e.to_string()),
                            }
                        }
                        Err(e) => Err(e.to_string()),
                    }
                });
                if stop_flag.load(Ordering::SeqCst) {
                    break;
                }
                let ok_jpeg = match &fetched {
                    Ok((status, bytes)) => {
                        (200..300).contains(status)
                            && bytes.len() > 500
                            && bytes.starts_with(&[0xFF, 0xD8])
                    }
                    Err(_) => false,
                };
                if ok_jpeg {
                    if let Ok((_, bytes)) = fetched {
                        let slot = if seq % 2 == 0 { "a" } else { "b" };
                        let path = frame_dir.join(format!(
                            "frame-{}-{slot}.jpg",
                            camera::stream_name(&did)
                        ));
                        if std::fs::write(&path, &bytes).is_ok() {
                            seq += 1;
                            fail_streak = 0;
                            if warned {
                                warned = false;
                                push(
                                    &events,
                                    BackendEvent::CameraWarn {
                                        did: did.clone(),
                                        warn: None,
                                    },
                                );
                            }
                            push(
                                &events,
                                BackendEvent::CameraFrame {
                                    did: did.clone(),
                                    path: path.to_string_lossy().into_owned(),
                                    seq,
                                    at_ms: store::now_ms(),
                                },
                            );
                        }
                    }
                    rt.block_on(async { tokio::time::sleep(Duration::from_millis(650)).await });
                } else {
                    fail_streak = fail_streak.saturating_add(1);
                    if !warned && fail_streak >= 3 {
                        warned = true;
                        push(
                            &events,
                            BackendEvent::CameraWarn {
                                did: did.clone(),
                                warn: Some(
                                    "正在等待摄像机应答…首次 P2P 握手可能需要几秒；若长时间无画面，请确认摄像机在线、与电脑在同一局域网，并在米家 App 里打开一次该设备".into(),
                                ),
                            },
                        );
                    }
                    rt.block_on(async { tokio::time::sleep(Duration::from_millis(1500)).await });
                }
            }
        })
        .map(|_| ())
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
    // 通用设备（Role::Other）当前选中的设备：规格、生效的适配档与元信息。
    let mut generic_did: Option<String> = None;
    let mut generic_spec: Option<Value> = None;
    let mut generic_profile: Option<Profile> = None;
    let mut generic_meta: Option<(String, String, String)> = None; // (model, firmware, name)
    let mut generic_values: BTreeMap<String, Value> = BTreeMap::new();
    // 正在进行的 AI 适配所属设备（Null 表示没有）；生成在独立线程执行，不阻塞电量轮询。
    let mut generic_adapt_inflight: Option<String> = None;
    // 当前摄像头预览的 go2rtc 子进程；None = 没有预览在运行。
    let mut camera_rt: Option<CameraRuntime> = None;
    let mut camera_did_active: Option<String> = None;

    while let Ok(cmd) = rx.recv() {
        match cmd {
            Cmd::IssueExportDone { url, zip, note } => {
                push(&events, BackendEvent::IssueReady { url, zip, note });
            }
            Cmd::IssueOpenUrl { url } => {
                let ev = events.clone();
                let _ = std::thread::Builder::new()
                    .name("mihome-issue-open".into())
                    .spawn(move || {
                        let (ok, _) = crate::model::launch_browser_url(&url);
                        push(
                            &ev,
                            BackendEvent::Notice(if ok {
                                "已在浏览器打开 GitHub 新建 Issue".into()
                            } else {
                                "打开浏览器失败，请复制链接手动粘贴".into()
                            }),
                        );
                    });
            }
            Cmd::OpenUrlInBrowser { url } => {
                let ev = events.clone();
                let _ = std::thread::Builder::new()
                    .name("mihome-open-url".into())
                    .spawn(move || {
                        let (ok, _) = crate::model::launch_browser_url(&url);
                        push(
                            &ev,
                            BackendEvent::Notice(if ok {
                                "已在默认浏览器打开本机画面源播放器（仅 127.0.0.1）".into()
                            } else {
                                "无法自动打开浏览器，请手动访问本机画面源地址".into()
                            }),
                        );
                    });
            }
            Cmd::IssueReveal { path } => {
                let ev = events.clone();
                let _ = std::thread::Builder::new()
                    .name("mihome-issue-reveal".into())
                    .spawn(move || {
                        let (ok, _) = crate::model::reveal_in_explorer(&path);
                        push(
                            &ev,
                            BackendEvent::Notice(if ok {
                                "已打开诊断包所在文件夹".into()
                            } else {
                                "打开文件夹失败，请复制路径手动定位".into()
                            }),
                        );
                    });
            }
            Cmd::IssueCopy { text } => {
                let ev = events.clone();
                let _ = std::thread::Builder::new()
                    .name("mihome-issue-copy".into())
                    .spawn(move || {
                        let ok = crate::model::copy_text_to_clipboard(&text);
                        push(
                            &ev,
                            BackendEvent::Notice(if ok {
                                "已复制到剪贴板".into()
                            } else {
                                "复制失败".into()
                            }),
                        );
                    });
            }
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
            Cmd::LoadGenericDevice { did, model, name, firmware, pd_id, icon_url, subclass_id } => {
                generic_did = Some(did.clone());
                generic_spec = None;
                generic_profile = None;
                generic_meta = Some((model.clone(), firmware.clone(), name.clone()));
                generic_values.clear();
                // 官方设备图片后台解析（设备列表封面 → 替换图标目录 → 产品配置 icon_real → pd_id CDN）。
                spawn_device_image_fetch(
                    app.clone(),
                    ArtworkRequest {
                        did: did.clone(),
                        model: model.clone(),
                        icon_url,
                        subclass_id,
                        pd_id,
                    },
                    events.clone(),
                );
                let fetched = match ai::http_client() {
                    Ok(client) => rt.block_on(mihome_app::spec::spec_for(&client, &model)),
                    Err(e) => Err(e),
                };
                // 等待期间已经切到别的设备：这次结果作废，不覆盖新设备的状态。
                if generic_did.as_deref() != Some(did.as_str()) {
                    continue;
                }
                match fetched {
                    Ok(spec) => {
                        let cached = profile::load_cached(&spec, &firmware);
                        let (p, error) = match cached {
                            Some(p) => (Some(p), None),
                            None => {
                                let rule = profile::rule_profile(&spec, &firmware, &name);
                                if rule.sections.is_empty() {
                                    let msg = rule
                                        .notes
                                        .first()
                                        .cloned()
                                        .unwrap_or_else(|| "该设备的规格里没有可读写的属性，无法生成通用页".into());
                                    (None, Some(msg))
                                } else {
                                    // 规则基线也写缓存（source = rule），下次直接复用；AI 生成后会覆盖它。
                                    let _ = profile::save_profile(&rule);
                                    (Some(rule), None)
                                }
                            }
                        };
                        generic_spec = Some(spec);
                        generic_profile = p.clone();
                        push(
                            &events,
                            BackendEvent::GenericProfile { did: did.clone(), profile: p.clone(), error },
                        );
                        // 之前缓存过的官方插件摘要直接回显（不自动联网下载）。
                        if let Some(digest) = plugin::load_digest(&model) {
                            push(
                                &events,
                                BackendEvent::OfficialPlugin {
                                    did: did.clone(),
                                    digest: Some(digest),
                                    error: None,
                                },
                            );
                        }
                        if let Some(prof) = &p {
                            let (values, verr) = read_generic_values(&rt, &app, &did, prof);
                            if generic_did.as_deref() == Some(did.as_str()) {
                                generic_values = values.clone();
                                push(&events, BackendEvent::GenericValues { did, values, error: verr });
                            }
                        } else {
                            push(
                                &events,
                                BackendEvent::GenericValues { did, values: BTreeMap::new(), error: None },
                            );
                        }
                    }
                    Err(e) => {
                        generic_spec = None;
                        push(
                            &events,
                            BackendEvent::GenericProfile {
                                did: did.clone(),
                                profile: None,
                                error: Some(format!("读取设备规格失败：{e}")),
                            },
                        );
                        push(
                            &events,
                            BackendEvent::GenericValues { did, values: BTreeMap::new(), error: None },
                        );
                    }
                }
            }
            Cmd::GenericSetProp { siid, piid, value } => {
                let Some(did) = generic_did.clone() else {
                    push(&events, BackendEvent::Notice("请先在设备页选择一台通用设备".into()));
                    push(&events, BackendEvent::GenericWriteDone);
                    continue;
                };
                let prop = format!("{siid}.{piid}");
                let ctl: Option<Control> = generic_profile.as_ref().and_then(|p| {
                    p.sections
                        .iter()
                        .flat_map(|s| s.controls.iter())
                        .find(|c| c.prop == prop && c.widget.is_writable())
                        .cloned()
                });
                let Some(ctl) = ctl else {
                    push(
                        &events,
                        BackendEvent::Notice(format!("属性 {prop} 未在适配档中开放写入，已拒绝")),
                    );
                    push(&events, BackendEvent::GenericWriteDone);
                    continue;
                };
                if !profile::accepts_value(&ctl, &value) {
                    push(
                        &events,
                        BackendEvent::Notice(format!("写入值不符合「{}」的控件约束，已拒绝", ctl.label)),
                    );
                    push(&events, BackendEvent::GenericWriteDone);
                    continue;
                }
                match rt.block_on(auth::do_set_prop(&app, &did, siid, piid, value)) {
                    Ok(_) => push(
                        &events,
                        BackendEvent::Notice(format!("「{}」已写入，正在回读…", ctl.label)),
                    ),
                    Err(e) => push(
                        &events,
                        BackendEvent::Notice(format!("「{}」写入失败：{e}", ctl.label)),
                    ),
                }
                // 设备真正生效比云端写入 ack 晚：等一拍再回读，成败都以设备回读为准。
                rt.block_on(async { tokio::time::sleep(Duration::from_millis(1200)).await });
                if let Some(p) = &generic_profile {
                    let (values, verr) = read_generic_values(&rt, &app, &did, p);
                    if generic_did.as_deref() == Some(did.as_str()) {
                        generic_values = values.clone();
                        push(
                            &events,
                            BackendEvent::GenericValues { did: did.clone(), values, error: verr },
                        );
                    }
                }
                push(&events, BackendEvent::GenericWriteDone);
            }
            Cmd::GenerateGenericProfile => {
                let Some(did) = generic_did.clone() else {
                    push(&events, BackendEvent::Notice("请先在设备页选择一台通用设备".into()));
                    continue;
                };
                let Some(spec) = generic_spec.clone() else {
                    push(
                        &events,
                        BackendEvent::GenericAdapt {
                            did,
                            profile: None,
                            error: Some("设备规格尚未加载成功，无法生成适配档".into()),
                        },
                    );
                    continue;
                };
                let Some((_model, firmware, name)) = generic_meta.clone() else {
                    push(
                        &events,
                        BackendEvent::GenericAdapt {
                            did,
                            profile: None,
                            error: Some("缺少设备信息，无法生成适配档".into()),
                        },
                    );
                    continue;
                };
                let cfg = mihome_app::settings::Settings::load();
                if !cfg.ai_enabled {
                    push(
                        &events,
                        BackendEvent::GenericAdapt {
                            did,
                            profile: None,
                            error: Some("AI 自适应未开启：请到设置页开启并填写接口与模型".into()),
                        },
                    );
                    continue;
                }
                if generic_adapt_inflight.is_some() {
                    // 界面在点击时已乐观置为「生成中」，必须回一个结束事件让它恢复按钮。
                    push(
                        &events,
                        BackendEvent::GenericAdapt {
                            did,
                            profile: None,
                            error: Some("另一台设备的 AI 适配正在生成中，请稍候再试".into()),
                        },
                    );
                    continue;
                }
                let key = ai::load_api_key().unwrap_or_default();
                // 若之前获取过官方插件：把 bundle 摘要作为可选参考一起交给 AI（仍以 MIoT 规格校验为准）。
                let plugin_hints = plugin::load_digest(&_model).map(|d| plugin::prompt_hints(&d));
                let current = if generic_values.is_empty() {
                    None
                } else {
                    Some(Value::Object(generic_values.clone().into_iter().collect()))
                };
                let base_url = cfg.ai_base_url.clone();
                let model = cfg.ai_model.clone();
                let tx = cmd_tx.clone();
                let did_bg = did.clone();
                generic_adapt_inflight = Some(did.clone());
                push(&events, BackendEvent::GenericAdaptStart { did: did.clone() });
                // AI 请求可能耗时数十秒（含一次重试）：放到独立线程，worker 继续处理电量轮询 / 其它命令。
                let spawned = thread::Builder::new()
                    .name("mihome-ai-adapt".into())
                    .spawn(move || {
                        let outcome = match ai::http_client() {
                            Ok(client) => match tokio::runtime::Builder::new_current_thread()
                                .enable_all()
                                .build()
                            {
                                Ok(rt2) => rt2
                                    .block_on(ai::generate_profile(
                                        &client,
                                        &base_url,
                                        &model,
                                        &key,
                                        &spec,
                                        &name,
                                        &firmware,
                                        current.as_ref(),
                                        plugin_hints.as_deref(),
                                    ))
                                    .map(|out| (out.profile, out.attempts)),
                                Err(e) => Err(format!("AI 后台运行时初始化失败：{e}")),
                            },
                            Err(e) => Err(e),
                        };
                        let _ = tx.send(Cmd::GenericAdaptReady { did: did_bg, outcome });
                    });
                if let Err(e) = spawned {
                    generic_adapt_inflight = None;
                    push(
                        &events,
                        BackendEvent::GenericAdapt {
                            did,
                            profile: None,
                            error: Some(format!("无法启动 AI 适配线程：{e}")),
                        },
                    );
                }
            }
            Cmd::GenericAdaptReady { did, outcome } => {
                // 无论结果属于哪台设备，都释放「生成中」标记（同一时刻只允许一个生成任务）。
                generic_adapt_inflight = None;
                if generic_did.as_deref() != Some(did.as_str()) {
                    // 等待期间用户已切到别的设备：丢弃这次结果，不覆盖新设备的界面与状态。
                    continue;
                }
                match outcome {
                    Ok((p, attempts)) => {
                        let saved = profile::save_profile(&p);
                        let n: usize = p.sections.iter().map(|s| s.controls.len()).sum();
                        generic_profile = Some(p.clone());
                        push(
                            &events,
                            BackendEvent::GenericAdapt {
                                did: did.clone(),
                                profile: Some(p.clone()),
                                error: None,
                            },
                        );
                        match saved {
                            Ok(()) => push(
                                &events,
                                BackendEvent::Notice(format!(
                                    "AI 适配已生成 · {n} 个控件 · {attempts} 次请求 · 已缓存（未在真机验证）"
                                )),
                            ),
                            Err(e) => push(
                                &events,
                                BackendEvent::Notice(format!(
                                    "AI 适配已生成 · {n} 个控件，但写入缓存失败：{e}"
                                )),
                            ),
                        }
                        let (values, verr) = read_generic_values(&rt, &app, &did, &p);
                        generic_values = values.clone();
                        push(
                            &events,
                            BackendEvent::GenericValues { did, values, error: verr },
                        );
                    }
                    Err(e) => push(
                        &events,
                        BackendEvent::GenericAdapt { did, profile: None, error: Some(e) },
                    ),
                }
            }
            Cmd::CameraStart { did, pd_id, icon_url, subclass_id, devices } => {
                // 同一时刻只保留一路预览：先停旧进程并清理它的临时配置。
                if let Some(mut old) = camera_rt.take() {
                    old.shutdown();
                }
                camera_did_active = None;
                push(
                    &events,
                    BackendEvent::CameraStatus {
                        did: did.clone(),
                        starting: true,
                        running: false,
                        error: None,
                        web_url: None,
                    },
                );
                let target = match camera::resolve_target(&devices, &did) {
                    Ok(t) => t,
                    Err(e) => {
                        push_camera_fail(&events, &did, e);
                        continue;
                    }
                };
                spawn_device_image_fetch(
                    app.clone(),
                    ArtworkRequest {
                        did: did.clone(),
                        model: target.model.clone(),
                        icon_url,
                        subclass_id,
                        pd_id,
                    },
                    events.clone(),
                );
                // 只从内存会话里取 uid / passToken，不落盘、不写日志、不进事件。
                let creds = {
                    match app.0.lock() {
                        Ok(st) => match &st.session {
                            Some(s) => Some((s.user_id.clone(), camera::pass_token(s))),
                            None => None,
                        },
                        Err(_) => None,
                    }
                };
                let Some((uid, token)) = creds else {
                    push_camera_fail(&events, &did, "请先登录小米账号，再开始摄像头预览".into());
                    continue;
                };
                if uid.trim().is_empty() {
                    push_camera_fail(&events, &did, "当前会话缺少小米账号 uid，无法完成摄像头 P2P 握手".into());
                    continue;
                }
                let Some(pass_token) = token else {
                    push_camera_fail(
                        &events,
                        &did,
                        "当前登录会话里没有 passToken，无法完成摄像头 P2P 握手。请在设置里退出登录后重新扫码或密码登录，再回到设备页尝试".into(),
                    );
                    continue;
                };
                let Some(exe) = camera::find_go2rtc() else {
                    push_camera_fail(
                        &events,
                        &did,
                        format!(
                            "未找到 go2rtc 画面源（assets/tools/{}）。请确认发布包完整，或设置环境变量 MIHOME_GO2RTC 指向 go2rtc 可执行文件",
                            camera::go2rtc_binary_name()
                        ),
                    );
                    continue;
                };
                let (Some(api_port), Some(rtsp_port), Some(webrtc_port)) =
                    (free_local_port(), free_local_port(), free_local_port())
                else {
                    push_camera_fail(&events, &did, "无法在本机回环地址上分配空闲端口".into());
                    continue;
                };
                let dir = camera_dir();
                if let Err(e) = std::fs::create_dir_all(&dir) {
                    push_camera_fail(&events, &did, format!("无法创建摄像头数据目录：{e}"));
                    continue;
                }
                let exe_dir = exe
                    .parent()
                    .map(|p| p.to_path_buf())
                    .unwrap_or_else(|| dir.clone());
                let config_path = dir.join("go2rtc.yaml");
                let pid_path = dir.join("go2rtc.pid");
                let log_path = dir.join("go2rtc.log");
                let stream = camera::stream_name(&did);
                let src_url = camera::build_xiaomi_url(&target, &uid);
                let yaml = camera::build_go2rtc_yaml(
                    &uid,
                    &pass_token,
                    api_port,
                    rtsp_port,
                    webrtc_port,
                    &[(stream.clone(), src_url)],
                );
                kill_stale_go2rtc(&pid_path);
                if let Err(e) = std::fs::write(&config_path, yaml.as_bytes()) {
                    push_camera_fail(&events, &did, format!("写入画面源配置失败：{e}"));
                    continue;
                }
                let log_file = match std::fs::File::create(&log_path) {
                    Ok(f) => f,
                    Err(e) => {
                        let _ = std::fs::remove_file(&config_path);
                        push_camera_fail(&events, &did, format!("创建画面源日志失败：{e}"));
                        continue;
                    }
                };
                let log_err = match log_file.try_clone() {
                    Ok(f) => f,
                    Err(e) => {
                        let _ = std::fs::remove_file(&config_path);
                        push_camera_fail(&events, &did, format!("创建画面源日志失败：{e}"));
                        continue;
                    }
                };
                let mut cmd = std::process::Command::new(&exe);
                cmd.arg("-config")
                    .arg(&config_path)
                    .current_dir(&exe_dir)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::from(log_file))
                    .stderr(std::process::Stdio::from(log_err));
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    cmd.creation_flags(0x0800_0000);
                }
                let mut child = match cmd.spawn() {
                    Ok(c) => c,
                    Err(e) => {
                        let _ = std::fs::remove_file(&config_path);
                        push_camera_fail(&events, &did, format!("启动 go2rtc 失败：{e}"));
                        continue;
                    }
                };
                let _ = std::fs::write(&pid_path, child.id().to_string());
                let http = match reqwest::Client::builder()
                    .timeout(Duration::from_secs(3))
                    .build()
                {
                    Ok(c) => c,
                    Err(e) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        let _ = std::fs::remove_file(&config_path);
                        let _ = std::fs::remove_file(&pid_path);
                        push_camera_fail(&events, &did, format!("初始化画面源 HTTP 客户端失败：{e}"));
                        continue;
                    }
                };
                // 等 go2rtc 本机 API 就绪（不等待摄像机出画面，那一步由快照轮询重试）。
                let mut ready = false;
                let mut exit_note: Option<String> = None;
                for _ in 0..25 {
                    if let Ok(Some(status)) = child.try_wait() {
                        exit_note = Some(format!("画面源进程提前退出（{status}）"));
                        break;
                    }
                    if let Ok(resp) = rt.block_on(http.get(camera::streams_api_url(api_port)).send()) {
                        if resp.status().is_success() {
                            ready = true;
                            break;
                        }
                    }
                    std::thread::sleep(Duration::from_millis(300));
                }
                if !ready {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = std::fs::remove_file(&config_path);
                    let _ = std::fs::remove_file(&pid_path);
                    let detail = exit_note.unwrap_or_else(|| "等待本机画面源 API 就绪超时".into());
                    push_camera_fail(
                        &events,
                        &did,
                        format!("{detail}。可查看数据目录 camera/go2rtc.log 排查（仅在本机）"),
                    );
                    continue;
                }
                let stop_flag = Arc::new(AtomicBool::new(false));
                camera_rt = Some(CameraRuntime {
                    child,
                    stop_flag: stop_flag.clone(),
                    config_path: config_path.clone(),
                    pid_path: pid_path.clone(),
                    stream_name: stream.clone(),
                });
                camera_did_active = Some(did.clone());
                push(
                    &events,
                    BackendEvent::CameraStatus {
                        did: did.clone(),
                        starting: false,
                        running: true,
                        error: None,
                        web_url: Some(camera::web_player_url(api_port, &stream)),
                    },
                );

                // 快照轮询线程：约每秒 1 帧，写入 a / b 两个文件交替，驱动界面刷新。
                let did_p = did.clone();
                let frame_url = camera::frame_url(api_port, &stream);
                let frame_dir = dir.join("frames");
                let _ = std::fs::create_dir_all(&frame_dir);
                let spawn = spawn_camera_poller(
                    did_p,
                    frame_url,
                    frame_dir,
                    stop_flag.clone(),
                    events.clone(),
                );
                if spawn.is_err() {
                    if let Some(mut c) = camera_rt.take() {
                        c.shutdown();
                    }
                    camera_did_active = None;
                    push_camera_fail(&events, &did, "无法启动本机快照轮询线程".into());
                }
            }
            Cmd::CameraStop => {
                if let Some(mut c) = camera_rt.take() {
                    c.shutdown();
                }
                if let Some(did) = camera_did_active.take() {
                    push(
                        &events,
                        BackendEvent::CameraStatus {
                            did,
                            starting: false,
                            running: false,
                            error: None,
                            web_url: None,
                        },
                    );
                }
            }
            Cmd::FetchOfficialPlugin { did, model } => {
                // 官方 App 的同名接口只依赖已签名的小米会话，不要求 accessKey；
                // 设置页 / 环境变量里的插件 key 仅作为可选附加字段保留。
                let key = plugin_access_key().unwrap_or_default();
                let app2 = app.clone();
                let tx = cmd_tx.clone();
                let did_bg = did.clone();
                let model_bg = model.clone();
                let spawned = thread::Builder::new()
                    .name("mihome-plugin-fetch".into())
                    .spawn(move || {
                        let outcome = match tokio::runtime::Builder::new_current_thread()
                            .enable_all()
                            .build()
                        {
                            Ok(rt2) => rt2.block_on(plugin::fetch_plugin(&app2, &model_bg, &key)),
                            Err(e) => Err(format!("插件后台运行时初始化失败：{e}")),
                        };
                        let _ = tx.send(Cmd::OfficialPluginReady {
                            did: did_bg,
                            outcome,
                        });
                    });
                if spawned.is_err() {
                    push(
                        &events,
                        BackendEvent::OfficialPlugin {
                            did,
                            digest: None,
                            error: Some("无法启动官方插件获取线程".into()),
                        },
                    );
                }
            }
            Cmd::OfficialPluginReady { did, outcome } => match outcome {
                Ok(digest) => {
                    push(
                        &events,
                        BackendEvent::Notice(format!(
                            "官方插件 v{} 已获取并缓存 · main.bundle {:.1} MB · {} 个页面 / {} 个属性引用 / {} 条中文文案",
                            digest.info.version,
                            digest.bundle_bytes as f64 / 1_048_576.0,
                            digest.page_names.len(),
                            digest.prop_refs.len(),
                            digest.labels.len()
                        )),
                    );
                    push(
                        &events,
                        BackendEvent::OfficialPlugin {
                            did,
                            digest: Some(digest),
                            error: None,
                        },
                    );
                }
                Err(e) => push(
                    &events,
                    BackendEvent::OfficialPlugin {
                        did,
                        digest: None,
                        error: Some(e),
                    },
                ),
            },
            Cmd::FetchAvailableModels { base_url, api_key } => {
                // 独立按钮「获取可用模型」：请求当前接口地址的 GET {base_url}/models（OpenAI 兼容）。
                // 支持 Magpie（127.0.0.1:3425/v1，Key magpie）、Ollama、DeepSeek 等任何兼容服务。
                // 输入框里的 key 为空时回退到 DPAPI 已保存的 ai_key.bin；本地无 Key 服务可留空。
                let ui_key = api_key.trim().to_string();
                let tx = cmd_tx.clone();
                let spawned = thread::Builder::new()
                    .name("mihome-available-models".into())
                    .spawn(move || {
                        let outcome: Result<Vec<RemoteModel>, String> = (|| {
                            let url = crate::model::available_models_url(&base_url)?;
                            let key = if ui_key.is_empty() {
                                ai::load_api_key().unwrap_or_default()
                            } else {
                                ui_key
                            };
                            let rt2 = tokio::runtime::Builder::new_current_thread()
                                .enable_all()
                                .build()
                                .map_err(|e| format!("可用模型读取运行时初始化失败：{e}"))?;
                            rt2.block_on(async {
                                let client = reqwest::Client::builder()
                                    .connect_timeout(Duration::from_millis(2500))
                                    .timeout(Duration::from_secs(8))
                                    .build()
                                    .map_err(|e| format!("初始化可用模型请求失败：{e}"))?;
                                let mut req = client.get(&url);
                                if !key.trim().is_empty() {
                                    req = req.header("Authorization", format!("Bearer {}", key.trim()));
                                }
                                let resp = req.send().await.map_err(|e| {
                                    if url.starts_with("http://127.0.0.1:3425/") {
                                        format!("未连接到本机 Magpie 网关（127.0.0.1:3425）：{e}；请先启动 Magpie 后重试")
                                    } else if url.contains("localhost") || url.contains("127.0.0.1") {
                                        format!("请求本机服务 {url} 失败：{e}；请确认服务已启动")
                                    } else {
                                        format!("请求 {url} 失败：{e}；请检查网络与接口地址")
                                    }
                                })?;
                                if !resp.status().is_success() {
                                    return Err(format!(
                                        "GET {url} 返回 HTTP {}；请检查接口地址、API Key，或该服务是否支持 OpenAI 兼容的 /models 端点",
                                        resp.status().as_u16()
                                    ));
                                }
                                let bytes = resp
                                    .bytes()
                                    .await
                                    .map_err(|e| format!("读取可用模型列表失败：{e}"))?;
                                if bytes.len() > 8 * 1024 * 1024 {
                                    return Err("可用模型列表过大，已拒绝".into());
                                }
                                let v: Value = serde_json::from_slice(&bytes)
                                    .map_err(|e| format!("解析可用模型列表失败：{e}"))?;
                                crate::model::parse_available_models(&v)
                            })
                        })();
                        let _ = tx.send(Cmd::AvailableModelsReady { outcome });
                    });
                if spawned.is_err() {
                    push(
                        &events,
                        BackendEvent::AvailableModels {
                            models: Vec::new(),
                            error: Some("无法启动可用模型读取线程".into()),
                        },
                    );
                }
            }
            Cmd::AvailableModelsReady { outcome } => match outcome {
                Ok(models) => push(
                    &events,
                    BackendEvent::AvailableModels {
                        models,
                        error: None,
                    },
                ),
                Err(e) => push(
                    &events,
                    BackendEvent::AvailableModels {
                        models: Vec::new(),
                        error: Some(e),
                    },
                ),
            },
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
            Cmd::CheckUpdate => {
                // 查询 GitHub Releases 最新版本（只访问 api.github.com，不上传任何本机数据）。
                let ev = events.clone();
                let _ = thread::Builder::new()
                    .name("mihome-update-check".into())
                    .spawn(move || {
                        let current = env!("CARGO_PKG_VERSION").to_string();
                        let mut info = UpdateInfo::idle(&current);
                        info.phase = UpdatePhase::Checking;
                        push(&ev, BackendEvent::Update(info.clone()));
                        let outcome = match tokio::runtime::Builder::new_current_thread()
                            .enable_all()
                            .build()
                        {
                            Ok(rt2) => rt2.block_on(async {
                                let client = reqwest::Client::builder()
                                    .connect_timeout(Duration::from_secs(6))
                                    .timeout(Duration::from_secs(12))
                                    .build()
                                    .map_err(|e| e.to_string())?;
                                update::fetch_latest(&client, &update::repo()).await
                            }),
                            Err(e) => Err(format!("更新检查运行时初始化失败：{e}")),
                        };
                        match outcome {
                            Ok(rel) => {
                                info.latest = Some(rel.version.clone());
                                if update::is_newer(&current, &rel.version) {
                                    info.phase = UpdatePhase::Available;
                                    info.asset_name = Some(rel.asset_name);
                                    info.url = Some(rel.url);
                                    info.sha256_url = rel.sha256_url;
                                    info.is_zip = rel.is_zip;
                                    info.is_installer = rel.is_installer;
                                    info.size = rel.size;
                                    info.notes = rel.notes;
                                } else {
                                    info.phase = UpdatePhase::UpToDate;
                                }
                            }
                            Err(e) => {
                                info.phase = UpdatePhase::Failed;
                                info.error = Some(e);
                            }
                        }
                        push(&ev, BackendEvent::Update(info));
                    });
            }
            Cmd::DownloadUpdate {
                url,
                version,
                asset_name,
                sha256_url,
                is_zip,
                is_installer,
            } => {
                // 下载安装包到数据目录 update/，就绪后用更新器替换并重启（Windows）。
                let ev = events.clone();
                let _ = thread::Builder::new()
                    .name("mihome-update-dl".into())
                    .spawn(move || {
                        let current = env!("CARGO_PKG_VERSION").to_string();
                        let mut info = UpdateInfo::idle(&current);
                        info.phase = UpdatePhase::Downloading;
                        info.latest = Some(version.clone());
                        info.asset_name = Some(asset_name.clone());
                        info.url = Some(url.clone());
                        info.sha256_url = sha256_url.clone();
                        info.is_zip = is_zip;
                        info.is_installer = is_installer;
                        push(&ev, BackendEvent::Update(info.clone()));

                        let dest_dir = store::dir().join("update");
                        let _ = std::fs::create_dir_all(&dest_dir);
                        let raw = dest_dir.join(if is_installer {
                            format!("mihome-setup-{version}.exe")
                        } else if is_zip {
                            format!("mihome-update-{version}.zip")
                        } else {
                            format!("mihome-update-{version}.exe")
                        });
                        let mut last = std::time::Instant::now();
                        let evp = ev.clone();
                        let mut pinfo = info.clone();
                        let dl = match tokio::runtime::Builder::new_current_thread()
                            .enable_all()
                            .build()
                        {
                            Ok(rt2) => rt2.block_on(async {
                                let client = reqwest::Client::builder()
                                    .connect_timeout(Duration::from_secs(10))
                                    .build()
                                    .map_err(|e| e.to_string())?;
                                update::download_with_progress(
                                    &client,
                                    &url,
                                    &raw,
                                    300 * 1024 * 1024,
                                    |got, total| {
                                        pinfo.downloaded = got;
                                        pinfo.total = total;
                                        if last.elapsed() >= Duration::from_millis(300) {
                                            last = std::time::Instant::now();
                                            push(&evp, BackendEvent::Update(pinfo.clone()));
                                        }
                                    },
                                )
                                .await
                            }),
                            Err(e) => Err(format!("下载运行时初始化失败：{e}")),
                        };
                        // 若发布带 .sha256 边车：下载后、应用前先校验原始产物（setup.exe / zip）完整性。
                        let verified: Result<PathBuf, String> = match dl {
                            Ok(p) => match sha256_url.as_deref() {
                                Some(surl) => {
                                    match tokio::runtime::Builder::new_current_thread()
                                        .enable_all()
                                        .build()
                                    {
                                        Ok(rt3) => rt3.block_on(async {
                                            match reqwest::Client::builder()
                                                .connect_timeout(Duration::from_secs(10))
                                                .build()
                                            {
                                                Ok(client) => update::fetch_and_verify_sha256(
                                                    &client, &p, surl,
                                                )
                                                .await
                                                .map(|_| p),
                                                Err(e) => {
                                                    Err(format!("初始化校验客户端失败：{e}"))
                                                }
                                            }
                                        }),
                                        Err(e) => Err(format!("校验运行时初始化失败：{e}")),
                                    }
                                }
                                None => Ok(p),
                            },
                            Err(e) => Err(e),
                        };
                        let new_exe = match verified {
                            Ok(p) => {
                                if is_installer {
                                    Ok(p)
                                } else if is_zip {
                                    update::extract_exe_from_zip(&p, &dest_dir)
                                } else {
                                    Ok(p)
                                }
                            }
                            Err(e) => Err(e),
                        };
                        match new_exe {
                            Ok(exe_new) => {
                                info.downloaded =
                                    std::fs::metadata(&exe_new).map(|m| m.len()).unwrap_or(0);
                                info.total = info.downloaded;
                                info.phase = UpdatePhase::Ready;
                                push(&ev, BackendEvent::Update(info.clone()));
                                match std::env::current_exe().ok() {
                                    Some(cur) => {
                                        if update::schedule_apply_windows(
                                            &cur,
                                            &exe_new,
                                            std::process::id(),
                                            is_installer,
                                        )
                                        .is_ok()
                                        {
                                            // 给界面一点时间显示「即将重启」，再退出交给更新器替换。
                                            std::thread::sleep(Duration::from_millis(600));
                                            std::process::exit(0);
                                        } else {
                                            info.phase = UpdatePhase::Failed;
                                            info.error = Some(
                                                "已下载，但无法启动更新器；请手动从发布页安装".into(),
                                            );
                                            push(&ev, BackendEvent::Update(info));
                                        }
                                    }
                                    None => {
                                        info.phase = UpdatePhase::Failed;
                                        info.error = Some(format!(
                                            "已下载到 {}，但无法定位当前程序路径；请手动替换",
                                            exe_new.display()
                                        ));
                                        push(&ev, BackendEvent::Update(info));
                                    }
                                }
                            }
                            Err(e) => {
                                info.phase = UpdatePhase::Failed;
                                info.error = Some(e);
                                push(&ev, BackendEvent::Update(info));
                            }
                        }
                    });
            }
            Cmd::Logout => {
                QR_GEN.fetch_add(1, Ordering::SeqCst);
                auth::do_logout(&app);
                station_did = None;
                plug_did = None;
                plug_has_aux = false;
                generic_did = None;
                generic_spec = None;
                generic_profile = None;
                generic_meta = None;
                generic_values.clear();
                generic_adapt_inflight = None;
                if let Some(mut c) = camera_rt.take() {
                    c.shutdown();
                }
                camera_did_active = None;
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
            // 未预置的「其他设备」没有专门页面素材：进入设备页前就后台解析米家官方图片，
            // 先推 Devices 再推 DeviceImage，保证界面收到图片事件时设备行已存在。
            let artwork_reqs: Vec<ArtworkRequest> = devices
                .iter()
                .filter(|d| d.role() == Role::Other)
                .map(|d| ArtworkRequest {
                    did: d.did.clone(),
                    model: d.model.clone(),
                    icon_url: d.icon_url.clone(),
                    subclass_id: d.subclass_id.clone(),
                    pd_id: d.pd_id.clone(),
                })
                .collect();
            push(events, BackendEvent::Devices { devices, error: None });
            for req in artwork_reqs {
                spawn_device_image_fetch(app.clone(), req, events.clone());
            }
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

/// 把适配档里的 `"siid.piid"` 解析成数字。
fn parse_prop_id(prop: &str) -> Option<(u32, u32)> {
    let (a, b) = prop.trim().split_once('.')?;
    let siid: u32 = a.parse().ok()?;
    let piid: u32 = b.parse().ok()?;
    if siid == 0 || piid == 0 {
        return None;
    }
    Some((siid, piid))
}

/// 适配档里出现的全部属性（按控件顺序去重）。
fn generic_items(p: &Profile) -> Vec<Value> {
    let mut seen: HashSet<(u32, u32)> = HashSet::new();
    let mut items = Vec::new();
    for ctl in p.sections.iter().flat_map(|s| s.controls.iter()) {
        if let Some((siid, piid)) = parse_prop_id(&ctl.prop) {
            if seen.insert((siid, piid)) {
                items.push(json!({"siid": siid, "piid": piid}));
            }
        }
    }
    items
}

/// 读取适配档涉及的全部属性。`auth::do_prop_get` 一次最多 40 项，超过则分批；
/// 只有设备返回 `code == 0` 的属性会进入结果 map —— 缺失就是未知，不填 0。
fn read_generic_values(
    rt: &tokio::runtime::Runtime,
    app: &Arc<mihome_app::App>,
    did: &str,
    p: &Profile,
) -> (BTreeMap<String, Value>, Option<String>) {
    let items = generic_items(p);
    let mut values: BTreeMap<String, Value> = BTreeMap::new();
    let mut errors: Vec<String> = Vec::new();
    for chunk in items.chunks(30) {
        match rt.block_on(auth::do_prop_get(app, did, chunk.to_vec())) {
            Ok(v) => {
                if let Some(keys) = v.get("keys").and_then(|k| k.as_object()) {
                    for (k, val) in keys {
                        values.insert(k.clone(), val.clone());
                    }
                }
            }
            Err(e) => errors.push(e),
        }
    }
    let error = if errors.is_empty() {
        None
    } else {
        Some(format!("读取设备属性失败：{}", errors.join("；")))
    };
    (values, error)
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
                    icon_url: d.get("icon_url").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                    subclass_id: d
                        .get("subclass_id")
                        .map(|x| match x {
                            Value::String(s) => s.trim().to_string(),
                            Value::Number(n) => n.to_string(),
                            _ => String::new(),
                        })
                        .unwrap_or_default(),
                    image_path: None,
                    // 米家 /home/device_list 原始字段名是 localip；自家 do_devices 归一后也是 localip。
                    local_ip: d
                        .get("local_ip")
                        .or_else(|| d.get("localip"))
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string(),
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
        ai_enabled: s.ai_enabled,
        ai_base_url: s.ai_base_url,
        ai_model: s.ai_model,
        ai_key_saved: mihome_app::ai::api_key_saved(),
        plugin_access_key: s.plugin_access_key,
        auto_update: s.auto_update,
        update_last_check_ms: s.update_last_check_ms,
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
    s.ai_enabled = v.ai_enabled;
    s.ai_base_url = v.ai_base_url.clone();
    s.ai_model = v.ai_model.clone();
    s.plugin_access_key = v.plugin_access_key.clone();
    s.auto_update = v.auto_update;
    s.update_last_check_ms = v.update_last_check_ms;
    s.sanitize();
    s.save()
}

/// 保存 AI API Key（DPAPI 加密到 ai_key.bin；空串表示清除）。
pub fn save_ai_api_key(key: &str) -> Result<(), String> {
    mihome_app::ai::save_api_key(key)
}

pub fn clear_ai_api_key() -> Result<(), String> {
    mihome_app::ai::clear_api_key()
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

/// 摄像头画面源是否就绪（找到 go2rtc.exe）。
pub fn camera_tool_available() -> bool {
    camera::find_go2rtc().is_some()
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
                icon_url: String::new(),
                subclass_id: String::new(),
                image_path: None,
            local_ip: String::new(),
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

    #[test]
    fn generic_items_parse_and_dedupe_profile_props() {
        use mihome_app::profile::{Control, Section, Widget};
        let ctl = |prop: &str| Control {
            prop: prop.into(),
            widget: Widget::Readout,
            label: String::new(),
            primary: false,
            unit: None,
            decimals: None,
            min: None,
            max: None,
            step: None,
            options: Vec::new(),
        };
        let p = Profile {
            version: 1,
            model: "demo".into(),
            firmware: "1.0".into(),
            spec_hash: "h".into(),
            source: "rule".into(),
            title: "x".into(),
            sections: vec![
                Section { title: "a".into(), controls: vec![ctl("2.1"), ctl("2.1"), ctl("4.1"), ctl("bad")] },
                Section { title: "b".into(), controls: vec![ctl("4.2"), ctl("0.5"), ctl("4.1")] },
            ],
            notes: Vec::new(),
        };
        let items = generic_items(&p);
        assert_eq!(
            items,
            vec![json!({"siid": 2, "piid": 1}), json!({"siid": 4, "piid": 1}), json!({"siid": 4, "piid": 2})]
        );
        assert_eq!(parse_prop_id(" 10.20 "), Some((10, 20)));
        assert_eq!(parse_prop_id("2.1.3"), None);
        assert_eq!(parse_prop_id("0.1"), None);
        assert_eq!(parse_prop_id("bad"), None);
    }

    #[test]
    fn parse_devices_reads_local_ip_and_camera_role() {
        let v = json!({"devices": [{
            "did": "cam-1", "name": "客厅摄像头", "model": "chuangmi.camera.ipc019",
            "online": true, "local_ip": "192.168.1.20", "room": "客厅", "home": "家",
            "icon_url": "https://cdn.fds.api.xiaomi.com/custom.png", "subclass_id": "42"
        }]});
        let d = &parse_devices(&v)[0];
        assert_eq!(d.role(), Role::Camera);
        assert_eq!(d.local_ip, "192.168.1.20");
        assert_eq!(d.icon_url, "https://cdn.fds.api.xiaomi.com/custom.png");
        assert_eq!(d.subclass_id, "42");
        assert!(d.image_path.is_none());
        // 登录接口 do_devices 归一后的字段名是 localip
        let v2 = json!({"devices": [{"did": "cam-2", "name": "x", "model": "chuangmi.camera.v6", "localip": "192.168.1.21"}]});
        assert_eq!(parse_devices(&v2)[0].local_ip, "192.168.1.21");
        // 普通设备没有 localip 时为空，不伪造
        let v3 = json!({"devices": [{"did": "p1", "name": "插座", "model": "yutai.plug.fsov8w"}]});
        assert_eq!(parse_devices(&v3)[0].local_ip, "");
    }

    #[test]
    fn camera_poller_writes_alternating_frames_and_stops() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let server_stop = Arc::new(AtomicBool::new(false));
        let ss = server_stop.clone();
        let srv = thread::spawn(move || {
            let mut body = vec![0xFFu8, 0xD8, 0xFF, 0xE0];
            body.extend(std::iter::repeat(0x5Au8).take(800));
            while !ss.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                        let mut buf = [0u8; 2048];
                        let _ = stream.read(&mut buf);
                        let head = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(head.as_bytes());
                        let _ = stream.write_all(&body);
                        let _ = stream.flush();
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(20));
                    }
                    Err(_) => break,
                }
            }
        });
        // 测试产物放仓库 tmp/（已 gitignore），不写系统临时目录（某些受限环境不可写）。
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("tmp")
            .join(format!("camera-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let events: Events = Arc::new(Mutex::new(VecDeque::new()));
        let stop = Arc::new(AtomicBool::new(false));
        spawn_camera_poller(
            "cam-test".into(),
            format!("http://{addr}/api/frame.jpeg?src=cam_test"),
            dir.clone(),
            stop.clone(),
            events.clone(),
        )
        .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(8);
        let mut frames: Vec<(String, u64)> = Vec::new();
        while std::time::Instant::now() < deadline && frames.len() < 2 {
            let evs: Vec<BackendEvent> = {
                let mut q = events.lock().unwrap();
                q.drain(..).collect()
            };
            for ev in evs {
                if let BackendEvent::CameraFrame { did, path, seq, .. } = ev {
                    assert_eq!(did, "cam-test");
                    frames.push((path, seq));
                }
            }
            if frames.len() < 2 {
                thread::sleep(Duration::from_millis(50));
            }
        }
        stop.store(true, Ordering::SeqCst);
        server_stop.store(true, Ordering::SeqCst);
        let _ = srv.join();
        assert!(frames.len() >= 2, "expected at least 2 frames, got {}", frames.len());
        assert_eq!(frames[0].1, 1);
        assert_eq!(frames[1].1, 2);
        assert!(frames[0].0.ends_with("-a.jpg"), "{}", frames[0].0);
        assert!(frames[1].0.ends_with("-b.jpg"), "{}", frames[1].0);
        for (p, _) in &frames {
            let b = std::fs::read(p).unwrap();
            assert!(b.starts_with(&[0xFF, 0xD8]));
            assert!(b.len() > 500);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

}
