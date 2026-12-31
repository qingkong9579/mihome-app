//! 小米摄像头辅助：型号识别、画面源（go2rtc）配置、局域网地址与取流地址拼装。
//!
//! 设计参考了 Feiyudevs/MiHomeHub 的公开行为（GPL-3.0，仅参考思路与协议参数，未复制其代码）：
//! 米家云端接口不返回摄像头视频流，画面要在局域网经小米 P2P 握手取得；这里交给独立进程
//! go2rtc（MIT，见 `assets/tools/go2rtc-LICENSE.txt`）完成握手 / 转码，本项目只负责：
//! 发现摄像头、生成临时配置、托管 go2rtc 进程、轮询快照并在界面展示。
//!
//! 本模块不读写账号文件；`pass_token` 只从已登录的 [`Session`] 内存 cookie 里取。

use crate::store::Session;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

pub const GO2RTC_VERSION: &str = "1.11.0";
/// 「小米室外摄像机电池版」室内机型号前缀：本身没有镜头，只做转发基站。
pub const RECEIVER_MODEL_PREFIX: &str = "mxiang.camera.mwc10";
/// 挂在室内机后面的电池摄像机前缀：没有自己的局域网地址，取流要借室内机的。
pub const RELAY_CAMERA_MODEL_PREFIX: &str = "mxiang.camera.mwc11";

const DISPLAY_MODELS: &[&str] = &[
    "xiaomi.wifispeaker.x6a", // 小米智能家庭屏 6
    "xiaomi.wifispeaker.x10a", // 小米智能家庭屏 10
    "xiaomi.wifispeaker.x08c", // Redmi 小爱触屏音箱 8
    "xiaomi.wifispeaker.x08e", // Redmi 小爱触屏音箱 Pro 8
];

const LOCK_CAMERA_MODELS: &[&str] = &[
    "xiaomi.lock.s2",
    "loock.lock.t1pro",
    "loock.lock.t3pul",
    "loock.lock.t3pmax",
    "loock.lock.fvl109",
    "loock.lock.fcl112",
];

/// 摄像头细分类型（只用于界面标签与提示）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraKind {
    /// 普通摄像机 / 电池摄像机 / 可视门铃。
    Camera,
    /// 门锁猫眼 / 猫眼可视门铃。
    Peephole,
    /// 带摄像头的触屏音箱 / 智能家庭屏（画面轨为主，用 `audio=0` 取流）。
    Display,
    /// 挂在电池摄像机套装室内机后面的子摄像机。
    RelayCamera,
}

impl CameraKind {
    pub fn label(self) -> &'static str {
        match self {
            CameraKind::Camera => "摄像头",
            CameraKind::Peephole => "猫眼 / 可视门锁",
            CameraKind::Display => "带摄像头的家庭屏",
            CameraKind::RelayCamera => "电池摄像机（室内机转发）",
        }
    }
}

fn norm_model(model: &str) -> String {
    model
        .trim()
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

/// 按型号判断是不是摄像头 / 可视门铃 / 门锁猫眼 / 带摄像头的家庭屏。
///
/// 规则（与 MiHomeHub 的公开判定保持一致的最小集）：
/// - 电池摄像机套装的**室内机**（`mxiang.camera.mwc10*`）本身没有镜头，不算摄像头；
/// - 挂在室内机后的电池摄像机（`mxiang.camera.mwc11*`）算摄像头；
/// - 型号段含 `.camera.` / `.ipc` / `.cateye.` 算摄像头（纯响铃门铃 `*.doorbell.*` 不算，机身无镜头）；
/// - 带摄像头的家庭屏、已知猫眼门锁按型号列表兜底。
///
/// 需要 MIoT 规格才能确认的少数型号（规格声明 p2p-stream / video-doorbell）不在设备列表阶段猜，
/// 仍归「其他设备」走通用页；不做名称关键字猜测，避免把「摄像头插座」之类误判成摄像头。
pub fn kind_of(model: &str, _name: &str) -> Option<CameraKind> {
    let m = norm_model(model);
    if m.is_empty() {
        return None;
    }
    if m.starts_with(RECEIVER_MODEL_PREFIX) {
        return None;
    }
    if m.starts_with(RELAY_CAMERA_MODEL_PREFIX) {
        return Some(CameraKind::RelayCamera);
    }
    if m.contains(".cateye.") || LOCK_CAMERA_MODELS.contains(&m.as_str()) {
        return Some(CameraKind::Peephole);
    }
    if DISPLAY_MODELS.contains(&m.as_str()) {
        return Some(CameraKind::Display);
    }
    if m.contains(".camera.") || m.contains(".ipc") {
        return Some(CameraKind::Camera);
    }
    None
}

pub fn is_camera_model(model: &str, name: &str) -> bool {
    kind_of(model, name).is_some()
}

/// 规格 urn 是否声明了摄像头 / 可视门铃能力（供未来在规格阶段补判；当前只用于测试与文档）。
pub fn urn_has_camera(urn: &str) -> bool {
    let u = urn.to_ascii_lowercase();
    u.contains(":device:camera:") || u.contains(":device:video-doorbell:")
}

/// 从内存会话 cookie 里取 passToken（go2rtc 的 xiaomi 源要用它换 P2P 凭证）。
/// 只读；调用方绝不能把它写日志或展示到界面。
pub fn pass_token(session: &Session) -> Option<String> {
    for k in ["passToken", "pass_token", "passToken.xiaomi.com"] {
        if let Some(v) = session.cookies.get(k) {
            let t = v.trim();
            if !t.is_empty() {
                return Some(t.to_string());
            }
        }
    }
    session
        .cookies
        .iter()
        .find(|(k, v)| k.to_ascii_lowercase().ends_with("passtoken") && !v.trim().is_empty())
        .map(|(_, v)| v.trim().to_string())
}

fn safe_token(s: &str, keep: bool) -> String {
    s.chars()
        .filter(|c| {
            if keep {
                c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')
            } else {
                c.is_ascii_alphanumeric()
            }
        })
        .take(48)
        .collect()
}

/// go2rtc 内的流名称：只含 ASCII 字母数字下划线，与 DID 解耦但保持一一对应（取 DID 尾部）。
pub fn stream_name(did: &str) -> String {
    let body = safe_token(did, false);
    if body.is_empty() {
        "cam".to_string()
    } else {
        format!("cam_{body}")
    }
}

/// 合法的局域网单播 IPv4：10/8、172.16/12、192.168/16，另接受 100.64/10（部分组网）。
/// 回环、198.18/15（代理 TUN 假地址）与其他公网地址一律拒绝。
pub fn is_lan_ipv4(s: &str) -> bool {
    let Ok(ip) = s.trim().parse::<Ipv4Addr>() else {
        return false;
    };
    let o = ip.octets();
    o[0] == 10
        || (o[0] == 172 && (16..=31).contains(&o[1]))
        || (o[0] == 192 && o[1] == 168)
        || (o[0] == 100 && (64..=127).contains(&o[1]))
}

pub fn valid_lan_ip(raw: &str) -> Option<String> {
    let s = raw.trim();
    if is_lan_ipv4(s) {
        Some(s.to_string())
    } else {
        None
    }
}

/// 取流需要的设备最小信息（由设备列表填充）。
#[derive(Debug, Clone, PartialEq)]
pub struct CameraDevice {
    pub did: String,
    pub model: String,
    pub local_ip: String,
}

/// 实际写进 go2rtc stream 的目标：普通摄像机 did = 自己；电池摄像机走室内机转发并带 subdid。
#[derive(Debug, Clone, PartialEq)]
pub struct StreamTarget {
    /// 用户选中的摄像头 did（用于快照文件、回调去重）。
    pub camera_did: String,
    /// URL 里的 did：普通摄像机是自己，电池摄像机是室内机。
    pub did: String,
    pub model: String,
    pub ip: String,
    /// 电池摄像机挂在室内机后时填摄像机的 did。
    pub subdid: Option<String>,
}

/// 从设备列表解析某台摄像头的取流目标。电池摄像机需要同列表里的室内机（`mxiang.camera.mwc10*`）。
pub fn resolve_target(devices: &[CameraDevice], camera_did: &str) -> Result<StreamTarget, String> {
    let cam = devices
        .iter()
        .find(|d| d.did == camera_did)
        .ok_or_else(|| "设备列表里找不到这台摄像头".to_string())?;
    let m = norm_model(&cam.model);
    if m.starts_with(RELAY_CAMERA_MODEL_PREFIX) {
        let hub = devices
            .iter()
            .find(|d| norm_model(&d.model).starts_with(RECEIVER_MODEL_PREFIX))
            .ok_or_else(|| "电池摄像机需要配套的室内机转发，但账号设备列表里没有找到室内机".to_string())?;
        let ip = valid_lan_ip(&hub.local_ip)
            .ok_or_else(|| "电池摄像机通过室内机转发，但室内机没有上报可用的局域网地址".to_string())?;
        return Ok(StreamTarget {
            camera_did: cam.did.clone(),
            did: hub.did.clone(),
            model: hub.model.trim().trim_end_matches('\\').to_string(),
            ip,
            subdid: Some(cam.did.clone()),
        });
    }
    let ip = valid_lan_ip(&cam.local_ip).ok_or_else(|| {
        if cam.local_ip.trim().is_empty() {
            "米家设备列表没有上报这台摄像头的局域网地址（localip）。请确认摄像机在线并与电脑在同一局域网，稍后重新刷新设备列表再试".to_string()
        } else {
            "设备上报的地址不是可用的局域网单播地址，无法直连取流".to_string()
        }
    })?;
    Ok(StreamTarget {
        camera_did: cam.did.clone(),
        did: cam.did.clone(),
        model: cam.model.trim().trim_end_matches('\\').to_string(),
        ip,
        subdid: None,
    })
}

/// 拼出 go2rtc 的 xiaomi 源地址（账号 uid / 区域 / 局域网 IP / did / model）。
/// `audio=0`：这个客户端只取快照与视频轨，不让画面源等待不存在的音频轨。
/// passToken 不在这里出现，它只写在 go2rtc 配置的 `xiaomi:` 段。
pub fn build_xiaomi_url(target: &StreamTarget, uid: &str) -> String {
    let uid = safe_token(uid, false);
    let mut url = format!(
        "xiaomi://{uid}:cn@{}?did={}&model={}",
        target.ip,
        urlencoding::encode(&target.did),
        urlencoding::encode(&target.model)
    );
    if let Some(sub) = &target.subdid {
        url.push_str("&subdid=");
        url.push_str(&urlencoding::encode(sub));
    }
    url.push_str("&audio=0");
    url
}

fn yaml_str(s: &str) -> String {
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into())
}

/// 生成 go2rtc 配置文本。`xiaomi:` 段携带 passToken，属于敏感文件：只写到数据目录，
/// 停止预览 / 退出登录时删除，不进入日志与仓库。
pub fn build_go2rtc_yaml(
    uid: &str,
    pass_token: &str,
    api_port: u16,
    rtsp_port: u16,
    webrtc_port: u16,
    streams: &[(String, String)],
) -> String {
    let uid = safe_token(uid, false);
    let mut out = String::new();
    out.push_str("log:\n  level: info\n");
    out.push_str(&format!("api:\n  listen: \"127.0.0.1:{api_port}\"\n"));
    out.push_str(&format!("rtsp:\n  listen: \"127.0.0.1:{rtsp_port}\"\n"));
    out.push_str(&format!(
        "webrtc:\n  listen: \"127.0.0.1:{webrtc_port}\"\n  candidates:\n    - \"127.0.0.1:{webrtc_port}\"\n"
    ));
    out.push_str(&format!("xiaomi:\n  {uid}: {}\n", yaml_str(pass_token)));
    if streams.is_empty() {
        out.push_str("streams: {}\n");
    } else {
        out.push_str("streams:\n");
        for (name, src) in streams {
            out.push_str(&format!("  {}: {}\n", safe_token(name, true), yaml_str(src)));
        }
    }
    out
}

pub fn frame_url(api_port: u16, stream: &str) -> String {
    format!(
        "http://127.0.0.1:{api_port}/api/frame.jpeg?src={}",
        urlencoding::encode(stream)
    )
}

/// go2rtc 自带网页播放器；默认浏览器打开即可看实时画面（MSE / WebRTC，由 go2rtc 提供）。
pub fn web_player_url(api_port: u16, stream: &str) -> String {
    format!(
        "http://127.0.0.1:{api_port}/stream.html?src={}",
        urlencoding::encode(stream)
    )
}

pub fn streams_api_url(api_port: u16) -> String {
    format!("http://127.0.0.1:{api_port}/api/streams")
}

/// 依次查找 go2rtc：环境变量 `MIHOME_GO2RTC` → 数据目录 `camera/<go2rtc>` →
/// exe 所在目录及各级父目录的 `<go2rtc> / tools / assets/tools / Resources/assets/tools / bin` → 当前工作目录。
pub fn find_go2rtc() -> Option<PathBuf> {
    find_go2rtc_from(std::env::current_exe().ok().as_deref(), &crate::store::dir())
}

pub fn go2rtc_binary_name() -> &'static str {
    if cfg!(windows) { "go2rtc.exe" } else { "go2rtc" }
}

pub fn find_go2rtc_from(exe: Option<&Path>, data_dir: &Path) -> Option<PathBuf> {
    if let Ok(p) = std::env::var("MIHOME_GO2RTC") {
        let pb = PathBuf::from(p);
        if pb.is_file() {
            return Some(pb);
        }
    }
    let name = go2rtc_binary_name();
    let mut candidates = vec![data_dir.join("camera").join(name)];
    if let Some(exe) = exe {
        for anc in exe.ancestors().skip(1).take(8) {
            candidates.push(anc.join(name));
            candidates.push(anc.join("tools").join(name));
            candidates.push(anc.join("assets").join("tools").join(name));
            candidates.push(anc.join("Resources").join("assets").join("tools").join(name));
            candidates.push(anc.join("bin").join(name));
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("assets").join("tools").join(name));
        candidates.push(cwd.join(name));
    }
    candidates.into_iter().find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn session_with(cookies: &[(&str, &str)]) -> Session {
        Session {
            cookies: cookies
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect::<BTreeMap<_, _>>(),
            ..Default::default()
        }
    }

    #[test]
    fn camera_models_are_detected_and_plain_models_are_not() {
        assert_eq!(kind_of("chuangmi.camera.ipc019", "客厅"), Some(CameraKind::Camera));
        assert_eq!(kind_of("chuangmi.camera.v6\\", "小白"), Some(CameraKind::Camera));
        assert_eq!(kind_of("isa.ipc.1234", ""), Some(CameraKind::Camera));
        assert_eq!(kind_of("loock.cateye.v01", ""), Some(CameraKind::Peephole));
        assert_eq!(kind_of("xiaomi.lock.s2", ""), Some(CameraKind::Peephole));
        assert_eq!(kind_of("xiaomi.wifispeaker.x10a", ""), Some(CameraKind::Display));
        assert_eq!(kind_of("mxiang.camera.mwc11", ""), Some(CameraKind::RelayCamera));
        // 电池摄像机的室内机本身没有镜头
        assert_eq!(kind_of("mxiang.camera.mwc10", ""), None);
        // 纯响铃门铃、普通门锁、灯、空调、插座都不是摄像头
        for m in ["linp.doorbell.g04", "linp.lock.123", "yeelink.light.bslamp2", "xiaomi.aircondition.mt6", "yutai.plug.fsov8w"] {
            assert_eq!(kind_of(m, "摄像头插座"), None, "model {m}");
        }
        assert_eq!(kind_of("", "摄像头"), None);
        assert_eq!(kind_of("  ", ""), None);
    }

    #[test]
    fn pass_token_reads_cookie_aliases_without_leaking() {
        assert_eq!(pass_token(&session_with(&[("passToken", " abc ")])), Some("abc".into()));
        let mut s = session_with(&[("passToken", "")]);
        s.cookies.insert("passToken.xiaomi.com".into(), "xyz".into());
        assert_eq!(pass_token(&s), Some("xyz".into()));
        assert_eq!(pass_token(&session_with(&[("serviceToken", "svc")])), None);
    }

    #[test]
    fn lan_ip_validation_only_accepts_private_unicast() {
        for ip in ["192.168.1.5", "10.0.0.2", "172.16.0.9", "172.31.255.254", "100.64.1.2"] {
            assert!(is_lan_ipv4(ip), "{ip}");
        }
        for ip in ["", "127.0.0.1", "8.8.8.8", "172.32.0.1", "198.18.0.1", "192.168.1.500", "192.168.1.5:80", " https://192.168.1.5"] {
            assert!(!is_lan_ipv4(ip), "{ip}");
        }
        assert_eq!(valid_lan_ip(" 192.168.1.8 "), Some("192.168.1.8".into()));
        assert_eq!(valid_lan_ip("192.168.1.8:80"), None);
    }

    #[test]
    fn stream_target_uses_camera_ip_or_hub_relay() {
        let devices = vec![
            CameraDevice { did: "cam-1".into(), model: "chuangmi.camera.ipc019".into(), local_ip: "192.168.1.20".into() },
            CameraDevice { did: "hub-1".into(), model: "mxiang.camera.mwc10".into(), local_ip: "192.168.1.21".into() },
            CameraDevice { did: "cam-2".into(), model: "mxiang.camera.mwc11".into(), local_ip: "".into() },
            CameraDevice { did: "cam-off".into(), model: "chuangmi.camera.v6".into(), local_ip: "".into() },
        ];
        let t = resolve_target(&devices, "cam-1").unwrap();
        assert_eq!(t.did, "cam-1");
        assert_eq!(t.ip, "192.168.1.20");
        assert_eq!(t.subdid, None);
        let url = build_xiaomi_url(&t, "12345");
        assert_eq!(url, "xiaomi://12345:cn@192.168.1.20?did=cam-1&model=chuangmi.camera.ipc019&audio=0");
        assert!(!url.contains("passToken"));

        // 电池摄像机借室内机的 IP / did / model，并带 subdid
        let r = resolve_target(&devices, "cam-2").unwrap();
        assert_eq!((r.did.as_str(), r.ip.as_str(), r.model.as_str()), ("hub-1", "192.168.1.21", "mxiang.camera.mwc10"));
        assert_eq!(r.subdid.as_deref(), Some("cam-2"));
        let rurl = build_xiaomi_url(&r, "12345");
        assert!(rurl.contains("did=hub-1&model=mxiang.camera.mwc10&subdid=cam-2&audio=0"), "{rurl}");

        // 没有局域网地址：给出可操作错误，不发请求
        let err = resolve_target(&devices, "cam-off").unwrap_err();
        assert!(err.contains("局域网地址"), "{err}");
        assert!(resolve_target(&devices, "nope").is_err());
    }

    #[test]
    fn yaml_contains_only_expected_sections_and_quotes_secrets() {
        let streams = vec![(
            stream_name("cam-1"),
            "xiaomi://12345:cn@192.168.1.20?did=cam-1&model=chuangmi.camera.ipc019&audio=0".to_string(),
        )];
        let yaml = build_go2rtc_yaml("12345", "secret: token#", 1984, 8554, 8555, &streams);
        assert!(yaml.contains("api:\n  listen: \"127.0.0.1:1984\""));
        assert!(yaml.contains("rtsp:\n  listen: \"127.0.0.1:8554\""));
        assert!(yaml.contains("webrtc:\n  listen: \"127.0.0.1:8555\""));
        assert!(yaml.contains("xiaomi:\n  12345: \"secret: token#\""));
        assert!(yaml.contains("  cam_cam1: \"xiaomi://12345:cn@192.168.1.20"));
        assert!(frame_url(1984, "cam_cam1").starts_with("http://127.0.0.1:1984/api/frame.jpeg?src=cam_cam1"));
        assert!(web_player_url(1984, "cam_cam1").starts_with("http://127.0.0.1:1984/stream.html?src=cam_cam1"));
        assert!(streams_api_url(1984).ends_with("/api/streams"));
        // 空流列表也是合法 YAML
        assert!(build_go2rtc_yaml("1", "t", 1, 2, 3, &[]).contains("streams: {}"));
    }
}
