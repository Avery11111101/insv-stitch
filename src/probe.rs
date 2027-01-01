//! 透過 `ffprobe` 驗證輸出檔與 360° 空間媒體中繼資料（Spherical Metadata）。

use crate::encoding::decode_output;
use std::path::Path;
use std::process::Command;

/// `ffprobe` 檢查結果摘要。
#[derive(Debug, Clone)]
pub struct ProbeReport {
    pub has_spherical_metadata: bool,
    pub duration_secs: Option<f64>,
    pub raw_summary: String,
}

/// 檢查 `ffprobe` 是否可用，並回傳版本第一行。
pub fn check_ffprobe_available(ffprobe_bin: &str) -> Result<String, String> {
    let output = Command::new(ffprobe_bin)
        .arg("-version")
        .output()
        .map_err(|e| format!("找不到 {ffprobe_bin}：{e}"))?;
    if !output.status.success() {
        return Err(format!("{ffprobe_bin} 回傳非零結束碼"));
    }
    let text = decode_output(&output.stdout);
    Ok(text.lines().next().unwrap_or("ffprobe OK").to_string())
}

/// 對已產出的 360 MP4/JPG 執行基本結構與球面空間媒體標籤檢測。
pub fn verify_output_media(ffprobe_bin: &str, media_path: &Path) -> Result<ProbeReport, String> {
    let output = Command::new(ffprobe_bin)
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
