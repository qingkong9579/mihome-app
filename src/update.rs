//! 应用自动更新（GitHub Releases）。
//!
//! 流程：查询 `releases/latest` → 语义化版本比较 → 下载 setup 安装包（或历史裸 exe / zip）
//! → 校验 SHA-256（若发布带 `.sha256` 边车）→ 生成脱离本进程的更新器脚本。
//!
//! 更新器策略（学习 Argus / Tauri 的 NSIS 思路）：
//! - setup 安装包：等本进程退出后静默运行 `setup /S`（NSIS 按注册表 InstallLocation 就地覆盖，
//!   连 exe + assets 一起更新），再重启、自删安装包。
//! - 裸 exe / zip：等本进程退出后 copy 覆盖 exe，再重启、自删。
//!
//! 只访问 GitHub 官方 API 与 release 资产域名；不读取账号、会话、Cookie 或任何本地凭据。
//! 下载写入数据目录下的 `update/`，校验大小 / 文件头 /（可选）SHA-256 后再应用。

use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::{Path, PathBuf};

/// 默认发布仓库（可用环境变量 MIHOME_UPDATE_REPO 覆盖，便于镜像 / 自测）。
pub const DEFAULT_REPO: &str = "qingkong9579/mihome-app";

pub fn repo() -> String {
    std::env::var("MIHOME_UPDATE_REPO")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_REPO.to_string())
}

/// 更新阶段。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdatePhase {
    Idle,
    Checking,
    UpToDate,
    Available,
    Downloading,
    Ready,
    Failed,
}

/// 更新状态快照（在后台线程与界面之间传递）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateInfo {
    pub phase: UpdatePhase,
    pub current: String,
    pub latest: Option<String>,
    pub asset_name: Option<String>,
    pub url: Option<String>,
    pub sha256_url: Option<String>,
    pub is_zip: bool,
    pub is_installer: bool,
    pub size: u64,
    pub notes: String,
    pub error: Option<String>,
    pub downloaded: u64,
    pub total: u64,
}

impl UpdateInfo {
    pub fn idle(current: &str) -> Self {
        UpdateInfo {
            phase: UpdatePhase::Idle,
            current: current.to_string(),
            latest: None,
            asset_name: None,
            url: None,
            sha256_url: None,
            is_zip: false,
            is_installer: false,
            size: 0,
            notes: String::new(),
            error: None,
            downloaded: 0,
            total: 0,
        }
    }
}

/// 一个可安装的发布版本解析结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub tag: String,
    pub url: String,
    pub asset_name: String,
    pub size: u64,
    pub sha256_url: Option<String>,
    pub is_zip: bool,
    pub is_installer: bool,
    pub notes: String,
}

/// 去掉前导 `v` / 空格，取出版本号（保留预发布后缀用于展示）。
pub fn normalize_version(tag: &str) -> String {
    let t = tag.trim();
    let t = t
        .strip_prefix('v')
        .or_else(|| t.strip_prefix('V'))
        .unwrap_or(t);
    t.trim().to_string()
}

/// 把版本号拆成点分的数字段（非数字部分截断），用于比较。
fn version_parts(v: &str) -> Vec<u64> {
    normalize_version(v)
        .split(['.', '-', '+'])
        .map(|seg| {
            let digits: String = seg.chars().take_while(|c| c.is_ascii_digit()).collect();
            digits.parse::<u64>().unwrap_or(0)
        })
        .collect()
}

/// 语义化版本比较：`latest` 是否比 `current` 更新。缺失的段按 0 处理。
pub fn is_newer(current: &str, latest: &str) -> bool {
    let a = version_parts(current);
    let b = version_parts(latest);
    let n = a.len().max(b.len());
    for i in 0..n {
        let x = a.get(i).copied().unwrap_or(0);
        let y = b.get(i).copied().unwrap_or(0);
        if y != x {
            return y > x;
        }
    }
    false
}

/// 自动检查节流：距上次检查 `last_check_ms` 超过 `interval_ms` 才自动检查（手动检查不受限）。
pub fn should_auto_check(last_check_ms: i64, now_ms: i64, interval_ms: i64) -> bool {
    last_check_ms <= 0 || now_ms.saturating_sub(last_check_ms) >= interval_ms
}

fn exe_score(name: &str) -> u8 {
    let lower = name.to_ascii_lowercase();
    // setup 安装包优先（应用内自动更新会静默运行它，连 assets 一起覆盖）。
    if lower.contains("setup") || lower.contains("install") {
        5
    } else if lower.contains("gpui") {
        3
    } else if lower.contains("win") || lower.contains("x86") || lower.contains("64") {
        2
    } else {
        1
    }
}

/// 从 `releases/latest` 的 JSON 里挑出可安装资产（优先 .exe，其次 .zip）。
pub fn parse_release(v: &Value) -> Result<Release, String> {
    let tag = v
        .get("tag_name")
        .and_then(|x| x.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "发布响应缺少 tag_name".to_string())?;
    let notes = v
        .get("body")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let assets = v
        .get("assets")
        .and_then(|a| a.as_array())
        .ok_or_else(|| "该发布没有可下载的资产".to_string())?;

    let mut pick_exe: Option<&Value> = None;
    let mut pick_zip: Option<&Value> = None;
    for a in assets {
        let name = a.get("name").and_then(|x| x.as_str()).unwrap_or("");
        let url = a
            .get("browser_download_url")
            .and_then(|x| x.as_str())
            .unwrap_or("");
        if url.is_empty() {
            continue;
        }
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".exe") {
            let better = match pick_exe {
                Some(prev) => {
                    let pn = prev
                        .get("name")
                        .and_then(|x| x.as_str())
                        .unwrap_or("");
                    exe_score(name) > exe_score(pn)
                }
                None => true,
            };
            if better {
                pick_exe = Some(a);
            }
        } else if lower.ends_with(".zip") && pick_zip.is_none() {
            pick_zip = Some(a);
        }
    }
    let (chosen, is_zip) = match (pick_exe, pick_zip) {
        (Some(a), _) => (a, false),
        (None, Some(a)) => (a, true),
        (None, None) => return Err("该发布没有 .exe 或 .zip 安装包".into()),
    };
    let asset_name = chosen
        .get("name")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let url = chosen
        .get("browser_download_url")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let size = chosen.get("size").and_then(|x| x.as_u64()).unwrap_or(0);
    let is_installer = !is_zip
        && {
            let l = asset_name.to_ascii_lowercase();
            l.contains("setup") || l.contains("install")
        };
    // 找同名 `.sha256` 边车资产（内容是 "<hex>  <name>"），下载后取来校验完整性。
    let sha256_url = find_sha256(assets, &asset_name);
    Ok(Release {
        version: normalize_version(tag),
        tag: tag.to_string(),
        url,
        asset_name,
        size,
        sha256_url,
        is_zip,
        is_installer,
        notes: notes.chars().take(4000).collect(),
    })
}

/// 在 assets 里找 `<asset_name>.sha256` 边车，返回小写 hex 摘要（解析失败返回 None）。
fn find_sha256(assets: &[Value], asset_name: &str) -> Option<String> {
    let want = format!("{asset_name}.sha256");
    let want_lower = want.to_ascii_lowercase();
    for a in assets {
        let name = a.get("name").and_then(|x| x.as_str()).unwrap_or("");
        let url = a.get("browser_download_url").and_then(|x| x.as_str()).unwrap_or("");
        if name.to_ascii_lowercase() != want_lower || url.is_empty() {
            continue;
        }
        // 摘要内容需在下载后才知道；这里只记录 URL，实际校验时再取。
        return Some(url.to_string());
    }
    None
}

/// 请求 GitHub `repos/{repo}/releases/latest` 并解析。
pub async fn fetch_latest(client: &reqwest::Client, repo: &str) -> Result<Release, String> {
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    fetch_release_at(client, &url).await
}

/// GET 任意 release JSON 地址并解析（拆出来便于本地 mock 测试；生产走 GitHub API）。
pub async fn fetch_release_at(client: &reqwest::Client, url: &str) -> Result<Release, String> {
    let resp = client
        .get(url)
        .header("User-Agent", "mihome-gpui-updater")
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("请求 GitHub Releases 失败：{e}"))?;
    let status = resp.status();
    if status.as_u16() == 404 {
        return Err("该仓库还没有发布版本（releases/latest 返回 404）".into());
    }
    if !status.is_success() {
        return Err(format!("GitHub API 返回 HTTP {}", status.as_u16()));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("读取发布信息失败：{e}"))?;
    if bytes.len() > 4 * 1024 * 1024 {
        return Err("发布信息过大，已拒绝".into());
    }
    let v: Value = serde_json::from_slice(&bytes).map_err(|e| format!("解析发布 JSON 失败：{e}"))?;
    parse_release(&v)
}

/// 下载资产到 `dest`（先写 `.part` 再改名）。`on_progress(已下载, 总大小)` 每收到一块回调一次。
pub async fn download_with_progress<F: FnMut(u64, u64)>(
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
    max_bytes: u64,
    mut on_progress: F,
) -> Result<PathBuf, String> {
    if !url.starts_with("https://") {
        return Err("下载地址不是 https，已拒绝".into());
    }
    let mut resp = client
        .get(url)
        .header("User-Agent", "mihome-gpui-updater")
        .send()
        .await
        .map_err(|e| format!("下载失败：{e}"))?;
    if !resp.status().is_success() {
        return Err(format!("下载返回 HTTP {}", resp.status().as_u16()));
    }
    let total = resp.content_length().unwrap_or(0);
    if total > max_bytes {
        return Err(format!("安装包过大（{} 字节），已拒绝", total));
    }
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("创建更新目录失败：{e}"))?;
    }
    let part = dest.with_extension("part");
    let mut file = std::fs::File::create(&part).map_err(|e| format!("创建临时文件失败：{e}"))?;
    let mut downloaded: u64 = 0;
    loop {
        match resp.chunk().await {
            Ok(Some(chunk)) => {
                downloaded += chunk.len() as u64;
                if downloaded > max_bytes {
                    let _ = std::fs::remove_file(&part);
                    return Err(format!("下载超过上限（{} 字节），已中止", max_bytes));
                }
                use std::io::Write;
                file.write_all(&chunk).map_err(|e| format!("写入失败：{e}"))?;
                on_progress(downloaded, total);
            }
            Ok(None) => break,
            Err(e) => {
                let _ = std::fs::remove_file(&part);
                return Err(format!("下载中断：{e}"));
            }
        }
    }
    drop(file);
    // 基本文件头校验：exe 以 MZ 开头；zip 以 PK 开头。
    let head = {
        use std::io::Read;
        let mut f = std::fs::File::open(&part).map_err(|e| format!("打开下载文件失败：{e}"))?;
        let mut buf = [0u8; 2];
        f.read_exact(&mut buf).map(|_| buf)
    }
    .map_err(|e| format!("读取下载文件失败：{e}"))?;
    let ok = (head[0] == b'M' && head[1] == b'Z') || (head[0] == b'P' && head[1] == b'K');
    if !ok {
        let _ = std::fs::remove_file(&part);
        return Err("下载文件不是可识别的 exe / zip，已丢弃".into());
    }
    let _ = std::fs::remove_file(dest);
    std::fs::rename(&part, dest).map_err(|e| format!("移动安装包失败：{e}"))?;
    Ok(dest.to_path_buf())
}

/// 生成更新器批处理内容（纯函数，可测不产生副作用）：等待 `pid` 退出 → 用 `payload`
/// 覆盖 `exe` → 重启 → 自删。
/// 生成更新器批处理内容（纯函数，可测不产生副作用）。
///
/// - `is_installer == true`：`payload` 是 NSIS setup.exe。等 `pid` 退出后静默运行
///   `setup /S /D=<exe 所在目录>`（连 exe + assets 一起覆盖），再重启、自删。
/// - `is_installer == false`：`payload` 是裸 exe。等 `pid` 退出后 copy 覆盖 exe，再重启、自删。
///
/// NSIS 的 `/D=` 必须是命令行最后一个、不带引号的参数（含空格也按整行余下部分解析）。
pub fn build_updater_script(exe: &Path, payload: &Path, pid: u32, is_installer: bool) -> String {
    let mut lines: Vec<String> = vec![
        "@echo off".into(),
        "setlocal".into(),
        format!("set \"NEW={}\"", payload.display()),
        format!("set \"EXE={}\"", exe.display()),
        format!("set \"PID={}\"", pid),
        ":wait".into(),
        "tasklist /FI \"PID eq %PID%\" 2>nul | findstr /R /C:\" %PID% \" >nul".into(),
        "if %errorlevel%==0 (".into(),
        "  timeout /t 1 /nobreak >nul".into(),
        "  goto wait".into(),
        ")".into(),
        "timeout /t 1 /nobreak >nul".into(),
    ];
    if is_installer {
        // 静默运行 setup：NSIS 按注册表 InstallLocation 就地覆盖（exe + assets），不传 /D。
        // 万一安装失败（如目录被占用）再重试一次，然后无论如何清理安装包并重启主程序。
        lines.push("\"%NEW%\" /S".into());
        lines.push("if %errorlevel% neq 0 (".into());
        lines.push("  timeout /t 2 /nobreak >nul".into());
        lines.push("  \"%NEW%\" /S".into());
        lines.push(")".into());
        lines.push("del \"%NEW%\" >nul 2>nul".into());
    } else {
        lines.push(":copy".into());
        lines.push("copy /y \"%NEW%\" \"%EXE%\" >nul 2>nul".into());
        lines.push("if %errorlevel% neq 0 (".into());
        lines.push("  timeout /t 1 /nobreak >nul".into());
        lines.push("  goto copy".into());
        lines.push(")".into());
    }
    lines.push("start \"\" \"%EXE%\"".into());
    lines.push("del \"%~f0\"".into());
    lines.push(String::new());
    lines.join("\r\n")
}

/// 计算文件 SHA-256（小写 hex）。
pub fn sha256_of_file(path: &Path) -> Result<String, String> {
    let mut f = std::fs::File::open(path).map_err(|e| format!("打开文件失败：{e}"))?;
    let mut h = Sha256::new();
    let mut buf = [0u8; 128 * 1024];
    loop {
        let n = f.read(&mut buf).map_err(|e| format!("读取文件失败：{e}"))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// 解析 `.sha256` 文本（形如 `<hex>  <name>` 或纯 hex），取前导 64 位 hex。
pub fn parse_sha256_text(text: &str) -> Option<String> {
    let tok = text.trim().split_whitespace().next()?;
    let t = tok.to_ascii_lowercase();
    if t.len() == 64 && t.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(t)
    } else {
        None
    }
}

/// 下载 `.sha256` 边车并校验已下载文件的摘要；不匹配返回错误。
pub async fn fetch_and_verify_sha256(
    client: &reqwest::Client,
    artifact: &Path,
    sha256_url: &str,
) -> Result<(), String> {
    if !sha256_url.starts_with("https://") {
        return Err("校验文件地址不是 https，已拒绝".into());
    }
    let resp = client
        .get(sha256_url)
        .header("User-Agent", "mihome-gpui-updater")
        .send()
        .await
        .map_err(|e| format!("下载校验文件失败：{e}"))?;
    if !resp.status().is_success() {
        return Err(format!("校验文件返回 HTTP {}", resp.status().as_u16()));
    }
    let body = resp
        .text()
        .await
        .map_err(|e| format!("读取校验文件失败：{e}"))?;
    let expected = parse_sha256_text(&body).ok_or("校验文件内容不是合法的 sha256")?;
    let actual = sha256_of_file(artifact)?;
    if actual != expected {
        return Err(format!(
            "SHA-256 校验不匹配（期望 {expected}，实际 {actual}），已拒绝安装"
        ));
    }
    Ok(())
}

/// 从下载的 zip 里取出体积最大的 `.exe` 条目，写到 `out_dir/mihome-update-new.exe` 并返回路径
/// （复用官方插件的 ZIP 解包器，支持 store / deflate）。
pub fn extract_exe_from_zip(zip_path: &Path, out_dir: &Path) -> Result<PathBuf, String> {
    let data = std::fs::read(zip_path).map_err(|e| format!("读取安装包 zip 失败：{e}"))?;
    let entries = crate::plugin::extract_zip_entries(&data, |name| {
        name.to_ascii_lowercase().ends_with(".exe")
    })
    .map_err(|e| format!("解包 zip 失败：{e}"))?;
    let (_, bytes) = entries
        .into_iter()
        .filter(|(n, b)| !n.ends_with('/') && !b.is_empty())
        .max_by_key(|(_, b)| b.len())
        .ok_or_else(|| "zip 内未找到可用的 exe 文件".to_string())?;
    std::fs::create_dir_all(out_dir).map_err(|e| format!("创建更新目录失败：{e}"))?;
    let out = out_dir.join("mihome-update-new.exe");
    std::fs::write(&out, &bytes).map_err(|e| format!("写出 exe 失败：{e}"))?;
    Ok(out)
}

/// 写出并脱离本进程启动 Windows 更新器；返回脚本路径。调用方随后应退出本进程。
/// 非 Windows 返回错误。
pub fn schedule_apply_windows(
    exe: &Path,
    payload: &Path,
    pid: u32,
    is_installer: bool,
) -> Result<PathBuf, String> {
    #[cfg(windows)]
    {
        let script_dir = payload
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(std::env::temp_dir);
        let script = script_dir.join(format!("mihome-update-{}.bat", std::process::id()));
        std::fs::write(&script, build_updater_script(exe, payload, pid, is_installer))
            .map_err(|e| format!("写入更新器脚本失败：{e}"))?;
        // 脱离本进程启动更新器（新窗口），随后调用方退出。
        use std::os::windows::process::CommandExt;
        const DETACHED: u32 = 0x0000_0008 | 0x0000_0200; // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP
        std::process::Command::new("cmd")
            .args(["/C", &script.to_string_lossy()])
            .creation_flags(DETACHED)
            .spawn()
            .map_err(|e| format!("启动更新器失败：{e}"))?;
        Ok(script)
    }
    #[cfg(not(windows))]
    {
        let _ = (exe, payload, pid, is_installer);
        Err("自动更新目前仅支持 Windows".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn version_compare_handles_dots_and_v_prefix() {
        assert!(is_newer("0.4.0", "0.5.0"));
        assert!(is_newer("0.4.0", "v0.4.1"));
        assert!(is_newer("1.2.9", "1.2.10"));
        assert!(!is_newer("0.5.0", "0.5.0"));
        assert!(!is_newer("0.5.0", "0.4.9"));
        assert!(!is_newer("1.2.3", "1.2"));
        assert!(is_newer("1.2", "1.2.0.1"));
        assert_eq!(normalize_version("  v1.2.3-rc1 "), "1.2.3-rc1");
    }

    #[test]
    fn parse_release_prefers_gpui_exe_then_zip() {
        let v = json!({
            "tag_name": "v0.5.0",
            "body": "更新说明",
            "assets": [
                {"name": "source.tar.gz", "browser_download_url": "https://x/a.tar.gz", "size": 1},
                {"name": "app.zip", "browser_download_url": "https://x/app.zip", "size": 10},
                {"name": "mihome-gpui.exe", "browser_download_url": "https://x/g.exe", "size": 66000000}
            ]
        });
        let r = parse_release(&v).unwrap();
        assert_eq!(r.version, "0.5.0");
        assert_eq!(r.asset_name, "mihome-gpui.exe");
        assert_eq!(r.url, "https://x/g.exe");
        assert_eq!(r.size, 66000000);
        assert!(!r.is_zip);
        assert_eq!(r.notes, "更新说明");

        let v2 = json!({"tag_name": "1.0.0", "assets": [{"name": "win.zip", "browser_download_url": "https://x/w.zip", "size": 5}]});
        let r2 = parse_release(&v2).unwrap();
        assert!(r2.is_zip);
        assert_eq!(r2.asset_name, "win.zip");
    }

    #[test]
    fn parse_release_errors_without_installable_asset() {
        let v = json!({"tag_name": "v1.0.0", "assets": [{"name": "notes.txt", "browser_download_url": "https://x/n.txt"}]});
        assert!(parse_release(&v).is_err());
        assert!(parse_release(&json!({"assets": []})).is_err());
        assert!(parse_release(&json!({"tag_name": "v1"})).is_err());
    }

    #[test]
    fn updater_script_copy_variant_and_installer_variant() {
        let exe = Path::new("C:\\Users\\x\\AppData\\Local\\Programs\\mihome-gpui\\mihome-gpui.exe");
        // 裸 exe 复制变体
        let new = Path::new("C:\\Users\\x\\update\\new.exe");
        let copy = build_updater_script(exe, new, 4242, false);
        assert!(copy.contains("set \"PID=4242\""));
        assert!(copy.contains("tasklist /FI \"PID eq %PID%\""));
        assert!(copy.contains("copy /y \"%NEW%\" \"%EXE%\""));
        assert!(copy.contains("start \"\" \"%EXE%\""));
        assert!(copy.contains("del \"%~f0\""));
        assert!(!copy.contains("/S"));
        // setup 安装变体：静默运行 setup（靠注册表 InstallLocation 就地覆盖，不传 /D），再重启、自删。
        let setup = Path::new("C:\\Users\\x\\update\\setup.exe");
        let inst = build_updater_script(exe, setup, 99, true);
        assert!(inst.contains("set \"PID=99\""));
        assert!(inst.contains("\"%NEW%\" /S"));
        assert!(!inst.contains("/D="));
        assert!(inst.contains("del \"%NEW%\""));
        assert!(inst.contains("start \"\" \"%EXE%\""));
        assert!(!inst.contains("copy /y \"%NEW%\" \"%EXE%\""));
    }

    #[test]
    fn sha256_parse_and_throttle() {
        assert_eq!(
            parse_sha256_text("ABCD0123abcd0123abcd0123abcd0123abcd0123abcd0123abcd0123abcd0123  mihome-gpui-setup.exe").as_deref(),
            Some("abcd0123abcd0123abcd0123abcd0123abcd0123abcd0123abcd0123abcd0123")
        );
        assert_eq!(parse_sha256_text("not-a-hash file").as_deref(), None);
        assert_eq!(parse_sha256_text("").as_deref(), None);
        // 纯 hex 也接受
        let h = "a".repeat(64);
        assert_eq!(parse_sha256_text(&h).as_deref(), Some(h.as_str()));
        // 节流：从未检查 / 超过间隔才自动检查
        assert!(should_auto_check(0, 1000, 100));
        assert!(should_auto_check(100, 1000, 100));
        assert!(!should_auto_check(950, 1000, 100));
    }

    #[test]
    fn parse_release_finds_setup_sha256_sidecar() {
        let v = json!({
            "tag_name": "v0.6.0",
            "assets": [
                {"name": "mihome-gpui-setup-0.6.0.exe", "browser_download_url": "https://x/setup.exe", "size": 17000000},
                {"name": "mihome-gpui-setup-0.6.0.exe.sha256", "browser_download_url": "https://x/setup.exe.sha256", "size": 100}
            ]
        });
        let r = parse_release(&v).unwrap();
        assert!(r.is_installer);
        assert_eq!(r.sha256_url.as_deref(), Some("https://x/setup.exe.sha256"));
    }

    #[test]
    fn parse_release_prefers_setup_installer_over_plain_exe() {
        let v = json!({
            "tag_name": "v0.6.0",
            "assets": [
                {"name": "mihome-gpui.exe", "browser_download_url": "https://x/plain.exe", "size": 35000000},
                {"name": "mihome-gpui-setup-0.6.0.exe", "browser_download_url": "https://x/setup.exe", "size": 17000000}
            ]
        });
        let r = parse_release(&v).unwrap();
        assert_eq!(r.asset_name, "mihome-gpui-setup-0.6.0.exe");
        assert!(r.is_installer);
        assert!(!r.is_zip);
    }

    /// 起一个只回一次固定 HTTP 响应的本地 mock，返回 base（http://127.0.0.1:port）。
    fn spawn_once(body: String, content_type: &'static str) -> (String, std::thread::JoinHandle<()>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf); // 读掉请求头（不校验）
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
            let _ = stream.flush();
        });
        (format!("http://{addr}"), handle)
    }

    #[tokio::test]
    async fn fetch_release_at_parses_mock_github_response() {
        let payload = json!({
            "tag_name": "v0.9.0",
            "body": "修复下拉框 + 自动更新",
            "assets": [
                {"name": "mihome-gpui.exe", "browser_download_url": "https://objects.example/g.exe", "size": 66000000}
            ]
        })
        .to_string();
        let (base, h) = spawn_once(payload, "application/json");
        let client = reqwest::Client::new();
        let r = fetch_release_at(&client, &base).await.unwrap();
        assert_eq!(r.version, "0.9.0");
        assert_eq!(r.asset_name, "mihome-gpui.exe");
        assert_eq!(r.url, "https://objects.example/g.exe");
        assert!(is_newer("0.4.0", &r.version));
        h.join().unwrap();
    }

    #[tokio::test]
    async fn download_rejects_non_https_and_missing_host() {
        let client = reqwest::Client::new();
        // 非 https 直接拒绝（不发起连接）。
        let dest = std::env::temp_dir().join("mihome-nonexistent-target.exe");
        let e = download_with_progress(&client, "http://127.0.0.1:1/x.exe", &dest, 1024, |_, _| {})
            .await
            .unwrap_err();
        assert!(e.contains("https"), "应拒绝非 https：{e}");
    }
}
