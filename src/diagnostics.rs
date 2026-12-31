//! 一键提 Issue 的本地诊断包：生成纯文本 / JSON / 已下载插件文件组成的 ZIP（STORE 无压缩，
//! 不依赖额外 zip crate），供用户拖入 GitHub Issue 附件区。
//!
//! 只打包调用方明确传入的内容；不读取账号会话、Cookie、AI Key、设备 DID / 局域网 IP / 真实读数。

use flate2::Crc;
use std::path::{Path, PathBuf};

/// 单个归档条目：归档内相对路径（使用 `/`） + 字节内容。
pub type ZipEntry = (String, Vec<u8>);

fn safe_arc_name(name: &str) -> Result<String, String> {
    let normalized = name.replace('\\', "/");
    let trimmed = normalized.trim_start_matches('/');
    if trimmed.is_empty() {
        return Err("归档条目名称不能为空".into());
    }
    if trimmed.split('/').any(|seg| seg.is_empty() || seg == "." || seg == "..") {
        return Err(format!("归档条目名称不安全：{name}"));
    }
    if trimmed.chars().any(|c| c == '\0' || c == ':') {
        return Err(format!("归档条目名称包含非法字符：{name}"));
    }
    Ok(trimmed.to_string())
}

/// 生成 STORE（method 0）ZIP。文件名 UTF-8（通用标志位 0x0800），带真实 CRC32 与大小。
pub fn build_stored_zip(entries: &[ZipEntry]) -> Result<Vec<u8>, String> {
    if entries.is_empty() {
        return Err("诊断包没有可写入的内容".into());
    }
    if entries.len() > u16::MAX as usize {
        return Err("诊断包条目过多".into());
    }
    let mut out: Vec<u8> = Vec::new();
    let mut central: Vec<u8> = Vec::new();
    // DOS date: 2026-12-30; time 00:00:00（固定值便于可复现）
    let dos_date: u16 = ((2026 - 1980) << 9) | (12 << 5) | 30;
    let dos_time: u16 = 0;
    for (raw_name, data) in entries {
        let name = safe_arc_name(raw_name)?;
        let name_bytes = name.as_bytes();
        if name_bytes.len() > u16::MAX as usize {
            return Err("归档条目名称过长".into());
        }
        let size = u32::try_from(data.len()).map_err(|_| "单个附件过大".to_string())?;
        let offset = u32::try_from(out.len()).map_err(|_| "诊断包总大小超过 4 GB".to_string())?;
        let mut crc = Crc::new();
        crc.update(data);
        let crc = crc.sum();
        const FLAGS: u16 = 0x0800; // UTF-8 文件名
        const METHOD: u16 = 0; // stored

        // local file header (30 bytes + name)
        out.extend_from_slice(&[0x50, 0x4b, 0x03, 0x04]);
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&FLAGS.to_le_bytes());
        out.extend_from_slice(&METHOD.to_le_bytes());
        out.extend_from_slice(&dos_time.to_le_bytes());
        out.extend_from_slice(&dos_date.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        // central directory header (46 bytes + name)
        central.extend_from_slice(&[0x50, 0x4b, 0x01, 0x02]);
        central.extend_from_slice(&20u16.to_le_bytes()); // version made by
        central.extend_from_slice(&20u16.to_le_bytes()); // version needed
        central.extend_from_slice(&FLAGS.to_le_bytes());
        central.extend_from_slice(&METHOD.to_le_bytes());
        central.extend_from_slice(&dos_time.to_le_bytes());
        central.extend_from_slice(&dos_date.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // extra
        central.extend_from_slice(&0u16.to_le_bytes()); // comment
        central.extend_from_slice(&0u16.to_le_bytes()); // disk
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
    }
    let cd_offset = u32::try_from(out.len()).map_err(|_| "诊断包总大小超过 4 GB".to_string())?;
    let cd_size = u32::try_from(central.len()).map_err(|_| "诊断包目录过大".to_string())?;
    out.extend_from_slice(&central);
    // end of central directory
    out.extend_from_slice(&[0x50, 0x4b, 0x05, 0x06]);
    out.extend_from_slice(&0u16.to_le_bytes()); // disk
    out.extend_from_slice(&0u16.to_le_bytes()); // cd start disk
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // comment len
    Ok(out)
}

/// 把诊断文件写到 `<reports_root>/<safe_name>-<timestamp>/`，并生成 `issue-diagnostics.zip`。
/// 返回 ZIP 路径；同时保留解压后的同内容文件，方便用户直接查看或只拖 zip。
pub fn export_issue_bundle(
    reports_root: &Path,
    name: &str,
    timestamp_ms: i64,
    entries: &[ZipEntry],
) -> Result<PathBuf, String> {
    let clean: String = name
        .trim()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' })
        .take(80)
        .collect();
    let clean = if clean.is_empty() { "device".to_string() } else { clean };
    let dir = reports_root.join(format!("{clean}-{timestamp_ms}"));
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建诊断包目录失败：{e}"))?;
    // 先校验所有归档名称，再写散文件。
    for (name, _) in entries {
        safe_arc_name(name)?;
    }
    for (name, data) in entries {
        let safe = safe_arc_name(name)?;
        let dst = dir.join(safe);
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("创建诊断包子目录失败：{e}"))?;
        }
        std::fs::write(&dst, data).map_err(|e| format!("写入诊断文件 {name} 失败：{e}"))?;
    }
    let zip_bytes = build_stored_zip(entries)?;
    let zip_path = dir.join("issue-diagnostics.zip");
    std::fs::write(&zip_path, zip_bytes).map_err(|e| format!("写入诊断 ZIP 失败：{e}"))?;
    Ok(zip_path)
}

/// 诊断包文件名片段：保留 ASCII 字母数字和 `.-_`，避免路径穿越。
pub fn safe_attachment_name(raw: &str) -> String {
    let s: String = raw
        .trim()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' })
        .take(80)
        .collect();
    if s.is_empty() { "device".into() } else { s }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_zip_roundtrips_text_and_binary_with_valid_crc() {
        let entries = vec![
            ("issue.md".to_string(), "# 标题\n内容 🧪".as_bytes().to_vec()),
            ("plugin/main.bundle".to_string(), vec![0u8, 1, 2, 255, 10, 13]),
            ("empty.txt".to_string(), Vec::new()),
        ];
        let zip = build_stored_zip(&entries).unwrap();
        assert_eq!(&zip[..4], &[0x50, 0x4b, 0x03, 0x04]);
        // 用已有 ZIP 解包器（STORE）验证中央目录、名称、内容与 CRC 能被标准读取流程接受。
        let got = crate::plugin::extract_zip_entries(&zip, |_| true).unwrap();
        assert_eq!(got.len(), 3);
        assert_eq!(got[0].0, "issue.md");
        assert_eq!(got[0].1, entries[0].1);
        assert_eq!(got[1].0, "plugin/main.bundle");
        assert_eq!(got[1].1, entries[1].1);
        assert_eq!(got[2].0, "empty.txt");
        assert!(got[2].1.is_empty());
        // 标准工具（Python zipfile）也读取成功由外部验证；这里校验本地/中央 CRC 字段一致。
        let local_crc = u32::from_le_bytes([zip[14], zip[15], zip[16], zip[17]]);
        let mut crc = Crc::new();
        crc.update(&entries[0].1);
        assert_eq!(local_crc, crc.sum());
    }

    #[test]
    fn rejects_unsafe_entry_names_and_invalid_input() {
        assert!(build_stored_zip(&[]).is_err());
        assert!(build_stored_zip(&[("../evil".into(), b"x".to_vec())]).is_err());
        assert!(build_stored_zip(&[("a//b".into(), b"x".to_vec())]).is_err());
        assert!(build_stored_zip(&[("C:/Windows/a".into(), b"x".to_vec())]).is_err());
        assert!(build_stored_zip(&[("".into(), b"x".to_vec())]).is_err());
        assert_eq!(safe_attachment_name("../\u{4e2d}.."), "..__..");
        assert_eq!(safe_attachment_name("  "), "device");
    }

    #[test]
    fn export_writes_extracted_files_and_zip_bundle() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tmp")
            .join(format!("issue-bundle-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let entries = vec![
            ("issue.md".to_string(), b"hello issue\n".to_vec()),
            ("profile.json".to_string(), b"{\"title\":\"test\"}\n".to_vec()),
            ("plugin/project.json".to_string(), b"{\"version\":\"1\"}\n".to_vec()),
        ];
        let zip = export_issue_bundle(&root, "zhimi.airpurifier.mb3", 1234567890, &entries).unwrap();
        assert!(zip.is_file());
        assert_eq!(zip.file_name().unwrap().to_string_lossy(), "issue-diagnostics.zip");
        let dir = zip.parent().unwrap();
        assert_eq!(std::fs::read(dir.join("issue.md")).unwrap(), entries[0].1);
        assert_eq!(std::fs::read(dir.join("plugin/project.json")).unwrap(), entries[2].1);
        let zip_bytes = std::fs::read(&zip).unwrap();
        let got = crate::plugin::extract_zip_entries(&zip_bytes, |_| true).unwrap();
        assert_eq!(got.len(), 3);
        let _ = std::fs::remove_dir_all(&root);
    }
}
