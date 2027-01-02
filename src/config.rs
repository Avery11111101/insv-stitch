//! 設定檔與轉檔預設參數定義。
//!
//! 對應企劃書保留之 13 項 Insta360 Studio 功能需求（已排除「批量設置底部 Logo」）。

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// 輸出檔案格式。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum OutputFormat {
    Mp4,
    Jpg,
    Png,
}

impl OutputFormat {
    pub fn extension(&self) -> &'static str {
        match self {
            OutputFormat::Mp4 => "mp4",
            OutputFormat::Jpg => "jpg",
            OutputFormat::Png => "png",
        }
    }
}

/// 拼接演算法類型（待 MediaSDK 3.2.0 實測對比底部接縫效果）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum StitchType {
    Optflow,
    Aistitch,
    Template,
    Dynamicstitch,
}

impl StitchType {
    pub fn as_sdk_arg(&self) -> &'static str {
        match self {
            StitchType::Optflow => "optflow",
            StitchType::Aistitch => "aistitch",
            StitchType::Template => "template",
            StitchType::Dynamicstitch => "dynamicstitch",
        }
    }
}

/// 輸出 HDR 模式設定（實際是否可用會於執行前驗證 SDK 支援度）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HdrMode {
    Off,
    /// 自動：對支援的 SDK 開啟 `-enable_10bit`（8-bit 來源由 SDK 自動降級）。
    Auto,
    /// 請求 Dolby Vision 匯出（需 macOS M 系列 + 支援該旗標之 SDK，否則會提示無法執行）。
    DolbyVision,
}

impl Default for HdrMode {
    fn default() -> Self {
        HdrMode::Auto
    }
}

/// MediaSDK 進階調色參數（11 項，未調整的 0 值不會傳入 CLI）。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(default)]
pub struct ColorGradingParams {
    // 光影類（-100 ~ 100）
    pub exposure: i32,
    pub highlights: i32,
    pub shadows: i32,
    pub contrast: i32,
    pub brightness: i32,
    pub blackpoint: i32,
    // 色彩類（-100 ~ 100）
    pub saturation: i32,
    pub vibrance: i32,
    pub warmth: i32,
    pub tint: i32,
    // 細節類（0 ~ 100）
    pub definition: i32,
}

impl ColorGradingParams {
    /// 是否全部保持預設 0 值（未套用任何調色）。
    #[allow(dead_code)]
    pub fn is_neutral(&self) -> bool {
        *self == Self::default()
    }

    /// 重設所有調色參數為 0。
    #[cfg_attr(not(feature = "gui"), allow(dead_code))]
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// 單一轉檔預設（Preset）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StitchPreset {
    pub name: String,
    pub output_format: OutputFormat,
    /// 例如 `"5760x2880"`；`None` 或留空代表自動依原素材解析度換算 2:1 全景尺寸。
    pub output_size: Option<String>,
    /// 碼率（bps）；`0` 代表跟隨原件碼率。
    pub bitrate_bps: u64,
    /// 寬度 > 4096 時建議開啟 H.265 以保留硬體編碼。
    pub enable_h265_encoder: bool,
    /// 請求 10-bit 輸出（僅對 10-bit 來源有效，且會自動切換為 H.265）。
    #[serde(default = "default_true")]
    pub enable_10bit: bool,
    /// HDR 輸出模式（執行前會驗證目前平台與 SDK 是否支援對應指令）。
    #[serde(default)]
    pub hdr_mode: HdrMode,
    pub enable_deflicker: bool,
    pub enable_flowstate: bool,
    /// 必須同時開啟 `enable_flowstate` 才會生效。
    pub enable_directionlock: bool,
    pub stitch_type: StitchType,
    pub enable_stitchfusion: bool,
    pub enable_denoise: bool,
    pub enable_defringe: bool,
    /// 靜態照片自動水平矯正（待 MediaSDK 3.2.0 實測確認）。
    pub auto_level_photo: bool,
    /// 是否使用 Google Spatial Media 注入 YouTube 360° 球面標籤（僅 Spherical）。
    #[serde(default = "default_true")]
    pub inject_spatial_media: bool,
    /// 是否保留／補寫相機中繼資料（型號、光圈、建立時間與照片 GPano XMP）。
    #[serde(default = "default_true")]
    pub preserve_camera_metadata: bool,

    // === v0.4.0：除錯與日誌診斷 ===
    /// 啟用 MediaSDK `--debug` 除錯輸出。
    #[serde(default)]
    pub enable_debug_log: bool,
    /// MediaSDK `--log_level`（`verbose | info | warning | error | fatal`）。
    #[serde(default)]
    pub log_level: Option<String>,
    /// MediaSDK `--log_file` 輸出路徑（選填）。
    #[serde(default)]
    pub log_file: Option<PathBuf>,

    // === v0.5.0：畫質增強與配件補償 ===
    /// 啟用 `-enable_colorplus` 色彩增強。
    #[serde(default)]
    pub enable_colorplus: bool,
    /// 啟用 `-enable_coolingshell` 散熱殼偵測矯正。
    #[serde(default)]
    pub enable_coolingshell: bool,
    /// 鏡頭配件類型補償（`-camera_accessory_type <N>`，選填）。
    #[serde(default)]
    pub camera_accessory_type: Option<i32>,

    // === v0.6.0：硬體加速手動切換（容錯用） ===
    /// 手動停用 CUDA（`-disable_cuda`）。
    #[serde(default)]
    pub disable_cuda: bool,
    /// 強制改用 CPU 軟編碼（`-enable_soft_encode`）。
    #[serde(default)]
    pub enable_soft_encode: bool,
    /// 強制改用 CPU 軟解碼（`-enable_soft_decode`）。
    #[serde(default)]
    pub enable_soft_decode: bool,
    /// 影像處理加速模式（`-image_processing_accel auto|cpu`，預設 `"auto"`）。
    #[serde(default = "default_accel_mode")]
    pub image_processing_accel: String,

    // === v0.7.0：輸出格式與影格序列 ===
    /// 照片輸出格式（`"jpg"` 或 `"png"`，預設 `"jpg"`）。
    #[serde(default = "default_image_type")]
    pub image_type: String,
    /// 影格序列輸出資料夾（`-image_sequence_dir`，選填）。
    #[serde(default)]
    pub image_sequence_dir: Option<PathBuf>,
    /// 影格序列區間／間隔（`-export_frame_index`，例如 `"20-50-30"`，選填）。
    #[serde(default)]
    pub export_frame_index: Option<String>,

    // === v0.8.0：進階調色參數（11 項） ===
    #[serde(default)]
    pub color_grading: ColorGradingParams,
}

fn default_true() -> bool {
    true
}

fn default_accel_mode() -> String {
    "auto".to_string()
}

fn default_image_type() -> String {
    "jpg".to_string()
}

fn default_exiftool_path() -> String {
    "exiftool".to_string()
}

/// 依來源副檔名決定輸出格式：`.insp` 輸出 JPG、`.insv` 輸出 MP4。
#[allow(dead_code)]
pub fn target_format_for_source(source: &Path, fallback: &OutputFormat) -> OutputFormat {
    match source.extension().and_then(|e| e.to_str()) {
        Some(ext) => match ext.to_ascii_lowercase().as_str() {
            "insp" | "jpg" | "jpeg" => OutputFormat::Jpg,
            "insv" | "mp4" => OutputFormat::Mp4,
            _ => fallback.clone(),
        },
        None => fallback.clone(),
    }
}

/// 依來源副檔名與預設設定決定輸出格式（照片可選擇 JPG 或 PNG）。
pub fn target_format_for_source_with_preset(source: &Path, preset: &StitchPreset) -> OutputFormat {
    let base = target_format_for_source(source, &preset.output_format);
    if base == OutputFormat::Jpg && preset.image_type.eq_ignore_ascii_case("png") {
        OutputFormat::Png
    } else {
        base
    }
}

impl Default for StitchPreset {
    fn default() -> Self {
        Self {
            name: "x5_default_mp4".to_string(),
            output_format: OutputFormat::Mp4,
            output_size: None,
            bitrate_bps: 0,
            enable_h265_encoder: true,
            enable_10bit: true,
            hdr_mode: HdrMode::Auto,
            enable_deflicker: true,
            enable_flowstate: true,
            enable_directionlock: true,
            stitch_type: StitchType::Optflow,
            enable_stitchfusion: true,
            enable_denoise: false,
            enable_defringe: false,
            auto_level_photo: false,
            inject_spatial_media: true,
            preserve_camera_metadata: true,
            enable_debug_log: false,
            log_level: None,
            log_file: None,
            enable_colorplus: false,
            enable_coolingshell: false,
            camera_accessory_type: None,
            disable_cuda: false,
            enable_soft_encode: false,
            enable_soft_decode: false,
            image_processing_accel: default_accel_mode(),
            image_type: default_image_type(),
            image_sequence_dir: None,
            export_frame_index: None,
            color_grading: ColorGradingParams::default(),
        }
    }
}

fn default_language() -> String {
    "auto".to_string()
}

/// 全域應用程式設定。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppConfig {
    /// 介面語言（`"auto"` 自動偵測系統語言，或 `"en"` / `"zh-TW"` / `"ja"`）。
    #[serde(default = "default_language")]
    pub language: String,
    pub sdk_exe_path: PathBuf,
    pub model_root_dir: PathBuf,
    pub ffprobe_path: String,
    pub ffmpeg_path: String,
    #[serde(default = "default_exiftool_path")]
    pub exiftool_path: String,
    #[serde(default)]
    pub spatial_media_path: Option<PathBuf>,
    pub temp_root_dir: PathBuf,
    pub output_dir: PathBuf,
    pub state_file_path: PathBuf,
    /// 寫入暫存前要求的最低剩餘空間（位元組，預設 10 GiB）。
    pub min_free_space_bytes: u64,
    pub default_preset: StitchPreset,
}

impl Default for AppConfig {
    fn default() -> Self {
        let (sdk_exe_path, model_root_dir) = if cfg!(target_os = "macos") {
            (
                PathBuf::from("/Applications/Insta360MediaSDK/bin/MediaSDKTest"),
                PathBuf::from("/Applications/Insta360MediaSDK/bin/models"),
            )
        } else {
            (
                PathBuf::from("C:/Tools/Insta360MediaSDK/MediaSDKTest.exe"),
                PathBuf::from("C:/Tools/Insta360MediaSDK/models"),
            )
        };
        Self {
            language: default_language(),
            sdk_exe_path,
            model_root_dir,
            ffprobe_path: "ffprobe".to_string(),
            ffmpeg_path: "ffmpeg".to_string(),
            exiftool_path: default_exiftool_path(),
            spatial_media_path: None,
            temp_root_dir: default_temp_root(),
            output_dir: PathBuf::from("output"),
            state_file_path: PathBuf::from("state.json"),
            min_free_space_bytes: 10 * 1024 * 1024 * 1024,
            default_preset: StitchPreset::default(),
        }
    }
}

fn default_temp_root() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        if let Ok(home) = std::env::var("HOME") {
            if !home.is_empty() && home.is_ascii() {
                return PathBuf::from(home)
                    .join("Library")
                    .join("Caches")
                    .join("insv-stitch")
                    .join("tmp");
            }
        }
        return PathBuf::from("/tmp/insv-stitch-tmp");
    }
    #[cfg(not(target_os = "macos"))]
    {
        if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
            if !local_app_data.is_empty() && local_app_data.is_ascii() {
                return PathBuf::from(local_app_data).join("insv-stitch").join("tmp");
            }
        }
        std::env::temp_dir().join("insv-stitch-tmp")
    }
}

impl AppConfig {
    /// 從 JSON 檔案載入設定；若未指定路徑或檔案不存在，則回傳預設設定。
    pub fn load_or_default(path: &Path) -> Result<Self, String> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path)
            .map_err(|e| format!("無法讀取設定檔 {}: {e}", path.display()))?;
        serde_json::from_str(&raw)
            .map_err(|e| format!("設定檔 JSON 格式錯誤 {}: {e}", path.display()))
    }

    /// 將設定寫入 JSON 檔案。
    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("無法建立設定檔目錄 {}: {e}", parent.display()))?;
            }
        }
        let json = serde_json::to_string_pretty(self)
            .map_err(|e| format!("序列化設定檔失敗：{e}"))?;
        fs::write(path, json)
            .map_err(|e| format!("無法寫入設定檔 {}: {e}", path.display()))
    }
}

/// 依碼率（bps）與時長（秒）計算預估輸出檔案大小（位元組）。
pub fn estimate_output_bytes(bitrate_bps: u64, duration_secs: f64) -> u64 {
    if bitrate_bps == 0 || duration_secs <= 0.0 {
        return 0;
    }
    ((bitrate_bps as f64) / 8.0 * duration_secs).round() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preset_roundtrip_json() {
        let cfg = AppConfig::default();
        let json = serde_json::to_string(&cfg).expect("serialize");
        let back: AppConfig = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(back.default_preset.name, "x5_default_mp4");
        assert!(back.default_preset.enable_flowstate);
        assert!(back.default_preset.enable_directionlock);
        assert!(back.default_preset.enable_10bit);
        assert_eq!(back.default_preset.hdr_mode, HdrMode::Auto);
    }

    #[test]
    fn old_preset_json_defaults_hdr_fields() {
        let raw = r#"{
            "name": "legacy",
            "output_format": "mp4",
            "output_size": null,
            "bitrate_bps": 0,
            "enable_h265_encoder": true,
            "enable_deflicker": false,
            "enable_flowstate": true,
            "enable_directionlock": false,
            "stitch_type": "optflow",
            "enable_stitchfusion": true,
            "enable_denoise": false,
            "enable_defringe": false,
            "auto_level_photo": false
        }"#;
        let preset: StitchPreset = serde_json::from_str(raw).expect("legacy preset");
        assert!(preset.enable_10bit);
        assert_eq!(preset.hdr_mode, HdrMode::Auto);
        assert_eq!(preset.image_processing_accel, "auto");
        assert_eq!(preset.image_type, "jpg");
        assert!(preset.color_grading.is_neutral());
        assert!(!preset.enable_debug_log);
        assert!(!preset.enable_colorplus);
    }

    #[test]
    fn photo_target_format_respects_png_setting() {
        let mut preset = StitchPreset::default();
        assert_eq!(
            target_format_for_source_with_preset(Path::new("IMG_001.insp"), &preset),
            OutputFormat::Jpg
        );
        preset.image_type = "png".to_string();
        assert_eq!(
            target_format_for_source_with_preset(Path::new("IMG_001.insp"), &preset),
            OutputFormat::Png
        );
    }

    #[test]
    fn estimates_bytes_accurately() {
        // 80 Mbps * 10 秒 = 100,000,000 bytes
        let bytes = estimate_output_bytes(80_000_000, 10.0);
        assert_eq!(bytes, 100_000_000);
        assert_eq!(estimate_output_bytes(0, 10.0), 0);
    }
}
