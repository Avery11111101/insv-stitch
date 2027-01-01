//! 空間媒體（YouTube 360° / Photo Sphere）與相機中繼資料補寫模組。
//!
//! - 影片（`.mp4`）：使用 Apache 2.0 授權之 `google/spatial-media` 注入球面標籤（僅 Spherical，不含 Stereo 3D / Apple VR），
//!   並透過 `ExifTool` 保留原始建立時間與可用相機資訊。
//! - 照片（`.jpg`）：透過 `ExifTool` 完整複製原始 `.insp` 的相機型號、光圈、快門、ISO、建立時間與 GPS，
//!   並寫入 `XMP-GPano` 等距柱狀全景標籤。

use crate::config::AppConfig;
use crate::encoding::decode_output;
use crate::probe::resolve_tool_path;
use crate::process_util::command_no_window;
use std::fs;
use std::path::{Path, PathBuf};

/// 檢查 `ExifTool` 是否可用並回傳版本字串。
pub fn check_exiftool_available(exiftool_bin: &str) -> Result<String, String> {
    let resolved = resolve_tool_path(exiftool_bin);
    let output = command_no_window(&resolved)
        .arg("-ver")
        .output()
        .map_err(|e| format!("找不到 {exiftool_bin}（已嘗試自動搜尋）：{e}"))?;
    if !output.status.success() {
        return Err(format!("{} 回傳非零結束碼", resolved.display()));
    }
    let ver = decode_output(&output.stdout).trim().to_string();
    Ok(format!("ExifTool {ver} ({})", resolved.display()))
}

/// 尋找 `google/spatial-media` 執行入口（支援目錄或 `__main__.py` 路徑）。
pub fn resolve_spatial_media_script(configured: Option<&Path>) -> Option<PathBuf> {
    if let Some(p) = configured {
        if p.is_file() {
            return Some(p.to_path_buf());
        }
        let nested = p.join("spatialmedia").join("__main__.py");
        if nested.is_file() {
            return Some(nested);
        }
        let direct = p.join("__main__.py");
        if direct.is_file() {
            return Some(direct);
        }
    }

    let local_candidates = [
        PathBuf::from("tools/spatial-media/spatialmedia/__main__.py"),
        PathBuf::from("spatial-media/spatialmedia/__main__.py"),
    ];
    local_candidates.into_iter().find(|p| p.is_file())
}

/// 為全景 `.jpg` 複製原始 `.insp` 的 EXIF 相機資訊並寫入 GPano 360° 全景標籤。
pub fn sync_photo_metadata(
    exiftool_bin: &str,
    source_insp: &Path,
    output_jpg: &Path,
    pano_size: Option<(u32, u32)>,
) -> Result<(), String> {
    let exiftool = resolve_tool_path(exiftool_bin);
    let mut cmd = command_no_window(&exiftool);
    cmd.args(["-overwrite_original", "-TagsFromFile"])
        .arg(source_insp)
        .args([
            "-EXIF:Make",
            "-EXIF:Model",
            "-EXIF:FNumber",
            "-EXIF:ApertureValue",
            "-EXIF:ExposureTime",
            "-EXIF:ISO",
            "-EXIF:FocalLength",
            "-EXIF:CreateDate",
            "-EXIF:DateTimeOriginal",
            "-EXIF:ModifyDate",
            "-EXIF:GPS*",
            "-XMP-GPano:UsePanoramaViewer=True",
            "-XMP-GPano:ProjectionType=equirectangular",
            "-XMP-GPano:CroppedAreaLeftPixels=0",
            "-XMP-GPano:CroppedAreaTopPixels=0",
        ]);

    if let Some((w, h)) = pano_size {
        cmd.arg(format!("-XMP-GPano:FullPanoWidthPixels={w}"))
            .arg(format!("-XMP-GPano:FullPanoHeightPixels={h}"))
            .arg(format!("-XMP-GPano:CroppedAreaImageWidthPixels={w}"))
            .arg(format!("-XMP-GPano:CroppedAreaImageHeightPixels={h}"));
    }

    cmd.arg(output_jpg);

    let output = cmd
        .output()
        .map_err(|e| format!("啟動 ExifTool 失敗：{e}"))?;
    if !output.status.success() {
        let stderr = decode_output(&output.stderr);
        return Err(format!("ExifTool 寫入照片中繼資料失敗：{stderr}"));
    }
    Ok(())
}

/// 從 `.insv` Insta360 trailer 萃取出來的相機資訊。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrailerCameraInfo {
    pub make: Option<String>,
    pub model: Option<String>,
    pub firmware: Option<String>,
}

/// 透過 `ExifTool -ee` 解析 `.insv` 的 Insta360 trailer 相機資訊（不擷取序號以保護隱私）。
pub fn read_insv_trailer_info(exiftool_bin: &str, source_insv: &Path) -> Option<TrailerCameraInfo> {
    let exiftool = resolve_tool_path(exiftool_bin);
    let output = command_no_window(&exiftool)
        .args(["-ee", "-j", "-Model", "-Firmware"])
        .arg(source_insv)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let raw = decode_output(&output.stdout);
    let items: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let first = items.as_array()?.first()?;
    let model = first
        .get("Model")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);
    let firmware = first
        .get("Firmware")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);
    let make = model
        .as_deref()
        .filter(|m| m.to_ascii_lowercase().contains("insta360"))
        .map(|_| "Arashi Vision".to_string());

    if make.is_none() && model.is_none() && firmware.is_none() {
        return None;
    }
    Some(TrailerCameraInfo {
        make,
        model,
        firmware,
    })
}

/// 為全景 `.mp4` 從原始 `.insv` 複製建立時間與 Insta360 trailer 相機標籤（須在 spatial-media 注入前執行）。
pub fn sync_video_camera_metadata(
    exiftool_bin: &str,
    source_insv: &Path,
    output_mp4: &Path,
) -> Result<(), String> {
    let exiftool = resolve_tool_path(exiftool_bin);
    let trailer = read_insv_trailer_info(exiftool_bin, source_insv);

    let mut cmd = command_no_window(&exiftool);
    cmd.args(["-overwrite_original", "-TagsFromFile"])
        .arg(source_insv)
        .args([
            "-QuickTime:CreateDate",
            "-QuickTime:ModifyDate",
            "-QuickTime:TrackCreateDate",
            "-QuickTime:TrackModifyDate",
            "-QuickTime:MediaCreateDate",
            "-QuickTime:MediaModifyDate",
            "-EXIF:GPS*",
        ]);

    if let Some(ref info) = trailer {
        if let Some(ref make) = info.make {
            cmd.arg(format!("-Keys:Make={make}"));
        }
        if let Some(ref model) = info.model {
            cmd.arg(format!("-Keys:Model={model}"));
        }
        if let Some(ref fw) = info.firmware {
            cmd.arg(format!("-Keys:Software={fw}"));
        }
    }

    cmd.arg(output_mp4);

    let output = cmd
        .output()
        .map_err(|e| format!("啟動 ExifTool 失敗：{e}"))?;

    if !output.status.success() {
        let stderr = decode_output(&output.stderr);
        return Err(format!("ExifTool 寫入影片中繼資料失敗：{stderr}"));
    }
    Ok(())
}

/// 使用 `google/spatial-media` 為 `.mp4` 注入 YouTube 360° 球面標籤（僅 Spherical）。
pub fn inject_video_spatial_media(config: &AppConfig, mp4_path: &Path) -> Result<String, String> {
    let Some(parent) = mp4_path.parent() else {
        return Err("無法取得輸出影片父目錄".to_string());
    };
    let tmp_injected = parent.join("output_spatial.mp4");

    let script = resolve_spatial_media_script(config.spatial_media_path.as_deref());
    let python_bin = resolve_tool_path("python");
    let mut cmd = command_no_window(&python_bin);
    let source_label = if let Some(ref script_path) = script {
        if let Some(pkg_root) = script_path.parent().and_then(|p| p.parent()) {
            let abs_root = fs::canonicalize(pkg_root).unwrap_or_else(|_| pkg_root.to_path_buf());
            cmd.current_dir(abs_root);
            cmd.args(["-m", "spatialmedia"]);
        } else {
            let abs_script = fs::canonicalize(script_path).unwrap_or_else(|_| script_path.clone());
            cmd.arg(abs_script);
        }
        script_path.display().to_string()
    } else {
        cmd.args(["-m", "spatialmedia"]);
        "python -m spatialmedia".to_string()
    };

    cmd.arg("-i").arg(mp4_path).arg(&tmp_injected);

    let output = cmd
        .output()
        .map_err(|e| format!("啟動 python 執行 spatial-media 失敗：{e}"))?;

    if !output.status.success() {
        let stderr = decode_output(&output.stderr);
        let stdout = decode_output(&output.stdout);
        return Err(format!(
            "spatial-media 注入失敗（{source_label}）：{stdout}{stderr}"
        ));
    }

    if !tmp_injected.exists() || fs::metadata(&tmp_injected).map(|m| m.len()).unwrap_or(0) == 0 {
        return Err("spatial-media 未產出有效的輸出檔案".to_string());
    }

    fs::rename(&tmp_injected, mp4_path)
        .map_err(|e| format!("覆寫注入後 MP4 失敗：{e}"))?;

    Ok(format!("已透過 {source_label} 注入 360° 球面標籤（僅 Spherical）"))
}

/// 解析 `"11904x5952"` 類型的解析度字串。
pub fn parse_size_pair(size: &str) -> Option<(u32, u32)> {
    let mut parts = size.trim().split('x');
    let w = parts.next()?.parse::<u32>().ok()?;
    let h = parts.next()?.parse::<u32>().ok()?;
    if w > 0 && h > 0 {
        Some((w, h))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_size_pair_correctly() {
        assert_eq!(parse_size_pair("11904x5952"), Some((11904, 5952)));
        assert_eq!(parse_size_pair("5760x2880"), Some((5760, 2880)));
        assert_eq!(parse_size_pair("invalid"), None);
    }
}
