//! 多檔時間軸合併模組。
//!
//! 支援：
//! - 依拍攝時間先後順序合併多段已轉檔的 360° `.mp4`。
//! - HDR / SDR 混剪色彩一致性檢查，並支援強制統一轉為 SDR（BT.709 / `yuv420p`）。
//! - 跨規格影片自動統一轉碼（GPU 硬體編碼器優先偵測，無可用 GPU 時回退 CPU）。
//! - 可選將已轉檔的 360° 照片（`.jpg`）依拍攝時間插播至時間軸並自訂停留秒數。
//! - 合併後驗證並透過 `google/spatial-media` 補寫 YouTube 360° 球面標籤。

use crate::config::{AppConfig, OutputFormat, StitchPreset};
use crate::ffmpeg_rules::{
    build_concat_attempts, build_concat_reencode_attempts, build_photo_clip_args,
    build_photo_clip_attempts, build_remux_only_attempts, build_remux_timescale_args,
    build_video_transcode_args, build_video_transcode_attempts, classify_and_diagnose_ffmpeg_error,
    decide_video_segment_action, normalize_target_dimensions, resolve_merge_item_path,
    FfmpegAttempt, ResolvedItemPath, SegmentAction, DEFAULT_VIDEO_TIMESCALE,
};
use crate::media_verify::verify_video_timeline_integrity;
use crate::merge_encoder::{detect_tonemap_support, detect_video_encoder_with_probe};
use crate::process_util::command_no_window;
use crate::progress_parser::{
    parse_ffmpeg_progress, read_stream_chunks, FfmpegProgress, StreamChunk,
};
#[cfg(test)]
use crate::merge_encoder::select_best_encoder;
pub use crate::merge_encoder::EncoderKind;
use crate::metadata::inject_video_spatial_media;
use crate::pipeline::{plan_unique_output_paths, ProgressUpdate};
use crate::probe::{probe_source_media, resolve_tool_path, verify_output_media, SourceMediaInfo};
use crate::scanner::parse_filename_timestamp;
use crate::spatial_media::has_gspherical_uuid_box;
use crate::staging::{commit_output_file, new_job_id, JobTempDir};
use crate::subtitle::{default_cc_path_for_video, generate_youtube_cc_srt, write_cc_file};
use crate::timeline::{
    default_timeline_path_for_video, generate_youtube_timeline, write_timeline_file,
    TimezoneOption,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};

/// 時間軸合併執行結果。
#[derive(Debug, Clone)]
pub enum MergeOutcome {
    Completed(MergeReport),
    Paused { completed: usize, remaining: usize },
}

/// 時間軸項目類型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TimelineItemKind {
    Video,
    Photo,
}

/// 單一時間軸素材。
#[derive(Debug, Clone)]
pub struct TimelineItem {
    pub path: PathBuf,
    pub kind: TimelineItemKind,
    pub timestamp: Option<String>,
    pub media_info: Option<SourceMediaInfo>,
    /// 僅對照片有效：覆寫單張照片停留秒數（`None` 時使用全域 `photo_duration_secs`）。
    pub photo_duration_override: Option<f64>,
}

/// GUI 時間軸編輯器傳入的自訂順序與個別設定。
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
#[derive(Debug, Clone)]
pub struct CustomTimelineEntry {
    pub path: PathBuf,
    pub kind: TimelineItemKind,
    pub timestamp: Option<String>,
    pub photo_duration_secs: Option<f64>,
    pub excluded: bool,
}

/// 時間軸合併參數。
#[derive(Debug, Clone)]
pub struct MergeOptions {
    pub input_dir: PathBuf,
    pub output_path: PathBuf,
    pub include_photos: bool,
    pub photo_duration_secs: f64,
    pub force_sdr: bool,
    pub prefer_gpu: bool,
    pub dry_run: bool,
    /// 自訂時間軸順序／剔除／單張照片秒數（`None` 時自動依資料夾時間戳排序）。
    pub custom_items: Option<Vec<CustomTimelineEntry>>,
    /// 是否於合併時自動輸出 YouTube 說明欄時間軸（`_timeline.txt`）。
    pub export_youtube_timeline: bool,
    /// 是否於合併時自動輸出 YouTube CC 字幕檔（`_cc.srt`）。
    pub export_youtube_cc: bool,
    /// 時間軸與 CC 字幕所使用的時區（預設自動偵測電腦時區）。
    pub timeline_timezone: TimezoneOption,
}

/// HDR / SDR 色彩一致性檢查結果。
#[derive(Debug, Clone, Default)]
pub struct ColorConsistencyReport {
    pub all_consistent: bool,
    #[allow(dead_code)]
    pub has_hdr: bool,
    #[allow(dead_code)]
    pub has_sdr: bool,
    pub needs_tonemap_to_sdr: bool,
    pub warnings: Vec<String>,
}

/// 統一輸出目標規格。
#[derive(Debug, Clone)]
pub struct TargetVideoSpec {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    /// 精確分數幀率字串（如 `"30000/1001"`），避免浮點四捨五入誤差。
    pub fps_expr: String,
    pub codec_name: String,
    pub pix_fmt: String,
    /// 統一視訊軌時間基準分母（如 `30000` 或 `90000`），避免 `concat -c copy` 混拼導致時間戳錯亂。
    pub video_timescale: u32,
    /// 來源影片無 B-frame 時，對照片與轉碼段統一關閉 B-frame 以確保銜接點 PTS/DTS 單調遞增。
    pub disable_b_frames: bool,
    pub tonemap_to_sdr: bool,
    pub require_audio: bool,
}

impl TargetVideoSpec {
    /// 回傳精確的 FFmpeg 幀率參數（優先分數字串，無則回退三位小數）。
    pub fn effective_fps_expr(&self) -> String {
        let trimmed = self.fps_expr.trim();
        if !trimmed.is_empty() {
            trimmed.to_string()
        } else {
            format!("{:.3}", self.fps)
        }
    }
}

/// 合併完成摘要。
#[derive(Debug, Clone)]
pub struct MergeReport {
    pub item_count: usize,
    pub video_count: usize,
    pub photo_count: usize,
    pub transcoded_count: usize,
    pub audio_only_count: usize,
    pub skipped_missing: Vec<PathBuf>,
    pub encoder_used: EncoderKind,
    pub color_report: ColorConsistencyReport,
    pub output_path: PathBuf,
    pub has_spherical_metadata: Option<bool>,
    #[cfg_attr(not(feature = "gui"), allow(dead_code))]
    pub youtube_timeline: Option<String>,
    pub timeline_file_path: Option<PathBuf>,
    #[cfg_attr(not(feature = "gui"), allow(dead_code))]
    pub youtube_cc_srt: Option<String>,
    pub cc_file_path: Option<PathBuf>,
}

/// 依據待拼接的來源清單，預先產生將輸出於 `output_dir` 的時間軸項目，並依拍攝時間自動排序。
///
/// 支援將 `.insv` 對應為 `.mp4`，`.insp` 依預設 `image_type` 對應為 `.jpg` 或 `.png`；
/// 同時也可直接接受已轉檔的 `.mp4` / `.jpg` / `.jpeg` / `.png`，並與批次轉檔共用同名去重規則。
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
pub fn build_planned_timeline_entries(
    sources: &[PathBuf],
    output_dir: &Path,
    preset: &StitchPreset,
    include_photos: bool,
) -> Vec<CustomTimelineEntry> {
    let unique_outputs = plan_unique_output_paths(output_dir, sources, preset);
    let mut entries = Vec::new();
    for (src, planned_path) in sources.iter().zip(unique_outputs.into_iter()) {
        let fmt = crate::config::target_format_for_source_with_preset(src, preset);
        let kind = match fmt {
            OutputFormat::Mp4 => TimelineItemKind::Video,
            OutputFormat::Jpg | OutputFormat::Png => {
                if !include_photos {
                    continue;
                }
                TimelineItemKind::Photo
            }
        };
        let timestamp = parse_filename_timestamp(src)
            .or_else(|| parse_filename_timestamp(&planned_path));
        entries.push(CustomTimelineEntry {
            path: planned_path,
            kind,
            timestamp,
            photo_duration_secs: None,
            excluded: false,
        });
    }
    entries.sort_by(|a, b| {
        let ka = a.timestamp.as_deref().unwrap_or("");
        let kb = b.timestamp.as_deref().unwrap_or("");
        ka.cmp(kb).then_with(|| a.path.file_name().cmp(&b.path.file_name()))
    });
    entries
}

/// 掃描指定目錄內已轉檔的 `.mp4`（及選用 `.jpg` / `.jpeg` / `.png`），依拍攝時間排序。
pub fn collect_timeline_items(dir: &Path, include_photos: bool) -> Result<Vec<TimelineItem>, String> {
    if !dir.exists() {
        return Err(format!("合併來源目錄不存在：{}", dir.display()));
    }
    let mut items = Vec::new();
    let entries = fs::read_dir(dir)
        .map_err(|e| format!("無法讀取目錄 {}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("讀取目錄項目失敗：{e}"))?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase());
        let kind = match ext.as_deref() {
            Some("mp4") => TimelineItemKind::Video,
            Some("jpg") | Some("jpeg") | Some("png") if include_photos => TimelineItemKind::Photo,
            _ => continue,
        };
        let timestamp = parse_filename_timestamp(&path);
        items.push(TimelineItem {
            path,
            kind,
            timestamp,
            media_info: None,
            photo_duration_override: None,
        });
    }

    items.sort_by(|a, b| {
        let ka = a.timestamp.as_deref().unwrap_or("");
        let kb = b.timestamp.as_deref().unwrap_or("");
        ka.cmp(kb).then_with(|| a.path.file_name().cmp(&b.path.file_name()))
    });
    Ok(items)
}

/// 檢查時間軸影片與照片的 HDR / SDR 色彩空間一致性。
pub fn check_color_consistency(items: &[TimelineItem], force_sdr: bool) -> ColorConsistencyReport {
    let mut has_hdr = false;
    let mut has_sdr = false;
    let mut has_photo = false;
    for item in items {
        if item.kind == TimelineItemKind::Photo {
            has_photo = true;
            continue;
        }
        if let Some(ref info) = item.media_info {
            if info.is_hdr() {
                has_hdr = true;
            } else {
                has_sdr = true;
            }
        }
    }

    // 靜態 360° 照片屬於 SDR，若穿插在 HDR 影片中也屬於色彩空間混剪
    let mixed_video = has_hdr && has_sdr;
    let mixed_hdr_photo = has_hdr && has_photo;
    let mixed = mixed_video || mixed_hdr_photo;
    let mut warnings = Vec::new();
    if mixed_video {
        warnings.push("偵測到 HDR 與 SDR 影片混剪，直接合併將導致色彩異常，將自動統一轉為 SDR（BT.709）。".to_string());
    } else if mixed_hdr_photo {
        warnings.push("偵測到 HDR 影片與 SDR 360° 照片混剪，為避免接縫與亮度跳變，將自動統一轉為 SDR（BT.709）。".to_string());
    } else if force_sdr && has_hdr {
        warnings.push("已啟用強制 SDR 輸出，HDR 影片將統一轉換為 SDR（BT.709）。".to_string());
    }

    ColorConsistencyReport {
        all_consistent: !mixed,
        has_hdr,
        has_sdr: has_sdr || has_photo,
        needs_tonemap_to_sdr: mixed || (force_sdr && has_hdr),
        warnings,
    }
}

/// 依時間軸所有素材決定統一的目標輸出規格（取最大 2:1 解析度、首支有效幀率、音軌需求與 10-bit 智慧保留）。
pub fn determine_target_spec(items: &[TimelineItem], tonemap_to_sdr: bool) -> TargetVideoSpec {
    let mut max_w = 0u32;
    let mut max_h = 0u32;
    let mut photo_max_w = 0u32;
    let mut photo_max_h = 0u32;
    let mut fps = 30.0f64;
    let mut fps_expr = String::new();
    let mut got_fps = false;
    let mut video_timescale: Option<u32> = None;
    let mut any_video = false;
    let mut all_videos_10bit = true;
    let mut all_videos_no_bframes = true;
    let mut any_audio = false;
    let mut any_photo = false;

    for item in items {
        if item.kind == TimelineItemKind::Photo {
            any_photo = true;
            if let Some(ref info) = item.media_info {
                if let (Some(w), Some(h)) = (info.width, info.height) {
                    if (w as u64) * (h as u64) > (photo_max_w as u64) * (photo_max_h as u64) {
                        photo_max_w = w;
                        photo_max_h = h;
                    }
                }
            }
            continue;
        }
        any_video = true;
        if let Some(ref info) = item.media_info {
            if let (Some(w), Some(h)) = (info.width, info.height) {
                if (w as u64) * (h as u64) > (max_w as u64) * (max_h as u64) {
                    max_w = w;
                    max_h = h;
                }
            }
            if !got_fps {
                if let Some(f) = info.fps {
                    fps = f;
                    if let Some(ref raw) = info.r_frame_rate_raw {
                        fps_expr = raw.clone();
                    }
                    got_fps = true;
                }
            }
            if video_timescale.is_none() {
                if let Some(ts) = info.video_timescale {
                    video_timescale = Some(ts);
                }
            }
            if info.has_b_frames != Some(0) {
                all_videos_no_bframes = false;
            }
            if !info.is_10bit() {
                all_videos_10bit = false;
            }
            if info.has_audio {
                any_audio = true;
            }
        } else {
            all_videos_10bit = false;
            all_videos_no_bframes = false;
        }
    }

    if max_w == 0 || max_h == 0 {
        if photo_max_w > 0 && photo_max_h > 0 {
            max_w = photo_max_w;
            max_h = photo_max_h;
        } else {
            max_w = 5760;
            max_h = 2880;
        }
    }

    // 確保目標尺寸偶數且不超過通用 8K 硬體上限（8192）
    let (norm_w, norm_h, _) = normalize_target_dimensions(max_w, max_h, 8192);
    max_w = norm_w;
    max_h = norm_h;

    let preserve_10bit = any_video && all_videos_10bit && !tonemap_to_sdr && !any_photo;
    let codec_name = if max_w > 4096 || preserve_10bit {
        "hevc".to_string()
    } else {
        "h264".to_string()
    };
    let pix_fmt = if preserve_10bit {
        "yuv420p10le".to_string()
    } else {
        "yuv420p".to_string()
    };

    if fps_expr.is_empty() {
        fps_expr = format!("{fps:.3}");
    }
    let resolved_timescale = video_timescale.unwrap_or(DEFAULT_VIDEO_TIMESCALE);

    TargetVideoSpec {
        width: max_w,
        height: max_h,
        fps,
        fps_expr,
        codec_name,
        pix_fmt,
        video_timescale: resolved_timescale,
        disable_b_frames: any_video && all_videos_no_bframes,
        tonemap_to_sdr,
        require_audio: any_audio || any_photo,
    }
}

/// 判斷單支影片是否需要重新轉碼以符合統一規格（任一視訊或音軌規則不相容即回傳 `true`）。
#[allow(dead_code)]
pub fn needs_transcode(info: &SourceMediaInfo, spec: &TargetVideoSpec) -> bool {
    !matches!(
        decide_video_segment_action(info, spec),
        SegmentAction::StreamCopy
    )
}

/// 依據自訂編輯清單過濾剔除項目並保留使用者指定順序與照片停留秒數。
pub fn apply_custom_timeline(entries: &[CustomTimelineEntry]) -> Vec<TimelineItem> {
    entries
        .iter()
        .filter(|e| !e.excluded)
        .map(|e| TimelineItem {
            path: e.path.clone(),
            kind: e.kind.clone(),
            timestamp: e.timestamp.clone(),
            media_info: None,
            photo_duration_override: e.photo_duration_secs,
        })
        .collect()
}

/// 組裝 FFmpeg 影片統一轉碼參數（委派至 `ffmpeg_rules` 規則引擎）。
#[allow(dead_code)]
pub fn build_ffmpeg_transcode_args(
    input: &Path,
    output: &Path,
    spec: &TargetVideoSpec,
    encoder: EncoderKind,
    hwaccel: Option<&str>,
    use_tonemap_filter: bool,
) -> Vec<String> {
    build_video_transcode_args(
        input,
        output,
        spec,
        encoder,
        hwaccel,
        use_tonemap_filter,
        false,
        false,
    )
}

/// 組裝 FFmpeg 將 360° 照片轉成固定秒數靜態影片片段的參數（委派至 `ffmpeg_rules` 規則引擎）。
#[allow(dead_code)]
pub fn build_ffmpeg_photo_to_clip_args(
    photo_path: &Path,
    output: &Path,
    duration_secs: f64,
    spec: &TargetVideoSpec,
    encoder: EncoderKind,
) -> Vec<String> {
    build_photo_clip_args(photo_path, output, duration_secs, spec, encoder, false)
}

/// 將路徑轉為 FFmpeg concat 清單可安全讀取的絕對路徑（去除 Windows `\\?\` 前綴，統一 `/` 並跳脫單引號）。
fn format_concat_entry_path(path: &Path) -> String {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    };
    let resolved = fs::canonicalize(&abs).unwrap_or(abs);
    let raw = resolved.to_string_lossy();
    let stripped = raw
        .strip_prefix(r"\\?\UNC\")
        .map(|rest| format!(r"\\{rest}"))
        .or_else(|| raw.strip_prefix(r"\\?\").map(str::to_string))
        .unwrap_or_else(|| raw.into_owned());
    stripped.replace('\\', "/").replace('\'', "'\\''")
}

/// 產生 FFmpeg concat demuxer 清單內容（強制轉為絕對路徑並跳脫單引號，避免相對於 `concat_list.txt` 解析失敗）。
pub fn build_concat_list_content(segment_paths: &[PathBuf]) -> String {
    let mut out = String::new();
    for p in segment_paths {
        let normalized = format_concat_entry_path(p);
        out.push_str(&format!("file '{normalized}'\n"));
    }
    out
}

/// 執行完整時間軸合併管線。
pub fn run_timeline_merge<F>(
    config: &AppConfig,
    options: &MergeOptions,
    log: F,
) -> Result<MergeReport, String>
where
    F: FnMut(&str),
{
    run_timeline_merge_with_progress(config, options, log, |_| {})
}

/// 執行完整時間軸合併管線，並即時回報進度（供 GUI 進度條與 ETA 使用）。
pub fn run_timeline_merge_with_progress<F, FProg>(
    config: &AppConfig,
    options: &MergeOptions,
    log: F,
    on_progress: FProg,
) -> Result<MergeReport, String>
where
    F: FnMut(&str),
    FProg: FnMut(ProgressUpdate),
{
    match run_timeline_merge_with_control(config, options, None, log, on_progress)? {
        MergeOutcome::Completed(report) => Ok(report),
        MergeOutcome::Paused { completed, remaining } => Err(format!(
            "時間軸合併已暫停（已完成 {completed} 段，剩餘 {remaining} 段）"
        )),
    }
}

/// 執行完整時間軸合併管線，支援即時進度回報與中途暫停（已完成的片段會保留在紀錄中）。
pub fn run_timeline_merge_with_control<F, FProg>(
    config: &AppConfig,
    options: &MergeOptions,
    pause_flag: Option<&AtomicBool>,
    mut log: F,
    mut on_progress: FProg,
) -> Result<MergeOutcome, String>
where
    F: FnMut(&str),
    FProg: FnMut(ProgressUpdate),
{
    on_progress(ProgressUpdate {
        stage: "掃描時間軸素材".to_string(),
        current_item: String::new(),
        completed: 0,
        total: 0,
        fraction: 0.0,
        sub_fraction: None,
        detail: String::new(),
    });
    let raw_items = if let Some(ref custom) = options.custom_items {
        apply_custom_timeline(custom)
    } else {
        collect_timeline_items(&options.input_dir, options.include_photos)?
    };
    if raw_items.is_empty() {
        return Err(format!(
            "沒有可合併的 .mp4{} 素材：{}",
            if options.include_photos { " / .jpg / .jpeg / .png" } else { "" },
            options.input_dir.display()
        ));
    }

    // 合併前預檢：檢查檔案是否存在／非空，照片缺檔時自動嘗試同目錄替代副檔名（.jpg/.jpeg/.png），
    // 若仍缺檔則安全略過並彙整警告，避免單一缺檔炸毀整批合併。
    let mut items = Vec::with_capacity(raw_items.len());
    let mut skipped_missing: Vec<PathBuf> = Vec::new();
    for mut item in raw_items {
        if options.dry_run {
            items.push(item);
            continue;
        }
        match resolve_merge_item_path(&item.path, &item.kind) {
            ResolvedItemPath::Found(p) => {
                item.path = p;
                items.push(item);
            }
            ResolvedItemPath::Substituted {
                original,
                actual,
                reason,
            } => {
                log(&format!(
                    "ℹ️ 自動對接替代檔：{} → {}（{reason}）",
                    original.display(),
                    actual.display()
                ));
                item.path = actual;
                items.push(item);
            }
            ResolvedItemPath::Missing { path, reason } => {
                log(&format!("⚠️ 略過缺檔項目：{}（{reason}）", path.display()));
                skipped_missing.push(path);
            }
        }
    }
    if items.is_empty() {
        return Err(format!(
            "所有時間軸項目皆不存在或為空檔（共略過 {} 項），無法進行合併。",
            skipped_missing.len()
        ));
    }
    if !skipped_missing.is_empty() {
        log(&format!(
            "⚠️ 共偵測到 {} 個缺檔項目已略過，將繼續合併其餘 {} 個有效素材。",
            skipped_missing.len(),
            items.len()
        ));
    }

    let video_count = items
        .iter()
        .filter(|i| i.kind == TimelineItemKind::Video)
        .count();
    let photo_count = items.len() - video_count;
    let total_steps = items.len() + 2; // 每個素材處理 + 拼接 + 驗證/補寫標籤

    // 探測每筆素材（影片與照片）的解析度、幀率、編碼、音軌與 HDR/SDR 資訊
    let item_count = items.len();
    for (idx, item) in items.iter_mut().enumerate() {
        let name = item.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        on_progress(ProgressUpdate {
            stage: format!("分析素材規格 ({}/{item_count})", idx + 1),
            current_item: name,
            completed: 0,
            total: total_steps,
            fraction: 0.05 * ((idx + 1) as f32 / item_count as f32),
            sub_fraction: Some((idx + 1) as f32 / item_count as f32),
            detail: "ffprobe 讀取解析度、幀率與音軌資訊...".to_string(),
        });
        if let Ok(info) = probe_source_media(&config.ffprobe_path, &item.path) {
            item.media_info = Some(info);
        }
    }

    let color_report = check_color_consistency(&items, options.force_sdr);
    for w in &color_report.warnings {
        log(&format!("⚠️ {w}"));
    }

    let mut spec = determine_target_spec(&items, color_report.needs_tonemap_to_sdr);
    let prefer_hevc = spec.codec_name == "hevc";
    let selection = detect_video_encoder_with_probe(&config.ffmpeg_path, prefer_hevc, options.prefer_gpu);
    let encoder = selection.kind;
    let hwaccel = selection.hwaccel;
    let (safe_w, safe_h, dim_note) =
        normalize_target_dimensions(spec.width, spec.height, encoder.max_safe_dimension());
    if let Some(note) = dim_note {
        log(&format!("📐 解析度規則調整：{note}"));
        spec.width = safe_w;
        spec.height = safe_h;
    }
    let ffmpeg = resolve_tool_path(&config.ffmpeg_path);
    let use_tonemap_filter = if spec.tonemap_to_sdr {
        let supported = detect_tonemap_support(&ffmpeg);
        if supported {
            log("🎨 偵測到 FFmpeg 支援 zscale + tonemap，HDR→SDR 將啟用 Hable 精準色彩映射。");
        } else {
            log("ℹ️ 本機 FFmpeg 未編入 zscale/tonemap，HDR→SDR 將自動回退為 BT.709 色彩轉換。");
        }
        supported
    } else {
        false
    };
    log(&format!(
        "🎯 目標規格：{}x{} @ {:.2}fps（{} / {} / timescale=1/{} / 音軌：{}）｜編碼器：{}｜{}",
        spec.width,
        spec.height,
        spec.fps,
        spec.codec_name,
        spec.pix_fmt,
        spec.video_timescale,
        if spec.require_audio { "AAC 48kHz 立體聲" } else { "無音軌" },
        encoder.label(),
        selection.reason
    ));

    let mut to_transcode = 0usize;
    let mut planned_audio_only = 0usize;
    for item in &items {
        let mark = match item.kind {
            TimelineItemKind::Photo => {
                to_transcode += 1;
                let dur = item
                    .photo_duration_override
                    .unwrap_or(options.photo_duration_secs);
                format!("照片插播 {dur:.1}s")
            }
            TimelineItemKind::Video => match item.media_info.as_ref() {
                Some(info) => match decide_video_segment_action(info, &spec) {
                    SegmentAction::StreamCopy => "規格一致（免重編）".to_string(),
                    SegmentAction::RemuxOnly { reason } => {
                        planned_audio_only += 1;
                        format!("無損重封裝對齊（{reason}）")
                    }
                    SegmentAction::AudioOnlyTranscode { reason, .. } => {
                        planned_audio_only += 1;
                        format!("視訊無損＋統一音軌（{reason}）")
                    }
                    SegmentAction::FullTranscode { reason, .. } => {
                        to_transcode += 1;
                        format!("需統一轉碼（{reason}）")
                    }
                },
                None => "無法探測規格（嘗試安全轉碼）".to_string(),
            },
        };
        let ts = item.timestamp.as_deref().unwrap_or("無時間戳");
        log(&format!(
            "  - [{}] {}（{}）",
            ts,
            item.path.file_name().unwrap_or_default().to_string_lossy(),
            mark
        ));
    }

    if options.dry_run {
        let yt_preview = if options.export_youtube_timeline {
            let (_, text) = generate_youtube_timeline(
                &items,
                options.photo_duration_secs,
                options.timeline_timezone,
            );
            log(&format!(
                "🕒 [dry-run] 預覽 YouTube 說明欄時間軸（時區：{}）：\n{}",
                options.timeline_timezone.display_label(),
                text.trim_end()
            ));
            Some(text)
        } else {
            None
        };
        let yt_cc_preview = if options.export_youtube_cc {
            let (cue_count, srt) = generate_youtube_cc_srt(
                &items,
                options.photo_duration_secs,
                options.timeline_timezone,
            );
            log(&format!(
                "💬 [dry-run] 預計輸出 YouTube CC 字幕（共 {cue_count} 條｜時區：{}）",
                options.timeline_timezone.display_label()
            ));
            Some(srt)
        } else {
            None
        };
        log(&format!(
            "[dry-run] 預計合併 {video_count} 支影片、{photo_count} 張照片（完整轉碼 {to_transcode}、僅音軌統一 {planned_audio_only}）→ {}",
            options.output_path.display()
        ));
        return Ok(MergeOutcome::Completed(MergeReport {
            item_count: items.len(),
            video_count,
            photo_count,
            transcoded_count: to_transcode,
            audio_only_count: planned_audio_only,
            skipped_missing,
            encoder_used: encoder,
            color_report,
            output_path: options.output_path.clone(),
            has_spherical_metadata: None,
            youtube_timeline: yt_preview,
            timeline_file_path: None,
            youtube_cc_srt: yt_cc_preview,
            cc_file_path: None,
        }));
    }

    let job_dir = JobTempDir::create(&config.temp_root_dir, &format!("merge_{}", new_job_id(0)))?;
    let mut segment_paths = Vec::with_capacity(items.len());
    let mut transcoded_count = 0usize;
    let mut audio_only_count = 0usize;

    for (idx, item) in items.iter().enumerate() {
        if pause_flag
            .map(|f| f.load(Ordering::Relaxed))
            .unwrap_or(false)
        {
            let remaining = items.len().saturating_sub(idx);
            log(&format!(
                "⏸️ 時間軸合併已暫停：已完成分段 {idx}/{}，剩餘 {remaining} 個項目尚未處理。",
                items.len()
            ));
            return Ok(MergeOutcome::Paused {
                completed: idx,
                remaining,
            });
        }

        let name = item.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let seg_count = items.len().max(1) as f32;
        on_progress(ProgressUpdate {
            stage: format!("準備分段素材 ({}/{})", idx + 1, items.len()),
            current_item: name.clone(),
            completed: idx,
            total: total_steps,
            fraction: 0.05 + 0.75 * (idx as f32 / seg_count),
            sub_fraction: Some(0.0),
            detail: "準備啟動 FFmpeg...".to_string(),
        });
        match item.kind {
            TimelineItemKind::Photo => {
                let seg = job_dir.path().join(format!("seg_{idx:04}.mp4"));
                let dur = item
                    .photo_duration_override
                    .unwrap_or(options.photo_duration_secs);
                log(&format!(
                    "🖼️ [{}/{}] 照片轉為影片片段（{dur:.1}s）：{}",
                    idx + 1,
                    items.len(),
                    item.path.display()
                ));
                let attempts = build_photo_clip_attempts(&item.path, &seg, dur, &spec, encoder);
                let stage_label = format!("照片轉片段 ({}/{})", idx + 1, items.len());
                run_ffmpeg_attempts(&ffmpeg, &attempts, &mut log, |prog| {
                    let sub = prog.fraction(Some(dur));
                    let overall = 0.05 + 0.75 * ((idx as f32 + sub.unwrap_or(0.0)) / seg_count);
                    on_progress(ProgressUpdate {
                        stage: stage_label.clone(),
                        current_item: name.clone(),
                        completed: idx,
                        total: total_steps,
                        fraction: overall.clamp(0.0, 1.0),
                        sub_fraction: sub,
                        detail: prog.format_detail(Some(dur)),
                    });
                })?;
                ensure_segment_timescale_aligned(
                    &config.ffprobe_path,
                    &ffmpeg,
                    &seg,
                    &spec,
                    &mut log,
                )?;
                segment_paths.push(seg);
                transcoded_count += 1;
            }
            TimelineItemKind::Video => {
                let expected_dur = item.media_info.as_ref().and_then(|i| i.duration_secs);
                let action = match item.media_info.as_ref() {
                    Some(info) => decide_video_segment_action(info, &spec),
                    None => SegmentAction::FullTranscode {
                        inject_silence: spec.require_audio,
                        reason: "無法讀取來源規格".to_string(),
                    },
                };
                match action {
                    SegmentAction::StreamCopy => {
                        segment_paths.push(item.path.clone());
                    }
                    SegmentAction::RemuxOnly { reason } => {
                        let seg = job_dir.path().join(format!("seg_{idx:04}.mp4"));
                        log(&format!(
                            "🔧 [{}/{}] 無損重封裝對齊（{reason}）：{}",
                            idx + 1,
                            items.len(),
                            item.path.display()
                        ));
                        let attempts = build_remux_only_attempts(
                            &item.path,
                            &seg,
                            &spec,
                            encoder,
                            hwaccel,
                            use_tonemap_filter,
                        );
                        let stage_label = format!("對齊時間基準 ({}/{})", idx + 1, items.len());
                        run_ffmpeg_attempts(&ffmpeg, &attempts, &mut log, |prog| {
                            let sub = prog.fraction(expected_dur);
                            let overall =
                                0.05 + 0.75 * ((idx as f32 + sub.unwrap_or(0.0)) / seg_count);
                            on_progress(ProgressUpdate {
                                stage: stage_label.clone(),
                                current_item: name.clone(),
                                completed: idx,
                                total: total_steps,
                                fraction: overall.clamp(0.0, 1.0),
                                sub_fraction: sub,
                                detail: prog.format_detail(expected_dur),
                            });
                        })?;
                        ensure_segment_timescale_aligned(
                            &config.ffprobe_path,
                            &ffmpeg,
                            &seg,
                            &spec,
                            &mut log,
                        )?;
                        segment_paths.push(seg);
                        audio_only_count += 1;
                    }
                    SegmentAction::AudioOnlyTranscode {
                        inject_silence,
                        reason,
                    } => {
                        let seg = job_dir.path().join(format!("seg_{idx:04}.mp4"));
                        log(&format!(
                            "🔊 [{}/{}] 視訊無損＋統一音軌（{reason}）：{}",
                            idx + 1,
                            items.len(),
                            item.path.display()
                        ));
                        let attempts = build_video_transcode_attempts(
                            &item.path,
                            &seg,
                            &spec,
                            encoder,
                            hwaccel,
                            use_tonemap_filter,
                            inject_silence,
                            true,
                        );
                        let stage_label = format!("統一音軌 ({}/{})", idx + 1, items.len());
                        run_ffmpeg_attempts(&ffmpeg, &attempts, &mut log, |prog| {
                            let sub = prog.fraction(expected_dur);
                            let overall =
                                0.05 + 0.75 * ((idx as f32 + sub.unwrap_or(0.0)) / seg_count);
                            on_progress(ProgressUpdate {
                                stage: stage_label.clone(),
                                current_item: name.clone(),
                                completed: idx,
                                total: total_steps,
                                fraction: overall.clamp(0.0, 1.0),
                                sub_fraction: sub,
                                detail: prog.format_detail(expected_dur),
                            });
                        })?;
                        ensure_segment_timescale_aligned(
                            &config.ffprobe_path,
                            &ffmpeg,
                            &seg,
                            &spec,
                            &mut log,
                        )?;
                        segment_paths.push(seg);
                        audio_only_count += 1;
                    }
                    SegmentAction::FullTranscode {
                        inject_silence,
                        reason,
                    } => {
                        let seg = job_dir.path().join(format!("seg_{idx:04}.mp4"));
                        log(&format!(
                            "🔄 [{}/{}] 統一轉碼（{reason}）：{}",
                            idx + 1,
                            items.len(),
                            item.path.display()
                        ));
                        let attempts = build_video_transcode_attempts(
                            &item.path,
                            &seg,
                            &spec,
                            encoder,
                            hwaccel,
                            use_tonemap_filter,
                            inject_silence,
                            false,
                        );
                        let stage_label = format!("統一轉碼 ({}/{})", idx + 1, items.len());
                        run_ffmpeg_attempts(&ffmpeg, &attempts, &mut log, |prog| {
                            let sub = prog.fraction(expected_dur);
                            let overall =
                                0.05 + 0.75 * ((idx as f32 + sub.unwrap_or(0.0)) / seg_count);
                            on_progress(ProgressUpdate {
                                stage: stage_label.clone(),
                                current_item: name.clone(),
                                completed: idx,
                                total: total_steps,
                                fraction: overall.clamp(0.0, 1.0),
                                sub_fraction: sub,
                                detail: prog.format_detail(expected_dur),
                            });
                        })?;
                        ensure_segment_timescale_aligned(
                            &config.ffprobe_path,
                            &ffmpeg,
                            &seg,
                            &spec,
                            &mut log,
                        )?;
                        segment_paths.push(seg);
                        transcoded_count += 1;
                    }
                }
            }
        }
        on_progress(ProgressUpdate {
            stage: format!("已完成分段 ({}/{})", idx + 1, items.len()),
            current_item: name,
            completed: idx + 1,
            total: total_steps,
            fraction: 0.05 + 0.75 * ((idx + 1) as f32 / seg_count),
            sub_fraction: Some(1.0),
            detail: String::new(),
        });
    }

    let concat_list = job_dir.path().join("concat_list.txt");
    let list_content = build_concat_list_content(&segment_paths);
    fs::write(&concat_list, list_content)
        .map_err(|e| format!("無法寫入 concat 清單：{e}"))?;

    let total_timeline_secs: f64 = items
        .iter()
        .map(|it| match it.kind {
            TimelineItemKind::Photo => it
                .photo_duration_override
                .unwrap_or(options.photo_duration_secs),
            TimelineItemKind::Video => it
                .media_info
                .as_ref()
                .and_then(|m| m.duration_secs)
                .unwrap_or(0.0),
        })
        .sum();
    let expected_total_dur = if total_timeline_secs > 0.1 {
        Some(total_timeline_secs)
    } else {
        None
    };

    let merged_name = options
        .output_path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let staged_merged = job_dir.path().join("merged.mp4");
    on_progress(ProgressUpdate {
        stage: "無損時間軸拼接中".to_string(),
        current_item: merged_name.clone(),
        completed: items.len(),
        total: total_steps,
        fraction: 0.80,
        sub_fraction: Some(0.0),
        detail: "啟動 FFmpeg 拼接...".to_string(),
    });
    log("🎬 正在執行時間軸拼接（優先無損 -c copy，若遇時間戳或串流差異將自動切換救援規則）...");
    let concat_attempts = build_concat_attempts(&concat_list, &staged_merged, &spec, encoder);
    run_ffmpeg_attempts(&ffmpeg, &concat_attempts, &mut log, |prog| {
        let sub = prog.fraction(expected_total_dur);
        let overall = 0.80 + 0.12 * sub.unwrap_or(0.0);
        on_progress(ProgressUpdate {
            stage: "時間軸拼接中".to_string(),
            current_item: merged_name.clone(),
            completed: items.len(),
            total: total_steps,
            fraction: overall.clamp(0.0, 1.0),
            sub_fraction: sub,
            detail: prog.format_detail(expected_total_dur),
        });
    })?;

    // 合併後自動時間軸健康度驗證：掃描封包 DTS/PTS 與幀時長，若檢出異常凍結幀或時間戳跳空，
    // 自動觸發重編合併救援並二次驗證，絕不靜默交出卡頓壞檔。
    on_progress(ProgressUpdate {
        stage: "驗證合併時間軸健康度".to_string(),
        current_item: merged_name.clone(),
        completed: items.len(),
        total: total_steps,
        fraction: 0.92,
        sub_fraction: None,
        detail: "ffprobe 掃描封包時間戳連續性與影音同步...".to_string(),
    });
    match verify_video_timeline_integrity(&config.ffprobe_path, &staged_merged, expected_total_dur) {
        Ok(health) if health.is_healthy => {
            log(&format!("✅ 時間軸健康度驗證通過：{}", health.summary()));
        }
        other => {
            let reason = match other {
                Ok(h) => h.summary(),
                Err(e) => e,
            };
            log(&format!(
                "⚠️ 合併檔時間軸驗證異常（{reason}），自動觸發重編合併救援以徹底重建時間戳..."
            ));
            let reencode_attempts =
                build_concat_reencode_attempts(&concat_list, &staged_merged, &spec, encoder);
            run_ffmpeg_attempts(&ffmpeg, &reencode_attempts, &mut log, |prog| {
                let sub = prog.fraction(expected_total_dur);
                let overall = 0.92 + 0.03 * sub.unwrap_or(0.0);
                on_progress(ProgressUpdate {
                    stage: "時間軸異常救援重編中".to_string(),
                    current_item: merged_name.clone(),
                    completed: items.len(),
                    total: total_steps,
                    fraction: overall.clamp(0.0, 1.0),
                    sub_fraction: sub,
                    detail: prog.format_detail(expected_total_dur),
                });
            })?;
            let recheck = verify_video_timeline_integrity(
                &config.ffprobe_path,
                &staged_merged,
                expected_total_dur,
            )?;
            if !recheck.is_healthy {
                return Err(format!(
                    "合併檔經重編救援後時間軸驗證仍異常，已中止輸出避免產生損壞影片：{}",
                    recheck.summary()
                ));
            }
            log(&format!("✅ 重編救援完成且時間軸二次驗證通過：{}", recheck.summary()));
        }
    }

    on_progress(ProgressUpdate {
        stage: "驗證與補寫 360° 球面標籤".to_string(),
        current_item: merged_name.clone(),
        completed: items.len() + 1,
        total: total_steps,
        fraction: 0.95,
        sub_fraction: None,
        detail: "檢查 GSpherical 360° 標籤並寫入...".to_string(),
    });
    let mut spherical = match has_gspherical_uuid_box(&staged_merged) {
        Ok(found) => Some(found),
        Err(_) => None,
    };
    if let Ok(report) = verify_output_media(&config.ffprobe_path, &staged_merged) {
        if spherical == Some(true) {
            log(&format!("🔍 合併檔驗證：{}（已確認 GSpherical UUID box）", report.raw_summary));
        } else {
            log("🔍 合併檔驗證：FFmpeg 合併後缺少標準 YouTube 360° GSpherical 標籤，準備自動注入...");
        }
    }

    if config.default_preset.inject_spatial_media && spherical != Some(true) {
        match inject_video_spatial_media(config, &staged_merged) {
            Ok(msg) => {
                let verified = has_gspherical_uuid_box(&staged_merged).unwrap_or(false);
                if verified {
                    log(&format!("✅ {msg}（已二次驗證 GSpherical 360° 標籤存在）"));
                    spherical = Some(true);
                } else {
                    log(&format!("⚠️ {msg}，但二次驗證未偵測到 GSpherical 標籤"));
                    spherical = Some(false);
                }
            }
            Err(err) => {
                log(&format!("⚠️ YouTube 球面標籤注入警告：{err}"));
                spherical = Some(false);
            }
        }
    }

    let move_mode = commit_output_file(&staged_merged, &options.output_path)?;

    let (youtube_timeline, timeline_file_path) = if options.export_youtube_timeline {
        let (_, text) = generate_youtube_timeline(
            &items,
            options.photo_duration_secs,
            options.timeline_timezone,
        );
        let tl_path = default_timeline_path_for_video(&options.output_path);
        match write_timeline_file(&tl_path, &text) {
            Ok(()) => {
                log(&format!(
                    "🕒 已輸出 YouTube 時間軸（時區：{}）：{}",
                    options.timeline_timezone.display_label(),
                    tl_path.display()
                ));
                (Some(text), Some(tl_path))
            }
            Err(err) => {
                log(&format!("⚠️ 寫入 YouTube 時間軸警告：{err}"));
                (Some(text), None)
            }
        }
    } else {
        (None, None)
    };

    let (youtube_cc_srt, cc_file_path) = if options.export_youtube_cc {
        let (cue_count, srt) = generate_youtube_cc_srt(
            &items,
            options.photo_duration_secs,
            options.timeline_timezone,
        );
        let cc_path = default_cc_path_for_video(&options.output_path);
        match write_cc_file(&cc_path, &srt) {
            Ok(()) => {
                log(&format!(
                    "💬 已輸出 YouTube CC 字幕（共 {cue_count} 條｜時區：{}）：{}",
                    options.timeline_timezone.display_label(),
                    cc_path.display()
                ));
                (Some(srt), Some(cc_path))
            }
            Err(err) => {
                log(&format!("⚠️ 寫入 YouTube CC 字幕警告：{err}"));
                (Some(srt), None)
            }
        }
    } else {
        (None, None)
    };

    on_progress(ProgressUpdate {
        stage: "合併完成".to_string(),
        current_item: merged_name,
        completed: total_steps,
        total: total_steps,
        fraction: 1.0,
        sub_fraction: Some(1.0),
        detail: String::new(),
    });
    log(&format!(
        "✅ 合併完成（{move_mode}）：{}",
        options.output_path.display()
    ));

    Ok(MergeOutcome::Completed(MergeReport {
        item_count: items.len(),
        video_count,
        photo_count,
        transcoded_count,
        audio_only_count,
        skipped_missing,
        encoder_used: encoder,
        color_report,
        output_path: options.output_path.clone(),
        has_spherical_metadata: spherical,
        youtube_timeline,
        timeline_file_path,
        youtube_cc_srt,
        cc_file_path,
    }))
}

/// 驗證剛轉出的中間分段檔時長有效且 `video_timescale` 與目標一致；
/// 若仍不一致，自動執行一次無損重封裝修正，避免混拼時引發時間戳錯亂。
fn ensure_segment_timescale_aligned<FLog>(
    ffprobe_bin: &str,
    ffmpeg_bin: &Path,
    seg_path: &Path,
    spec: &TargetVideoSpec,
    log: &mut FLog,
) -> Result<(), String>
where
    FLog: FnMut(&str),
{
    let info = probe_source_media(ffprobe_bin, seg_path)?;
    if info.duration_secs.unwrap_or(0.0) <= 0.05 {
        return Err(format!(
            "分段輸出時長異常（{:?}s），請檢查來源素材：{}",
            info.duration_secs,
            seg_path.display()
        ));
    }
    if let Some(actual_ts) = info.video_timescale {
        if actual_ts != spec.video_timescale {
            log(&format!(
                "⚠️ 分段 {} 實際 timescale 為 1/{actual_ts}（目標 1/{}），自動執行無損重封裝對齊...",
                seg_path.file_name().unwrap_or_default().to_string_lossy(),
                spec.video_timescale
            ));
            let fixed = seg_path.with_extension("aligned.mp4");
            let remux_attempt = [FfmpegAttempt {
                label: format!("分段重封裝對齊 timescale={}", spec.video_timescale),
                args: build_remux_timescale_args(
                    seg_path,
                    &fixed,
                    spec.video_timescale,
                    spec.require_audio,
                ),
            }];
            run_ffmpeg_attempts(ffmpeg_bin, &remux_attempt, log, |_| {})?;
            fs::rename(&fixed, seg_path)
                .map_err(|e| format!("無法覆寫對齊後的分段檔：{} ({e})", seg_path.display()))?;
        }
    }
    Ok(())
}

/// 依序嘗試 FFmpeg 多層容錯策略，遇可救援錯誤時自動降級，遇不可重試 I/O 錯誤則立即中止並提供中文診斷。
fn run_ffmpeg_attempts<FLog, FProg>(
    ffmpeg_bin: &Path,
    attempts: &[FfmpegAttempt],
    log: &mut FLog,
    mut on_progress: FProg,
) -> Result<(), String>
where
    FLog: FnMut(&str),
    FProg: FnMut(FfmpegProgress),
{
    let mut last_err = String::new();
    for (idx, attempt) in attempts.iter().enumerate() {
        if idx > 0 {
            log(&format!(
                "🔁 切換第 {}/{} 層 FFmpeg 容錯規則：{}",
                idx + 1,
                attempts.len(),
                attempt.label
            ));
        }
        match run_ffmpeg_streaming(
            ffmpeg_bin,
            &attempt.args,
            |line| {
                log(&format!("   [FFmpeg] {line}"));
            },
            &mut on_progress,
        ) {
            Ok(()) => return Ok(()),
            Err(raw_lines) => {
                let diag = classify_and_diagnose_ffmpeg_error(&raw_lines);
                let detail = if diag.key_lines.is_empty() {
                    raw_lines.join("\n")
                } else {
                    diag.key_lines.join("\n")
                };
                last_err = format!(
                    "FFmpeg 執行失敗（策略：{}）｜診斷：{}\n{detail}",
                    attempt.label, diag.chinese_hint
                );
                if !diag.kind.is_retryable() || idx + 1 >= attempts.len() {
                    return Err(last_err);
                }
                log(&format!(
                    "⚠️ 策略「{}」失敗（{}），準備自動調整參數重試...",
                    attempt.label, diag.chinese_hint
                ));
            }
        }
    }
    Err(last_err)
}

fn run_ffmpeg_streaming<FLog, FProg>(
    ffmpeg_bin: &Path,
    args: &[String],
    mut on_line: FLog,
    mut on_progress: FProg,
) -> Result<(), Vec<String>>
where
    FLog: FnMut(&str),
    FProg: FnMut(FfmpegProgress),
{
    let mut child = command_no_window(ffmpeg_bin)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| vec![format!("啟動 ffmpeg 失敗：{e}")])?;

    let mut last_lines: Vec<String> = Vec::new();
    if let Some(stderr) = child.stderr.take() {
        read_stream_chunks(stderr, |chunk| {
            let text = match chunk {
                StreamChunk::Progress(t) | StreamChunk::Line(t) => t,
            };
            if let Some(prog) = parse_ffmpeg_progress(&text) {
                on_progress(prog);
                return;
            }
            on_line(&text);
            last_lines.push(text);
            if last_lines.len() > 30 {
                last_lines.remove(0);
            }
        });
    }

    let status = child
        .wait()
        .map_err(|e| vec![format!("等待 ffmpeg 結束失敗：{e}")])?;
    if !status.success() {
        if last_lines.is_empty() {
            last_lines.push(format!("ffmpeg 結束碼異常：code={:?}", status.code()));
        }
        return Err(last_lines);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_gpu_encoder_and_falls_back_to_cpu() {
        let gpu_list = " V..... hevc_nvenc NVIDIA NVENC hevc encoder\n V..... libx265 libx265";
        assert_eq!(
            select_best_encoder(gpu_list, true, true),
            EncoderKind::NvencHevc
        );
        assert_eq!(
            select_best_encoder(gpu_list, true, false),
            EncoderKind::Libx265
        );

        let mac_list = " V..... hevc_videotoolbox VideoToolbox H.265\n V..... libx265";
        assert_eq!(
            select_best_encoder(mac_list, true, true),
            EncoderKind::VideoToolboxHevc
        );

        let cpu_only = " V..... libx264 H.264\n V..... libx265 H.265";
        assert_eq!(
            select_best_encoder(cpu_only, true, true),
            EncoderKind::Libx265
        );
        assert_eq!(
            select_best_encoder(cpu_only, false, true),
            EncoderKind::Libx264
        );
    }

    #[test]
    fn detects_hdr_sdr_mix_and_triggers_tonemap() {
        let hdr_info = SourceMediaInfo {
            width: Some(5760),
            height: Some(2880),
            pix_fmt: Some("yuv420p10le".to_string()),
            color_transfer: Some("arib-std-b67".to_string()),
            ..Default::default()
        };
        let sdr_info = SourceMediaInfo {
            width: Some(5760),
            height: Some(2880),
            pix_fmt: Some("yuv420p".to_string()),
            color_transfer: Some("bt709".to_string()),
            ..Default::default()
        };
        let items = vec![
            TimelineItem {
                path: PathBuf::from("VID_20270101_100000.mp4"),
                kind: TimelineItemKind::Video,
                timestamp: Some("20270101_100000".to_string()),
                media_info: Some(hdr_info),
                photo_duration_override: None,
            },
            TimelineItem {
                path: PathBuf::from("VID_20270101_110000.mp4"),
                kind: TimelineItemKind::Video,
                timestamp: Some("20270101_110000".to_string()),
                media_info: Some(sdr_info),
                photo_duration_override: None,
            },
        ];

        let report = check_color_consistency(&items, false);
        assert!(!report.all_consistent);
        assert!(report.has_hdr && report.has_sdr);
        assert!(report.needs_tonemap_to_sdr);
    }

    #[test]
    fn concat_list_escapes_paths_properly() {
        #[cfg(windows)]
        let (raw_seg, raw_quote, expected_seg, expected_quote) = (
            r"C:\tmp\seg_0000.mp4",
            "C:/tmp/it's_clip.mp4",
            "file 'C:/tmp/seg_0000.mp4'",
            "file 'C:/tmp/it'\\''s_clip.mp4'",
        );
        #[cfg(not(windows))]
        let (raw_seg, raw_quote, expected_seg, expected_quote) = (
            "/tmp/seg_0000.mp4",
            "/tmp/it's_clip.mp4",
            "file '/tmp/seg_0000.mp4'",
            "file '/tmp/it'\\''s_clip.mp4'",
        );

        let list = build_concat_list_content(&[
            PathBuf::from(raw_seg),
            PathBuf::from(raw_quote),
            PathBuf::from("output/VID_20270101_123552_00_022.mp4"),
        ]);
        assert!(list.contains(expected_seg));
        assert!(list.contains(expected_quote));
        assert!(!list.contains("file 'output/VID_20270101_123552_00_022.mp4'"));
        assert!(!list.contains(r"\\?\"));
        assert!(list.contains("output/VID_20270101_123552_00_022.mp4'"));
    }

    #[test]
    fn determines_target_spec_and_transcode_need() {
        let sdr_4k = SourceMediaInfo {
            width: Some(3840),
            height: Some(1920),
            codec_name: Some("h264".to_string()),
            fps: Some(29.97),
            pix_fmt: Some("yuv420p".to_string()),
            ..Default::default()
        };
        let sdr_57k = SourceMediaInfo {
            width: Some(5760),
            height: Some(2880),
            codec_name: Some("hevc".to_string()),
            fps: Some(29.97),
            pix_fmt: Some("yuv420p".to_string()),
            ..Default::default()
        };
        let items = vec![
            TimelineItem {
                path: PathBuf::from("a.mp4"),
                kind: TimelineItemKind::Video,
                timestamp: None,
                media_info: Some(sdr_4k.clone()),
                photo_duration_override: None,
            },
            TimelineItem {
                path: PathBuf::from("b.mp4"),
                kind: TimelineItemKind::Video,
                timestamp: None,
                media_info: Some(sdr_57k.clone()),
                photo_duration_override: None,
            },
        ];
        let spec = determine_target_spec(&items, false);
        assert_eq!(spec.width, 5760);
        assert_eq!(spec.height, 2880);
        assert_eq!(spec.codec_name, "hevc");
        assert!(needs_transcode(&sdr_4k, &spec));
        assert!(!needs_transcode(&sdr_57k, &spec));
    }

    #[test]
    fn builds_tonemap_filter_with_graceful_fallback() {
        let spec = TargetVideoSpec {
            width: 5760,
            height: 2880,
            fps: 30.0,
            fps_expr: "30/1".to_string(),
            codec_name: "hevc".to_string(),
            pix_fmt: "yuv420p".to_string(),
            video_timescale: 30_000,
            disable_b_frames: true,
            tonemap_to_sdr: true,
            require_audio: true,
        };
        let with_tm = build_ffmpeg_transcode_args(
            Path::new("in.mp4"),
            Path::new("out.mp4"),
            &spec,
            EncoderKind::NvencHevc,
            Some("cuda"),
            true,
        );
        let vf_tm = with_tm
            .windows(2)
            .find(|w| w[0] == "-vf")
            .map(|w| w[1].as_str())
            .unwrap();
        assert!(vf_tm.contains("zscale="));
        assert!(vf_tm.contains("tonemap=tonemap=hable"));

        let fallback = build_ffmpeg_transcode_args(
            Path::new("in.mp4"),
            Path::new("out.mp4"),
            &spec,
            EncoderKind::Libx265,
            None,
            false,
        );
        let vf_fb = fallback
            .windows(2)
            .find(|w| w[0] == "-vf")
            .map(|w| w[1].as_str())
            .unwrap();
        assert!(!vf_fb.contains("zscale="));
        assert!(vf_fb.contains("format=yuv420p"));
    }

    #[test]
    fn applies_custom_timeline_order_exclusion_and_photo_duration() {
        let entries = vec![
            CustomTimelineEntry {
                path: PathBuf::from("second.mp4"),
                kind: TimelineItemKind::Video,
                timestamp: None,
                photo_duration_secs: None,
                excluded: false,
            },
            CustomTimelineEntry {
                path: PathBuf::from("skip.mp4"),
                kind: TimelineItemKind::Video,
                timestamp: None,
                photo_duration_secs: None,
                excluded: true,
            },
            CustomTimelineEntry {
                path: PathBuf::from("photo.jpg"),
                kind: TimelineItemKind::Photo,
                timestamp: None,
                photo_duration_secs: Some(8.5),
                excluded: false,
            },
        ];
        let applied = apply_custom_timeline(&entries);
        assert_eq!(applied.len(), 2);
        assert_eq!(applied[0].path, PathBuf::from("second.mp4"));
        assert_eq!(applied[1].photo_duration_override, Some(8.5));
    }

    #[test]
    fn collects_mp4_jpg_jpeg_and_png_photos_sorted_by_timestamp() {
        let dir = std::env::temp_dir().join("insv_stitch_test_collect_photos");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let names = [
            "VID_20270101_140000_00_003.mp4",
            "IMG_20270101_120000_00_001.JPG",
            "IMG_20270101_130000_00_002.jpeg",
            "IMG_20270101_150000_00_004.PNG",
            "note.txt",
        ];
        for n in names {
            fs::write(dir.join(n), b"test").unwrap();
        }
        let items = collect_timeline_items(&dir, true).unwrap();
        let _ = fs::remove_dir_all(&dir);

        assert_eq!(items.len(), 4);
        assert_eq!(items[0].kind, TimelineItemKind::Photo);
        assert!(items[0].path.to_string_lossy().ends_with("001.JPG"));
        assert_eq!(items[1].kind, TimelineItemKind::Photo);
        assert!(items[1].path.to_string_lossy().ends_with("002.jpeg"));
        assert_eq!(items[2].kind, TimelineItemKind::Video);
        assert!(items[2].path.to_string_lossy().ends_with("003.mp4"));
        assert_eq!(items[3].kind, TimelineItemKind::Photo);
        assert!(items[3].path.to_string_lossy().ends_with("004.PNG"));
    }

    #[test]
    fn builds_planned_timeline_entries_and_remaps_progress() {
        let mut preset = StitchPreset::default();
        preset.image_type = "png".to_string();
        let sources = vec![
            PathBuf::from("VID_20270101_150000_00_002.insv"),
            PathBuf::from("IMG_20270101_130000_00_001.insp"),
        ];
        let out_dir = Path::new("output");

        let with_photos = build_planned_timeline_entries(&sources, out_dir, &preset, true);
        assert_eq!(with_photos.len(), 2);
        assert_eq!(with_photos[0].kind, TimelineItemKind::Photo);
        assert!(with_photos[0].path.to_string_lossy().ends_with(".png"));
        assert_eq!(with_photos[1].kind, TimelineItemKind::Video);
        assert!(with_photos[1].path.to_string_lossy().ends_with(".mp4"));

        let no_photos = build_planned_timeline_entries(&sources, out_dir, &preset, false);
        assert_eq!(no_photos.len(), 1);
        assert_eq!(no_photos[0].kind, TimelineItemKind::Video);

        let p1 = crate::pipeline::remap_progress(
            ProgressUpdate {
                stage: "完成".to_string(),
                current_item: "a.insv".to_string(),
                completed: 2,
                total: 2,
                fraction: 1.0,
                sub_fraction: Some(1.0),
                detail: "Insta360 SDK 100%".to_string(),
            },
            0.0,
            0.70,
            "階段 1/2 拼接轉檔",
        );
        assert!((p1.fraction - 0.70).abs() < 1e-5);
        assert_eq!(p1.detail, "Insta360 SDK 100%");

        let p2 = crate::pipeline::remap_progress(
            ProgressUpdate {
                stage: "拼接中".to_string(),
                current_item: "merged.mp4".to_string(),
                completed: 1,
                total: 2,
                fraction: 0.5,
                sub_fraction: Some(0.5),
                detail: "FFmpeg 50%｜00:15 / 00:30｜2.00x".to_string(),
            },
            0.70,
            1.00,
            "階段 2/2 時間軸合併",
        );
        assert!((p2.fraction - 0.85).abs() < 1e-5);
        assert_eq!(p2.sub_fraction, Some(0.5));
    }

    #[test]
    fn preserves_10bit_for_pure_10bit_videos_and_triggers_tonemap_for_hdr_plus_photo() {
        let tenbit_sdr = SourceMediaInfo {
            width: Some(5760),
            height: Some(2880),
            codec_name: Some("hevc".to_string()),
            fps: Some(30.0),
            pix_fmt: Some("yuv420p10le".to_string()),
            has_audio: true,
            audio_codec: Some("aac".to_string()),
            audio_sample_rate: Some(48_000),
            audio_channels: Some(2),
            ..Default::default()
        };
        let pure_10bit = vec![TimelineItem {
            path: PathBuf::from("a.mp4"),
            kind: TimelineItemKind::Video,
            timestamp: None,
            media_info: Some(tenbit_sdr.clone()),
            photo_duration_override: None,
        }];
        let spec = determine_target_spec(&pure_10bit, false);
        assert_eq!(spec.pix_fmt, "yuv420p10le");
        assert!(!needs_transcode(&tenbit_sdr, &spec));

        let hdr_video = SourceMediaInfo {
            color_transfer: Some("arib-std-b67".to_string()),
            ..tenbit_sdr
        };
        let hdr_with_photo = vec![
            TimelineItem {
                path: PathBuf::from("hdr.mp4"),
                kind: TimelineItemKind::Video,
                timestamp: None,
                media_info: Some(hdr_video),
                photo_duration_override: None,
            },
            TimelineItem {
                path: PathBuf::from("pic.jpg"),
                kind: TimelineItemKind::Photo,
                timestamp: None,
                media_info: None,
                photo_duration_override: None,
            },
        ];
        let color = check_color_consistency(&hdr_with_photo, false);
        assert!(!color.all_consistent);
        assert!(color.needs_tonemap_to_sdr);
    }
}
