//! 透過 `ffprobe` 驗證輸出檔與 360° 空間媒體中繼資料（Spherical Metadata）。

use crate::encoding::decode_output;
use crate::exif_reader::read_jpeg_exif;
use crate::process_util::command_no_window;
use std::path::{Path, PathBuf};

/// 來源素材之規格探測結果（用於自動對齊原畫質輸出與 HDR / 10-bit / 音軌判斷）。
#[derive(Debug, Clone, Default)]
pub struct SourceMediaInfo {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub equirectangular_size: Option<String>,
    pub duration_secs: Option<f64>,
    pub creation_time: Option<String>,
    pub codec_name: Option<String>,
    pub fps: Option<f64>,
    pub r_frame_rate_raw: Option<String>,
    pub avg_fps: Option<f64>,
    pub video_timescale: Option<u32>,
    pub has_b_frames: Option<i32>,
    pub video_duration_secs: Option<f64>,
    pub audio_duration_secs: Option<f64>,
    pub pix_fmt: Option<String>,
    pub color_space: Option<String>,
    pub color_transfer: Option<String>,
    pub color_primaries: Option<String>,
    pub color_range: Option<String>,
    pub sample_aspect_ratio: Option<String>,
    pub has_audio: bool,
    pub audio_codec: Option<String>,
    pub audio_sample_rate: Option<u32>,
    pub audio_channels: Option<u32>,
    pub camera_make: Option<String>,
    pub camera_model: Option<String>,
    pub camera_software: Option<String>,
    pub exposure_time: Option<String>,
    pub f_number: Option<String>,
    pub iso: Option<u32>,
    pub focal_length: Option<String>,
}

impl SourceMediaInfo {
    /// 判斷是否為 10-bit 像素格式（如 `yuv420p10le`、`p010le`）。
    pub fn is_10bit(&self) -> bool {
        self.pix_fmt
            .as_deref()
            .map(|p| {
                let lower = p.to_ascii_lowercase();
                lower.contains("10le") || lower.contains("10be") || lower.contains("p010")
            })
            .unwrap_or(false)
    }

    /// 判斷是否具備 HDR 色彩轉移特性（HLG `arib-std-b67` 或 PQ `smpte2084`）。
    pub fn is_hdr(&self) -> bool {
        self.color_transfer
            .as_deref()
            .map(|t| {
                let lower = t.to_ascii_lowercase();
                lower.contains("arib-std-b67") || lower.contains("smpte2084")
            })
            .unwrap_or(false)
    }

    /// 判斷是否為可變幀率（VFR：`r_frame_rate` 與 `avg_frame_rate` 差異顯著）。
    pub fn is_vfr(&self) -> bool {
        match (self.fps, self.avg_fps) {
            (Some(r), Some(a)) if r > 0.0 && a > 0.0 => (r - a).abs() > 0.5,
            _ => false,
        }
    }

    /// 判斷是否具有非 1:1 的像素長寬比（SAR），若不一致容易造成 concat 畫面變形。
    pub fn has_non_square_sar(&self) -> bool {
        match self.sample_aspect_ratio.as_deref() {
            None | Some("") | Some("1:1") | Some("0:1") | Some("N/A") => false,
            _ => true,
        }
    }

    /// 判斷是否為 BT.2020 廣色域原色。
    pub fn is_bt2020_primaries(&self) -> bool {
        self.color_primaries
            .as_deref()
            .map(|p| p.to_ascii_lowercase().contains("bt2020"))
            .unwrap_or(false)
    }

    /// 判斷是否為 Full Range (`pc`) 色彩範圍。
    pub fn is_full_range(&self) -> bool {
        self.color_range
            .as_deref()
            .map(|r| r.eq_ignore_ascii_case("pc") || r.eq_ignore_ascii_case("jpeg"))
            .unwrap_or(false)
    }

    /// 產出簡潔色彩摘要（例如 `8-bit SDR (bt709)`、`10-bit HDR (bt2020 / arib-std-b67)`）。
    pub fn color_summary(&self) -> Option<String> {
        let bits = if self.is_10bit() { "10-bit" } else { "8-bit" };
        let dynamic = if self.is_hdr() { "HDR" } else { "SDR" };
        let cs = self.color_space.as_deref().unwrap_or("unknown");
        let tr = self.color_transfer.as_deref();
        if self.pix_fmt.is_none() && self.color_space.is_none() && tr.is_none() {
            return None;
        }
        match tr {
            Some(t) if t != cs => Some(format!("{bits} {dynamic} ({cs} / {t})")),
            _ => Some(format!("{bits} {dynamic} ({cs})")),
        }
    }
}

/// 解析 `ffprobe` 的幀率分數（例如 `"30000/1001"` 或 `"30/1"`）。
pub fn parse_r_frame_rate(raw: &str) -> Option<f64> {
    let trimmed = raw.trim();
    if let Some((num_s, den_s)) = trimmed.split_once('/') {
        let num = num_s.parse::<f64>().ok()?;
        let den = den_s.parse::<f64>().ok()?;
        if num > 0.0 && den > 0.0 {
            return Some(num / den);
        }
        return None;
    }
    trimmed.parse::<f64>().ok().filter(|v| *v > 0.0)
}

/// 解析 `ffprobe` 串流的 `time_base` 分母（例如 `"1/30000"` → `Some(30000)`）。
pub fn parse_time_base_denominator(raw: &str) -> Option<u32> {
    let trimmed = raw.trim();
    let (num_s, den_s) = trimmed.split_once('/')?;
    let num = num_s.parse::<u32>().ok()?;
    let den = den_s.parse::<u32>().ok()?;
    if num == 1 && den > 0 {
        Some(den)
    } else {
        None
    }
}

/// 依原始素材寬高換算 2:1 等距柱狀（equirectangular）輸出尺寸。
/// - 單鏡頭魚眼軌（例如 `.insv` 雙軌各 `2880x2880`）：`width * 2` x `height` = `5760x2880`。
/// - 已是 2:1 全景（例如 `.insp` `11904x5952`）：維持原尺寸。
pub fn compute_equirectangular_size(width: u32, height: u32) -> Option<String> {
    if width == 0 || height == 0 {
        return None;
    }
    if width >= height.saturating_mul(2) {
        Some(format!("{width}x{height}"))
    } else if width == height {
        Some(format!("{}x{}", width.saturating_mul(2), height))
    } else {
        let target_w = height.saturating_mul(2);
        Some(format!("{target_w}x{height}"))
    }
}

/// 透過 `ffprobe` 探測原始 `.insv` / `.insp` 的解析度、時長與建立時間。
pub fn probe_source_media(ffprobe_bin: &str, source: &Path) -> Result<SourceMediaInfo, String> {
    let resolved = resolve_tool_path(ffprobe_bin);
    let output = command_no_window(&resolved)
        .args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
        ])
        .arg(source)
        .output()
        .map_err(|e| format!("探測來源素材失敗：{e}"))?;

    if !output.status.success() {
        let stderr = decode_output(&output.stderr);
        return Err(format!("ffprobe 讀取來源失敗：{stderr}"));
    }

    let raw = decode_output(&output.stdout);
    let val: serde_json::Value =
        serde_json::from_str(&raw).map_err(|e| format!("解析 ffprobe JSON 失敗：{e}"))?;

    let mut width = None;
    let mut height = None;
    let mut codec_name = None;
    let mut fps = None;
    let mut r_frame_rate_raw = None;
    let mut avg_fps = None;
    let mut video_timescale = None;
    let mut has_b_frames = None;
    let mut video_duration_secs = None;
    let mut audio_duration_secs = None;
    let mut pix_fmt = None;
    let mut color_space = None;
    let mut color_transfer = None;
    let mut color_primaries = None;
    let mut color_range = None;
    let mut sample_aspect_ratio = None;
    let mut has_audio = false;
    let mut audio_codec = None;
    let mut audio_sample_rate = None;
    let mut audio_channels = None;
    if let Some(streams) = val.get("streams").and_then(|s| s.as_array()) {
        for st in streams {
            let kind = st.get("codec_type").and_then(|c| c.as_str());
            if kind == Some("video") && width.is_none() {
                width = st.get("width").and_then(|w| w.as_u64()).map(|n| n as u32);
                height = st.get("height").and_then(|h| h.as_u64()).map(|n| n as u32);
                codec_name = st.get("codec_name").and_then(|v| v.as_str()).map(String::from);
                r_frame_rate_raw = st
                    .get("r_frame_rate")
                    .and_then(|v| v.as_str())
                    .filter(|s| parse_r_frame_rate(s).is_some())
                    .map(String::from);
                fps = r_frame_rate_raw.as_deref().and_then(parse_r_frame_rate);
                avg_fps = st
                    .get("avg_frame_rate")
                    .and_then(|v| v.as_str())
                    .and_then(parse_r_frame_rate);
                video_timescale = st
                    .get("time_base")
                    .and_then(|v| v.as_str())
                    .and_then(parse_time_base_denominator);
                has_b_frames = st
                    .get("has_b_frames")
                    .and_then(|v| v.as_i64())
                    .map(|n| n as i32);
                video_duration_secs = st
                    .get("duration")
                    .and_then(|v| v.as_str())
                    .and_then(|s| s.parse::<f64>().ok());
                pix_fmt = st.get("pix_fmt").and_then(|v| v.as_str()).map(String::from);
                color_space = st.get("color_space").and_then(|v| v.as_str()).map(String::from);
                color_transfer = st.get("color_transfer").and_then(|v| v.as_str()).map(String::from);
                color_primaries = st.get("color_primaries").and_then(|v| v.as_str()).map(String::from);
                color_range = st.get("color_range").and_then(|v| v.as_str()).map(String::from);
                sample_aspect_ratio = st
                    .get("sample_aspect_ratio")
                    .and_then(|v| v.as_str())
                    .map(String::from);
            } else if kind == Some("audio") && !has_audio {
                has_audio = true;
                audio_codec = st.get("codec_name").and_then(|v| v.as_str()).map(String::from);
                audio_sample_rate = st
                    .get("sample_rate")
                    .and_then(|v| v.as_str())
                    .and_then(|s| s.parse::<u32>().ok());
                audio_channels = st
                    .get("channels")
                    .and_then(|v| v.as_u64())
                    .map(|n| n as u32);
                audio_duration_secs = st
                    .get("duration")
                    .and_then(|v| v.as_str())
                    .and_then(|s| s.parse::<f64>().ok());
            }
        }
    }

    let equirectangular_size = match (width, height) {
        (Some(w), Some(h)) => compute_equirectangular_size(w, h),
        _ => None,
    };

    let duration_secs = val
        .get("format")
        .and_then(|f| f.get("duration"))
        .and_then(|d| d.as_str())
        .and_then(|s| s.parse::<f64>().ok());

    let format_tags = val
        .get("format")
        .and_then(|f| f.get("tags"))
        .and_then(|t| t.as_object());

    let creation_time = format_tags
        .and_then(|tags| find_tag_ci(tags, &["creation_time"]));
    let mut camera_make = format_tags
        .and_then(|tags| find_tag_ci(tags, &["com.apple.quicktime.make", "make"]));
    let mut camera_model = format_tags
        .and_then(|tags| find_tag_ci(tags, &["com.apple.quicktime.model", "model"]));
    let mut camera_software = format_tags
        .and_then(|tags| find_tag_ci(tags, &["com.apple.quicktime.software", "software"]));
    let mut exposure_time = format_tags
        .and_then(|tags| find_tag_ci(tags, &["exposure_time", "shutter_speed"]));
    let mut f_number = format_tags
        .and_then(|tags| find_tag_ci(tags, &["f_number", "aperture"]));
    let mut iso = format_tags
        .and_then(|tags| find_tag_ci(tags, &["iso", "iso_speed"]))
        .and_then(|s| s.parse::<u32>().ok());
    let mut focal_length = format_tags
        .and_then(|tags| find_tag_ci(tags, &["focal_length"]));

    // 若為 JPEG 照片，使用內建純 Rust EXIF 解析器補齊相機型號、快門、光圈、ISO 與焦距
    if let Some(exif) = read_jpeg_exif(source) {
        if camera_make.is_none() {
            camera_make = exif.make;
        }
        if camera_model.is_none() {
            camera_model = exif.model;
        }
        if camera_software.is_none() {
            camera_software = exif.software;
        }
        if exposure_time.is_none() {
            exposure_time = exif.exposure_time;
        }
        if f_number.is_none() {
            f_number = exif.f_number;
        }
        if iso.is_none() {
            iso = exif.iso;
        }
        if focal_length.is_none() {
            focal_length = exif.focal_length;
        }
    }

    Ok(SourceMediaInfo {
        width,
        height,
        equirectangular_size,
        duration_secs,
        creation_time,
        codec_name,
        fps,
        r_frame_rate_raw,
        avg_fps,
        video_timescale,
        has_b_frames,
        video_duration_secs,
        audio_duration_secs,
        pix_fmt,
        color_space,
        color_transfer,
        color_primaries,
        color_range,
        sample_aspect_ratio,
        has_audio,
        audio_codec,
        audio_sample_rate,
        audio_channels,
        camera_make,
        camera_model,
        camera_software,
        exposure_time,
        f_number,
        iso,
        focal_length,
    })
}

/// 大小寫不敏感搜尋 `ffprobe` `format.tags` 欄位。
fn find_tag_ci(tags: &serde_json::Map<String, serde_json::Value>, keys: &[&str]) -> Option<String> {
    for target in keys {
        for (k, v) in tags {
            if k.eq_ignore_ascii_case(target) {
                if let Some(s) = v.as_str() {
                    let trimmed = s.trim();
                    if !trimmed.is_empty() {
                        return Some(trimmed.to_string());
                    }
                }
            }
        }
    }
    None
}

/// `ffprobe` 檢查結果摘要。
#[derive(Debug, Clone)]
pub struct ProbeReport {
    pub has_spherical_metadata: bool,
    pub duration_secs: Option<f64>,
    pub color_summary: Option<String>,
    pub raw_summary: String,
}

/// 檢查 `ffprobe` 是否可用，並回傳版本第一行（支援自動探測 `PATH` 與 WinGet 目錄）。
pub fn check_ffprobe_available(ffprobe_bin: &str) -> Result<String, String> {
    let resolved = resolve_tool_path(ffprobe_bin);
    let output = command_no_window(&resolved)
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
        if let Some(found) = find_in_local_programs(configured) {
            return found;
        }
    }

    as_path
}

#[cfg(windows)]
fn find_in_local_programs(bin_name: &str) -> Option<PathBuf> {
    let exe_name = if bin_name.to_ascii_lowercase().ends_with(".exe") {
        bin_name.to_string()
    } else {
        format!("{bin_name}.exe")
    };
    let local_app_data = std::env::var("LOCALAPPDATA").ok()?;
    let programs_dir = PathBuf::from(local_app_data).join("Programs");
    let lower_stem = bin_name.to_ascii_lowercase();
    if lower_stem.contains("exiftool") {
        let candidate = programs_dir.join("ExifTool").join("ExifTool.exe");
        if candidate.exists() {
            return Some(candidate);
        }
    }
    let direct = programs_dir.join(&exe_name);
    if direct.exists() {
        return Some(direct);
    }
    None
}

#[cfg(windows)]
fn find_via_where(bin_name: &str) -> Option<PathBuf> {
    let output = command_no_window("where.exe").arg(bin_name).output().ok()?;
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
    let output = command_no_window(&resolved)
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

    let parsed = serde_json::from_str::<serde_json::Value>(&raw).ok();
    let duration_secs = parsed.as_ref().and_then(|v| {
        v.get("format")?
            .get("duration")?
            .as_str()?
            .parse::<f64>()
            .ok()
    });
    let color_summary = parsed.as_ref().and_then(|v| {
        let streams = v.get("streams")?.as_array()?;
        let st = streams
            .iter()
            .find(|s| s.get("codec_type").and_then(|c| c.as_str()) == Some("video"))?;
        let info = SourceMediaInfo {
            pix_fmt: st.get("pix_fmt").and_then(|x| x.as_str()).map(String::from),
            color_space: st.get("color_space").and_then(|x| x.as_str()).map(String::from),
            color_transfer: st.get("color_transfer").and_then(|x| x.as_str()).map(String::from),
            ..Default::default()
        };
        info.color_summary()
    });

    Ok(ProbeReport {
        has_spherical_metadata: has_spherical,
        duration_secs,
        color_summary,
        raw_summary: if has_spherical {
            "已偵測到 360° 球面空間媒體資訊".to_string()
        } else {
            "未偵測到球面標籤（建議後續補寫 Google Spatial Media Metadata，僅勾 Spherical）".to_string()
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_equirectangular_size_for_insv_and_insp() {
        assert_eq!(
            compute_equirectangular_size(2880, 2880),
            Some("5760x2880".to_string())
        );
        assert_eq!(
            compute_equirectangular_size(3840, 3840),
            Some("7680x3840".to_string())
        );
        assert_eq!(
            compute_equirectangular_size(11904, 5952),
            Some("11904x5952".to_string())
        );
        assert_eq!(compute_equirectangular_size(0, 0), None);
    }

    #[test]
    fn detects_10bit_and_hdr_color_info() {
        let sdr = SourceMediaInfo {
            pix_fmt: Some("yuvj420p".to_string()),
            color_space: Some("bt709".to_string()),
            color_transfer: Some("bt709".to_string()),
            ..Default::default()
        };
        assert!(!sdr.is_10bit());
        assert!(!sdr.is_hdr());
        assert_eq!(sdr.color_summary().as_deref(), Some("8-bit SDR (bt709)"));

        let hlg = SourceMediaInfo {
            pix_fmt: Some("yuv420p10le".to_string()),
            color_space: Some("bt2020nc".to_string()),
            color_transfer: Some("arib-std-b67".to_string()),
            ..Default::default()
        };
        assert!(hlg.is_10bit());
        assert!(hlg.is_hdr());
        assert_eq!(
            hlg.color_summary().as_deref(),
            Some("10-bit HDR (bt2020nc / arib-std-b67)")
        );
    }

    #[test]
    fn parses_time_base_denominator_properly() {
        assert_eq!(parse_time_base_denominator("1/30000"), Some(30_000));
        assert_eq!(parse_time_base_denominator("1/90000"), Some(90_000));
        assert_eq!(parse_time_base_denominator("0/1"), None);
        assert_eq!(parse_time_base_denominator("2/30000"), None);
        assert_eq!(parse_time_base_denominator("invalid"), None);
    }
}
