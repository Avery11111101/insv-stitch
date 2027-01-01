//! 透過 `ffprobe` 驗證輸出檔與 360° 空間媒體中繼資料（Spherical Metadata）。

use crate::encoding::decode_output;
use std::path::{Path, PathBuf};
use std::process::Command;

/// `ffprobe` 檢查結果摘要。
#[derive(Debug, Clone)]
pub struct ProbeReport {
    pub has_spherical_metadata: bool,
    pub duration_secs: Option<f64>,
    pub raw_summary: String,
}

/// 檢查 `ffprobe` 是否可用，並回傳版本第一行（支援自動探測 `PATH` 與 WinGet 目錄）。
pub fn check_ffprobe_available(ffprobe_bin: &str) -> Result<String, String> {
    let resolved = resolve_tool_path(ffprobe_bin);
    let output = Command::new(&resolved)
        .arg("-version")
        .output()
        .map_err(|e| format!("找不到 {ffprobe_bin}（已嘗試自動搜尋）：{e}"))?;
    if !output.status.success() {
        return Err(format!("{} 回傳非零結束碼", resolved.display()));
    }
    let text = decode_output(&output.stdout);
    Ok(text.lines().next().unwrap_or("ffprobe OK").to_string())
}

/// 自動解析執行檔路徑：
/// 1. 直接使用設定值（若已是完整路徑且存在，或可在目前 `PATH` 執行）。
/// 2. Windows 下透過 `where.exe` 與常見 WinGet FFmpeg 安裝目錄自動探測。
pub fn resolve_tool_path(configured: &str) -> PathBuf {
    let as_path = PathBuf::from(configured);
    if as_path.exists() {
        return as_path;
    }

    #[cfg(windows)]
    {
        if let Some(found) = find_via_where(configured) {
            return found;
        }
        if let Some(found) = find_in_winget(configured) {
            return found;
        }
    }

    as_path
}

#[cfg(windows)]
fn find_via_where(bin_name: &str) -> Option<PathBuf> {
    let output = Command::new("where.exe").arg(bin_name).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = decode_output(&output.stdout);
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && Path::new(line).exists())
        .map(PathBuf::from)
}

#[cfg(windows)]
fn find_in_winget(bin_name: &str) -> Option<PathBuf> {
    let exe_name = if bin_name.to_ascii_lowercase().ends_with(".exe") {
        bin_name.to_string()
    } else {
        format!("{bin_name}.exe")
    };
    let local_app_data = std::env::var("LOCALAPPDATA").ok()?;
    let winget_dir = PathBuf::from(local_app_data).join("Microsoft").join("WinGet");

    let link_candidate = winget_dir.join("Links").join(&exe_name);
    if link_candidate.exists() {
        return Some(link_candidate);
    }

    let packages_dir = winget_dir.join("Packages");
    let entries = std::fs::read_dir(packages_dir).ok()?;
    for entry in entries.flatten() {
        let pkg_path = entry.path();
        let pkg_name = pkg_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !pkg_name.contains("ffmpeg") {
            continue;
        }
        if let Ok(sub_entries) = std::fs::read_dir(&pkg_path) {
            for sub in sub_entries.flatten() {
                let candidate = sub.path().join("bin").join(&exe_name);
                if candidate.exists() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

/// 對已產出的 360 MP4/JPG 執行基本結構與球面空間媒體標籤檢測。
pub fn verify_output_media(ffprobe_bin: &str, media_path: &Path) -> Result<ProbeReport, String> {
    let resolved = resolve_tool_path(ffprobe_bin);
    let output = Command::new(&resolved)
        .args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
        ])
        .arg(media_path)
        .output()
        .map_err(|e| format!("執行 ffprobe 失敗：{e}"))?;

    if !output.status.success() {
        let stderr = decode_output(&output.stderr);
        return Err(format!("ffprobe 驗證失敗：{stderr}"));
    }

    let raw = decode_output(&output.stdout);
    let lower = raw.to_ascii_lowercase();
    let has_spherical = lower.contains("equirectangular")
        || lower.contains("spherical")
        || lower.contains("projection");

    let duration_secs = serde_json::from_str::<serde_json::Value>(&raw)
        .ok()
        .and_then(|v| {
            v.get("format")?
                .get("duration")?
                .as_str()?
                .parse::<f64>()
                .ok()
        });

    Ok(ProbeReport {
        has_spherical_metadata: has_spherical,
        duration_secs,
        raw_summary: if has_spherical {
            "已偵測到 360° 球面空間媒體資訊".to_string()
        } else {
            "未偵測到球面標籤（建議後續補寫 Google Spatial Media Metadata，僅勾 Spherical）".to_string()
        },
    })
}
