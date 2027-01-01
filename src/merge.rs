//! 多檔時間軸合併模組。
//!
//! 支援：
//! - 依拍攝時間先後順序合併多段已轉檔的 360° `.mp4`。
//! - HDR / SDR 混剪色彩一致性檢查，並支援強制統一轉為 SDR（BT.709 / `yuv420p`）。
//! - 跨規格影片自動統一轉碼（GPU 硬體編碼器優先偵測，無可用 GPU 時回退 CPU）。
//! - 可選將已轉檔的 360° 照片（`.jpg`）依拍攝時間插播至時間軸並自訂停留秒數。
//! - 合併後驗證並透過 `google/spatial-media` 補寫 YouTube 360° 球面標籤。

use crate::config::{target_format_for_source_with_preset, AppConfig, OutputFormat, StitchPreset};
use crate::encoding::decode_output;
use crate::merge_encoder::{
    detect_tonemap_support, detect_video_encoder_with_probe, encoder_tuning_args,
};
use crate::process_util::command_no_window;
#[cfg(test)]
use crate::merge_encoder::select_best_encoder;
pub use crate::merge_encoder::EncoderKind;
use crate::metadata::inject_video_spatial_media;
use crate::pipeline::{build_final_output_path, ProgressUpdate};
use crate::probe::{probe_source_media, resolve_tool_path, verify_output_media, SourceMediaInfo};
use crate::scanner::parse_filename_timestamp;
use crate::staging::{commit_output_file, new_job_id, JobTempDir};
use std::fs;
use std::io::{BufRead, BufReader};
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
    pub codec_name: String,
    pub pix_fmt: String,
    pub tonemap_to_sdr: bool,
}

/// 合併完成摘要。
#[derive(Debug, Clone)]
pub struct MergeReport {
    pub item_count: usize,
    pub video_count: usize,
    pub photo_count: usize,
    pub transcoded_count: usize,
    pub encoder_used: EncoderKind,
    pub color_report: ColorConsistencyReport,
    pub output_path: PathBuf,
    pub has_spherical_metadata: Option<bool>,
}

/// 依據待拼接的來源清單，預先產生將輸出於 `output_dir` 的時間軸項目，並依拍攝時間自動排序。
///
/// 支援將 `.insv` 對應為 `.mp4`，`.insp` 依預設 `image_type` 對應為 `.jpg` 或 `.png`；
/// 同時也可直接接受已轉檔的 `.mp4` / `.jpg` / `.jpeg` / `.png`。
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
pub fn build_planned_timeline_entries(
    sources: &[PathBuf],
    output_dir: &Path,
    preset: &StitchPreset,
    include_photos: bool,
) -> Vec<CustomTimelineEntry> {
    let mut entries = Vec::new();
    for src in sources {
        let fmt = target_format_for_source_with_preset(src, preset);
        let kind = match fmt {
            OutputFormat::Mp4 => TimelineItemKind::Video,
            OutputFormat::Jpg | OutputFormat::Png => {
                if !include_photos {
                    continue;
                }
                TimelineItemKind::Photo
            }
        };
        let planned_path = build_final_output_path(output_dir, src, &fmt);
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

/// 檢查時間軸影片的 HDR / SDR 色彩空間一致性。
pub fn check_color_consistency(items: &[TimelineItem], force_sdr: bool) -> ColorConsistencyReport {
    let mut has_hdr = false;
    let mut has_sdr = false;
    for item in items {
        if item.kind != TimelineItemKind::Video {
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

    let mixed = has_hdr && has_sdr;
    let mut warnings = Vec::new();
    if mixed {
        warnings.push("偵測到 HDR 與 SDR 影片混剪，直接合併將導致色彩異常，將自動統一轉為 SDR（BT.709）。".to_string());
    } else if force_sdr && has_hdr {
        warnings.push("已啟用強制 SDR 輸出，HDR 影片將統一轉換為 SDR（BT.709）。".to_string());
    }

    ColorConsistencyReport {
        all_consistent: !mixed,
        has_hdr,
        has_sdr,
        needs_tonemap_to_sdr: mixed || (force_sdr && has_hdr),
        warnings,
    }
}

/// 依時間軸所有影片決定統一的目標輸出規格（取最大 2:1 解析度與首支有效幀率）。
pub fn determine_target_spec(items: &[TimelineItem], tonemap_to_sdr: bool) -> TargetVideoSpec {
    let mut max_w = 0u32;
    let mut max_h = 0u32;
    let mut fps = 30.0f64;
    let mut got_fps = false;

    for item in items {
        if item.kind != TimelineItemKind::Video {
            continue;
        }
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
                    got_fps = true;
                }
            }
        }
    }

    if max_w == 0 || max_h == 0 {
        max_w = 5760;
        max_h = 2880;
    }

    let codec_name = if max_w > 4096 {
        "hevc".to_string()
    } else {
        "h264".to_string()
    };

    TargetVideoSpec {
        width: max_w,
        height: max_h,
        fps,
        codec_name,
        pix_fmt: "yuv420p".to_string(),
        tonemap_to_sdr,
    }
}

/// 判斷單支影片是否需要重新轉碼以符合統一規格。
pub fn needs_transcode(info: &SourceMediaInfo, spec: &TargetVideoSpec) -> bool {
    if spec.tonemap_to_sdr && info.is_hdr() {
        return true;
    }
    let size_match = info.width == Some(spec.width) && info.height == Some(spec.height);
    let codec_match = info
        .codec_name
        .as_deref()
        .map(|c| c.eq_ignore_ascii_case(&spec.codec_name))
        .unwrap_or(false);
    let fps_match = info
        .fps
        .map(|f| (f - spec.fps).abs() < 0.15)
        .unwrap_or(true);
    let pix_match = info
        .pix_fmt
        .as_deref()
        .map(|p| {
            let lower = p.to_ascii_lowercase();
            lower == spec.pix_fmt || (spec.pix_fmt == "yuv420p" && lower == "yuvj420p")
        })
        .unwrap_or(false);
    !(size_match && codec_match && fps_match && pix_match)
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

/// 組裝 FFmpeg 影片統一轉碼參數（支援可選硬體解碼、`zscale`/`tonemap` HDR→SDR 與最佳化參數）。
pub fn build_ffmpeg_transcode_args(
    input: &Path,
    output: &Path,
    spec: &TargetVideoSpec,
    encoder: EncoderKind,
    hwaccel: Option<&str>,
    use_tonemap_filter: bool,
) -> Vec<String> {
    let mut vf = format!(
        "scale={}:{}:force_original_aspect_ratio=decrease,pad={}:{}:(ow-iw)/2:(oh-ih)/2,fps={:.3}",
        spec.width, spec.height, spec.width, spec.height, spec.fps
    );
    if spec.tonemap_to_sdr {
        if use_tonemap_filter {
            vf.push_str(",zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,tonemap=tonemap=hable:desat=0,zscale=t=bt709:m=bt709:r=tv,format=yuv420p");
        } else {
            vf.push_str(",format=yuv420p");
        }
    } else {
        vf.push_str(&format!(",format={}", spec.pix_fmt));
    }

    let mut args = vec!["-y".to_string()];
    if let Some(accel) = hwaccel {
        args.push("-hwaccel".to_string());
        args.push(accel.to_string());
    }
    args.extend([
        "-i".to_string(),
        input.to_string_lossy().into_owned(),
        "-vf".to_string(),
        vf,
        "-c:v".to_string(),
        encoder.ffmpeg_name().to_string(),
    ]);
    args.extend(encoder_tuning_args(encoder));

    if spec.tonemap_to_sdr {
        args.extend([
            "-colorspace".to_string(),
            "bt709".to_string(),
            "-color_primaries".to_string(),
            "bt709".to_string(),
            "-color_trc".to_string(),
            "bt709".to_string(),
        ]);
    }

    args.extend([
        "-c:a".to_string(),
        "aac".to_string(),
        "-ar".to_string(),
        "48000".to_string(),
        "-ac".to_string(),
        "2".to_string(),
        "-movflags".to_string(),
        "+faststart".to_string(),
        output.to_string_lossy().into_owned(),
    ]);
    args
}

/// 組裝 FFmpeg 將 360° 照片轉成固定秒數靜態影片片段的參數（含靜音立體聲音軌）。
pub fn build_ffmpeg_photo_to_clip_args(
    photo_path: &Path,
    output: &Path,
    duration_secs: f64,
    spec: &TargetVideoSpec,
    encoder: EncoderKind,
) -> Vec<String> {
    let dur = duration_secs.max(0.5);
    let vf = format!(
        "scale={}:{}:force_original_aspect_ratio=decrease,pad={}:{}:(ow-iw)/2:(oh-ih)/2,fps={:.3},format={}",
        spec.width, spec.height, spec.width, spec.height, spec.fps, spec.pix_fmt
    );
    let mut args = vec![
        "-y".to_string(),
        "-loop".to_string(),
        "1".to_string(),
        "-t".to_string(),
        format!("{dur:.2}"),
        "-i".to_string(),
        photo_path.to_string_lossy().into_owned(),
        "-f".to_string(),
        "lavfi".to_string(),
        "-t".to_string(),
        format!("{dur:.2}"),
        "-i".to_string(),
        "anullsrc=channel_layout=stereo:sample_rate=48000".to_string(),
        "-vf".to_string(),
        vf,
        "-c:v".to_string(),
        encoder.ffmpeg_name().to_string(),
    ];
    args.extend(encoder_tuning_args(encoder));
    args.extend([
        "-c:a".to_string(),
        "aac".to_string(),
        "-ar".to_string(),
        "48000".to_string(),
        "-ac".to_string(),
        "2".to_string(),
        "-shortest".to_string(),
        "-movflags".to_string(),
        "+faststart".to_string(),
        output.to_string_lossy().into_owned(),
    ]);
    args
}

/// 產生 FFmpeg concat demuxer 清單內容（跳脫單引號以相容特殊檔名）。
pub fn build_concat_list_content(segment_paths: &[PathBuf]) -> String {
    let mut out = String::new();
    for p in segment_paths {
        let normalized = p.to_string_lossy().replace('\\', "/").replace('\'', "'\\''");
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
    });
    let mut items = if let Some(ref custom) = options.custom_items {
        apply_custom_timeline(custom)
    } else {
        collect_timeline_items(&options.input_dir, options.include_photos)?
    };
    if items.is_empty() {
        return Err(format!(
            "沒有可合併的 .mp4{} 素材：{}",
            if options.include_photos { " / .jpg / .jpeg / .png" } else { "" },
            options.input_dir.display()
        ));
    }

    let video_count = items
        .iter()
        .filter(|i| i.kind == TimelineItemKind::Video)
        .count();
    let photo_count = items.len() - video_count;
    let total_steps = items.len() + 2; // 每個素材處理 + 無損拼接 + 驗證/補寫標籤

    // 探測每支影片的解析度、幀率、編碼與 HDR/SDR 資訊
    let item_count = items.len();
    for (idx, item) in items.iter_mut().enumerate() {
        if item.kind == TimelineItemKind::Video {
            let name = item.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
            on_progress(ProgressUpdate {
                stage: format!("分析素材規格 ({}/{item_count})", idx + 1),
                current_item: name,
                completed: 0,
                total: total_steps,
                fraction: 0.05 * ((idx + 1) as f32 / item_count as f32),
            });
            if let Ok(info) = probe_source_media(&config.ffprobe_path, &item.path) {
                item.media_info = Some(info);
            }
        }
    }

    let color_report = check_color_consistency(&items, options.force_sdr);
    for w in &color_report.warnings {
        log(&format!("⚠️ {w}"));
    }

    let spec = determine_target_spec(&items, color_report.needs_tonemap_to_sdr);
    let prefer_hevc = spec.codec_name == "hevc";
    let selection = detect_video_encoder_with_probe(&config.ffmpeg_path, prefer_hevc, options.prefer_gpu);
    let encoder = selection.kind;
    let hwaccel = selection.hwaccel;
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
        "🎯 目標規格：{}x{} @ {:.2}fps（{} / {}）｜編碼器：{}｜{}",
        spec.width,
        spec.height,
        spec.fps,
        spec.codec_name,
        spec.pix_fmt,
        encoder.label(),
        selection.reason
    ));

    let mut to_transcode = 0usize;
    for item in &items {
        let mark = match item.kind {
            TimelineItemKind::Photo => {
                to_transcode += 1;
                let dur = item
                    .photo_duration_override
                    .unwrap_or(options.photo_duration_secs);
                format!("照片插播 {dur:.1}s")
            }
            TimelineItemKind::Video => {
                let need = item
                    .media_info
                    .as_ref()
                    .map(|i| needs_transcode(i, &spec))
                    .unwrap_or(false);
                if need {
                    to_transcode += 1;
                    "需統一轉碼".to_string()
                } else {
                    "規格一致（免重編）".to_string()
                }
            }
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
        log(&format!(
            "[dry-run] 預計合併 {video_count} 支影片、{photo_count} 張照片 → {}",
            options.output_path.display()
        ));
        return Ok(MergeOutcome::Completed(MergeReport {
            item_count: items.len(),
            video_count,
            photo_count,
            transcoded_count: to_transcode,
            encoder_used: encoder,
            color_report,
            output_path: options.output_path.clone(),
            has_spherical_metadata: None,
        }));
    }

    let job_dir = JobTempDir::create(&config.temp_root_dir, &format!("merge_{}", new_job_id(0)))?;
    let mut segment_paths = Vec::with_capacity(items.len());
    let mut transcoded_count = 0usize;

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
        on_progress(ProgressUpdate {
            stage: format!("準備分段素材 ({}/{})", idx + 1, items.len()),
            current_item: name.clone(),
            completed: idx,
            total: total_steps,
            fraction: 0.05 + 0.75 * (idx as f32 / items.len().max(1) as f32),
        });
        match item.kind {
            TimelineItemKind::Photo => {
                let seg = job_dir.path().join(format!("seg_{idx:04}.mp4"));
                let dur = item
                    .photo_duration_override
                    .unwrap_or(options.photo_duration_secs);
                log(&format!("🖼️ [{}/{}] 照片轉為影片片段（{dur:.1}s）：{}", idx + 1, items.len(), item.path.display()));
                let args = build_ffmpeg_photo_to_clip_args(
                    &item.path,
                    &seg,
                    dur,
                    &spec,
                    encoder,
                );
                run_ffmpeg_streaming(&ffmpeg, &args, |line| {
                    log(&format!("   [FFmpeg] {line}"));
                })?;
                segment_paths.push(seg);
                transcoded_count += 1;
            }
            TimelineItemKind::Video => {
                let need = item
                    .media_info
                    .as_ref()
                    .map(|i| needs_transcode(i, &spec))
                    .unwrap_or(false);
                if need {
                    let seg = job_dir.path().join(format!("seg_{idx:04}.mp4"));
                    log(&format!("🔄 [{}/{}] 統一轉碼：{}", idx + 1, items.len(), item.path.display()));
                    let args = build_ffmpeg_transcode_args(
                        &item.path,
                        &seg,
                        &spec,
                        encoder,
                        hwaccel,
                        use_tonemap_filter,
                    );
                    if let Err(err) = run_ffmpeg_streaming(&ffmpeg, &args, |line| {
                        log(&format!("   [FFmpeg] {line}"));
                    }) {
                        if hwaccel.is_some() {
                            log(&format!("⚠️ 硬體解碼失敗，自動改以 CPU 解碼 + {} 重試：{err}", encoder.ffmpeg_name()));
                            let retry_args = build_ffmpeg_transcode_args(
                                &item.path,
                                &seg,
                                &spec,
                                encoder,
                                None,
                                use_tonemap_filter,
                            );
                            run_ffmpeg_streaming(&ffmpeg, &retry_args, |line| {
                                log(&format!("   [FFmpeg] {line}"));
                            })?;
                        } else {
                            return Err(err);
                        }
                    }
                    segment_paths.push(seg);
                    transcoded_count += 1;
                } else {
                    segment_paths.push(item.path.clone());
                }
            }
        }
        on_progress(ProgressUpdate {
            stage: format!("已完成分段 ({}/{})", idx + 1, items.len()),
            current_item: name,
            completed: idx + 1,
            total: total_steps,
            fraction: 0.05 + 0.75 * ((idx + 1) as f32 / items.len().max(1) as f32),
        });
    }

    let concat_list = job_dir.path().join("concat_list.txt");
    let list_content = build_concat_list_content(&segment_paths);
    fs::write(&concat_list, list_content)
        .map_err(|e| format!("無法寫入 concat 清單：{e}"))?;

    let staged_merged = job_dir.path().join("merged.mp4");
    on_progress(ProgressUpdate {
        stage: "無損時間軸拼接中".to_string(),
        current_item: options
            .output_path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        completed: items.len(),
        total: total_steps,
        fraction: 0.85,
    });
    log("🎬 正在執行無損時間軸拼接（純磁碟複製，不佔用 GPU 屬正常現象）...");
    let concat_args = vec![
        "-y".to_string(),
        "-f".to_string(),
        "concat".to_string(),
        "-safe".to_string(),
        "0".to_string(),
        "-i".to_string(),
        concat_list.to_string_lossy().into_owned(),
        "-c".to_string(),
        "copy".to_string(),
        "-movflags".to_string(),
        "+faststart".to_string(),
        staged_merged.to_string_lossy().into_owned(),
    ];
    run_ffmpeg_streaming(&ffmpeg, &concat_args, |line| {
        log(&format!("   [FFmpeg] {line}"));
    })?;

    on_progress(ProgressUpdate {
        stage: "驗證與補寫 360° 球面標籤".to_string(),
        current_item: options
            .output_path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        completed: items.len() + 1,
        total: total_steps,
        fraction: 0.94,
    });
    let mut spherical = None;
    if let Ok(report) = verify_output_media(&config.ffprobe_path, &staged_merged) {
        spherical = Some(report.has_spherical_metadata);
        log(&format!("🔍 合併檔驗證：{}", report.raw_summary));
    }

    if config.default_preset.inject_spatial_media && spherical != Some(true) {
        match inject_video_spatial_media(config, &staged_merged) {
            Ok(msg) => {
                log(&format!("✅ {msg}"));
                spherical = Some(true);
            }
            Err(err) => log(&format!("⚠️ YouTube 球面標籤注入警告：{err}")),
        }
    }

    let move_mode = commit_output_file(&staged_merged, &options.output_path)?;
    on_progress(ProgressUpdate {
        stage: "合併完成".to_string(),
        current_item: options
            .output_path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        completed: total_steps,
        total: total_steps,
        fraction: 1.0,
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
        encoder_used: encoder,
        color_report,
        output_path: options.output_path.clone(),
        has_spherical_metadata: spherical,
    }))
}

fn run_ffmpeg_streaming<FLog: FnMut(&str)>(
    ffmpeg_bin: &Path,
    args: &[String],
    mut on_line: FLog,
) -> Result<(), String> {
    let mut child = command_no_window(ffmpeg_bin)
        .args(args)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("啟動 ffmpeg 失敗：{e}"))?;

    let mut last_lines: Vec<String> = Vec::new();
    if let Some(stderr) = child.stderr.take() {
        let mut reader = BufReader::new(stderr);
        let mut buf = Vec::new();
        while let Ok(n) = reader.read_until(b'\n', &mut buf) {
            if n == 0 {
                break;
            }
            let text = decode_output(&buf);
            buf.clear();
            // FFmpeg 進度列常用 \r 更新；保留最後一個非空片段避免洗版
            if let Some(seg) = text
                .split('\r')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .last()
            {
                on_line(seg);
                last_lines.push(seg.to_string());
                if last_lines.len() > 20 {
                    last_lines.remove(0);
                }
            }
        }
    }

    let status = child
        .wait()
        .map_err(|e| format!("等待 ffmpeg 結束失敗：{e}"))?;
    if !status.success() {
        return Err(format!(
            "ffmpeg 執行失敗（code={:?}）：{}",
            status.code(),
            last_lines.join("\n")
        ));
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
        let list = build_concat_list_content(&[
            PathBuf::from(r"C:\tmp\seg_0000.mp4"),
            PathBuf::from("C:/tmp/it's_clip.mp4"),
        ]);
        assert!(list.contains("file 'C:/tmp/seg_0000.mp4'"));
        assert!(list.contains("file 'C:/tmp/it'\\''s_clip.mp4'"));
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
            codec_name: "hevc".to_string(),
            pix_fmt: "yuv420p".to_string(),
            tonemap_to_sdr: true,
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
            },
            0.0,
            0.70,
            "階段 1/2 拼接轉檔",
        );
        assert!((p1.fraction - 0.70).abs() < 1e-5);

        let p2 = crate::pipeline::remap_progress(
            ProgressUpdate {
                stage: "拼接中".to_string(),
                current_item: "merged.mp4".to_string(),
                completed: 1,
                total: 2,
                fraction: 0.5,
            },
            0.70,
            1.00,
            "階段 2/2 時間軸合併",
        );
        assert!((p2.fraction - 0.85).abs() < 1e-5);
    }
}
