//! 会话持久化：%LOCALAPPDATA%\mihome-app\session.json

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Session {
    pub user_id: String,
    pub c_user_id: String,
    pub device_id: String,
    pub ssecurity: String,
    pub service_token: String,
    pub sid: String,
    /// 登录后拿到的全部 cookie（按 name 存，发送时统一拼 Cookie 头）
    #[serde(default)]
    pub cookies: BTreeMap<String, String>,
    #[serde(default)]
    pub saved_at: i64,
    /// 换票用的 location（续期 serviceToken 时复用）
    #[serde(default)]
    pub location: Option<String>,
    /// 换票时的 nonce（续期时复用）
    #[serde(default)]
    pub nonce: Option<String>,
}

pub fn dir() -> PathBuf {
    dir_cached().clone()
}

/// 数据目录：优先 %LOCALAPPDATA%\mihome-app（macOS 使用 ~/Library/Application Support/mihome-app）；
/// 再退到程序目录。结果缓存，避免每次 IO 都探测一遍。
fn dir_cached() -> &'static PathBuf {
    use std::sync::OnceLock;
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let local = std::env::var("LOCALAPPDATA").map(PathBuf::from).ok();
        let mut candidates: Vec<PathBuf> = Vec::new();
        // 允许外部进程（mihomed / 测试）显式指定数据目录
        if let Ok(d) = std::env::var("MIHOME_DATA_DIR") {
            if !d.is_empty() {
                candidates.push(PathBuf::from(d));
            }
        }
        if let Some(b) = local {
            candidates.push(b.join("mihome-app"));
        }
        #[cfg(target_os = "macos")]
        if let Ok(home) = std::env::var("HOME") {
            candidates.push(
                PathBuf::from(home)
                    .join("Library")
                    .join("Application Support")
                    .join("mihome-app"),
            );
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
                if !xdg.is_empty() {
                    candidates.push(PathBuf::from(xdg).join("mihome-app"));
                }
            }
            if let Ok(home) = std::env::var("HOME") {
                candidates.push(
                    PathBuf::from(home)
                        .join(".local")
                        .join("share")
                        .join("mihome-app"),
                );
            }
        }
        candidates.push(std::env::temp_dir().join("mihome-app"));
        if let Ok(exe) = std::env::current_exe() {
            if let Some(p) = exe.parent() {
                candidates.push(p.join("data"));
            }
        }
        for d in &candidates {
            if probe_writable(d) {
                return d.clone();
            }
        }
        candidates
            .into_iter()
            .next()
            .unwrap_or_else(|| std::env::temp_dir().join("mihome-app"))
    })
}

fn probe_writable(d: &std::path::Path) -> bool {
    if std::fs::create_dir_all(d).is_err() {
        return false;
    }
    let probe = d.join(format!(".probe-{}", std::process::id()));
    let ok = std::fs::write(&probe, b"ok").is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

pub fn path() -> PathBuf {
    dir().join("session.json")
}

pub fn load() -> Option<Session> {
    let raw = std::fs::read_to_string(path()).ok()?;
    // 兼容两种格式：{ "enc": "dpapi", "data": "<b64>" } 或明文会话 JSON
    if let Ok(env) = serde_json::from_str::<serde_json::Value>(&raw) {
        if env.get("enc").and_then(|v| v.as_str()) == Some("dpapi") {
            use base64::Engine;
            let b64 = env.get("data").and_then(|v| v.as_str())?;
            let bytes = base64::engine::general_purpose::STANDARD.decode(b64).ok()?;
            let plain = crate::dpapi::unprotect(&bytes)?;
            return serde_json::from_slice(&plain).ok();
        }
    }
    serde_json::from_str(&raw).ok()
}

pub fn save(s: &Session) -> std::io::Result<()> {
    std::fs::create_dir_all(dir())?;
    let plain = serde_json::to_vec_pretty(s).unwrap_or_default();
    let encrypt = crate::settings::Settings::load().encrypt_session;
    if encrypt {
        if let Some(secret) = crate::dpapi::protect(&plain) {
            use base64::Engine;
            let env = serde_json::json!({
                "enc": "dpapi",
                "v": 1,
                "data": base64::engine::general_purpose::STANDARD.encode(secret),
            });
            return std::fs::write(path(), serde_json::to_vec_pretty(&env).unwrap_or_default());
        }
    }
    std::fs::write(path(), plain)
}

pub fn clear() {
    let _ = std::fs::remove_file(path());
}

/// 稳定的设备 ID（登录前就要用于 UA / cookie，登录后写进会话）
pub fn device_id() -> String {
    let p = dir().join("device_id.txt");
    if let Ok(s) = std::fs::read_to_string(&p) {
        let s = s.trim().to_string();
        if !s.is_empty() {
            return s;
        }
    }
    let mut b = [0u8; 16];
    rand_bytes(&mut b);
    let s: String = b.iter().map(|x| format!("{:02X}", x)).collect();
    let _ = std::fs::create_dir_all(dir());
    let _ = std::fs::write(&p, &s);
    s
}

fn rand_bytes(b: &mut [u8]) {
    use std::time::{SystemTime, UNIX_EPOCH};
    let mut seed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9E3779B97F4A7C15)
        ^ (std::process::id() as u64) << 32;
    for x in b.iter_mut() {
        // xorshift64*
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        *x = (seed & 0xff) as u8;
    }
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
