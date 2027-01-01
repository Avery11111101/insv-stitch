//! 多檔時間軸合併模組。
//!
//! 支援：
//! - 依拍攝時間先後順序合併多段已轉檔的 360° `.mp4`。
//! - HDR / SDR 混剪色彩一致性檢查，並支援強制統一轉為 SDR（BT.709 / `yuv420p`）。
//! - 跨規格影片自動統一轉碼（GPU 硬體編碼器優先偵測，無可用 GPU 時回退 CPU）。
//! - 可選將已轉檔的 360° 照片（`.jpg`）依拍攝時間插播至時間軸並自訂停留秒數。
//! - 合併後驗證並透過 `google/spatial-media` 補寫 YouTube 360° 球面標籤。

use crate::config::AppConfig;
use crate::encoding::decode_output;
use crate::metadata::inject_video_spatial_media;
use crate::pipeline::ProgressUpdate;
use crate::probe::{probe_source_media, resolve_tool_path, verify_output_media, SourceMediaInfo};
use crate::scanner::parse_filename_timestamp;
use crate::staging::{commit_output_file, new_job_id, JobTempDir};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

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
}

/// HDR / SDR 色彩一致性檢查結果。
#[derive(Debug, Clone, Default)]
pub struct ColorConsistencyReport {
    pub all_consistent: bool,
    pub has_hdr: bool,
    pub has_sdr: bool,
    pub needs_tonemap_to_sdr: bool,
    pub warnings: Vec<String>,
}

/// 可用編碼器類型（優先 GPU，無則回退 CPU）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncoderKind {
    NvencHevc,
    AmfHevc,
    QsvHevc,
    VideoToolboxHevc,
    NvencH264,
    AmfH264,
    QsvH264,
    VideoToolboxH264,
    Libx265,
    Libx264,
}

impl EncoderKind {
    pub fn ffmpeg_name(self) -> &'static str {
        match self {
            EncoderKind::NvencHevc => "hevc_nvenc",
            EncoderKind::AmfHevc => "hevc_amf",
            EncoderKind::QsvHevc => "hevc_qsv",
            EncoderKind::VideoToolboxHevc => "hevc_videotoolbox",
            EncoderKind::NvencH264 => "h264_nvenc",
            EncoderKind::AmfH264 => "h264_amf",
            EncoderKind::QsvH264 => "h264_qsv",
            EncoderKind::VideoToolboxH264 => "h264_videotoolbox",
            EncoderKind::Libx265 => "libx265",
            EncoderKind::Libx264 => "libx264",
        }
    }

    pub fn is_gpu(self) -> bool {
        !matches!(self, EncoderKind::Libx265 | EncoderKind::Libx264)
    }

    pub fn label(self) -> String {
        let mode = if self.is_gpu() { "GPU 硬體加速" } else { "CPU 回退" };
        format!("{}（{mode}）", self.ffmpeg_name())
    }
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

/// 從 `ffmpeg -encoders` 輸出選擇最佳編碼器（GPU 優先，無則回退 CPU）。
pub fn select_best_encoder(encoders_text: &str, prefer_hevc: bool, prefer_gpu: bool) -> EncoderKind {
    let has = |name: &str| encoders_text.contains(name);
    if prefer_gpu {
        if prefer_hevc {
            if has("hevc_videotoolbox") {
                return EncoderKind::VideoToolboxHevc;
            }
            if has("hevc_nvenc") {
                return EncoderKind::NvencHevc;
            }
            if has("hevc_amf") {
                return EncoderKind::AmfHevc;
            }
            if has("hevc_qsv") {
                return EncoderKind::QsvHevc;
            }
        } else {
            if has("h264_videotoolbox") {
                return EncoderKind::VideoToolboxH264;
            }
            if has("h264_nvenc") {
                return EncoderKind::NvencH264;
            }
            if has("h264_amf") {
                return EncoderKind::AmfH264;
            }
            if has("h264_qsv") {
                return EncoderKind::QsvH264;
            }
        }
    }
    if prefer_hevc && has("libx265") {
        EncoderKind::Libx265
    } else if has("libx264") {
        EncoderKind::Libx264
    } else if prefer_hevc {
        EncoderKind::Libx265
    } else {
        EncoderKind::Libx264
    }
}

/// 偵測目前系統 `ffmpeg` 支援的最佳編碼器。
pub fn detect_video_encoder(ffmpeg_bin: &str, prefer_hevc: bool, prefer_gpu: bool) -> EncoderKind {
    let resolved = resolve_tool_path(ffmpeg_bin);
    let output = Command::new(&resolved)
        .args(["-hide_banner", "-encoders"])
        .output();
    match output {
        Ok(out) if out.status.success() => {
            let text = decode_output(&out.stdout);
            select_best_encoder(&text, prefer_hevc, prefer_gpu)
        }
        _ => {
            if prefer_hevc {
                EncoderKind::Libx265
            } else {
                EncoderKind::Libx264
            }
        }
    }
}

/// 掃描指定目錄內已轉檔的 `.mp4`（及選用 `.jpg` / `.jpeg`），依拍攝時間排序。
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
            Some("jpg") | Some("jpeg") if include_photos => TimelineItemKind::Photo,
            _ => continue,
        };
        let timestamp = parse_filename_timestamp(&path);
        items.push(TimelineItem {
            path,
            kind,
            timestamp,
            media_info: None,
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

/// 組裝 FFmpeg 影片統一轉碼參數。
pub fn build_ffmpeg_transcode_args(
    input: &Path,
    output: &Path,
    spec: &TargetVideoSpec,
    encoder: EncoderKind,
) -> Vec<String> {
    let mut vf = format!(
        "scale={}:{}:force_original_aspect_ratio=decrease,pad={}:{}:(ow-iw)/2:(oh-ih)/2,fps={:.3}",
        spec.width, spec.height, spec.width, spec.height, spec.fps
    );
    if spec.tonemap_to_sdr {
        vf.push_str(",format=yuv420p");
    } else {
        vf.push_str(&format!(",format={}", spec.pix_fmt));
    }

    let mut args = vec![
        "-y".to_string(),
        "-i".to_string(),
        input.to_string_lossy().into_owned(),
        "-vf".to_string(),
        vf,
        "-c:v".to_string(),
        encoder.ffmpeg_name().to_string(),
    ];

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
    vec![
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
    ]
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
    mut log: F,
    mut on_progress: FProg,
) -> Result<MergeReport, String>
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
    let mut items = collect_timeline_items(&options.input_dir, options.include_photos)?;
    if items.is_empty() {
        return Err(format!(
            "目錄內找不到可合併的 .mp4{} 素材：{}",
            if options.include_photos { " / .jpg" } else { "" },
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
    let encoder = detect_video_encoder(&config.ffmpeg_path, prefer_hevc, options.prefer_gpu);
    log(&format!(
        "🎯 目標規格：{}x{} @ {:.2}fps（{} / {}）｜編碼器：{}",
        spec.width,
        spec.height,
        spec.fps,
        spec.codec_name,
        spec.pix_fmt,
        encoder.label()
    ));

    let mut to_transcode = 0usize;
    for item in &items {
        let mark = match item.kind {
            TimelineItemKind::Photo => {
                to_transcode += 1;
                format!("照片插播 {:.1}s", options.photo_duration_secs)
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
        return Ok(MergeReport {
            item_count: items.len(),
            video_count,
            photo_count,
            transcoded_count: to_transcode,
            encoder_used: encoder,
            color_report,
            output_path: options.output_path.clone(),
            has_spherical_metadata: None,
        });
    }

    let job_dir = JobTempDir::create(&config.temp_root_dir, &format!("merge_{}", new_job_id(0)))?;
    let ffmpeg = resolve_tool_path(&config.ffmpeg_path);
    let mut segment_paths = Vec::with_capacity(items.len());
    let mut transcoded_count = 0usize;

    for (idx, item) in items.iter().enumerate() {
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
                log(&format!("🖼️ [{}/{}] 照片轉為影片片段：{}", idx + 1, items.len(), item.path.display()));
                let args = build_ffmpeg_photo_to_clip_args(
                    &item.path,
                    &seg,
                    options.photo_duration_secs,
                    &spec,
                    encoder,
                );
                run_ffmpeg(&ffmpeg, &args)?;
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
                    let args = build_ffmpeg_transcode_args(&item.path, &seg, &spec, encoder);
                    run_ffmpeg(&ffmpeg, &args)?;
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
    log("🎬 正在執行無損時間軸拼接...");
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
    run_ffmpeg(&ffmpeg, &concat_args)?;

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

    Ok(MergeReport {
        item_count: items.len(),
        video_count,
        photo_count,
        transcoded_count,
        encoder_used: encoder,
        color_report,
        output_path: options.output_path.clone(),
        has_spherical_metadata: spherical,
    })
}

fn run_ffmpeg(ffmpeg_bin: &Path, args: &[String]) -> Result<(), String> {
    let output = Command::new(ffmpeg_bin)
        .args(args)
        .output()
        .map_err(|e| format!("啟動 ffmpeg 失敗：{e}"))?;
    if !output.status.success() {
        let stderr = decode_output(&output.stderr);
        return Err(format!(
            "ffmpeg 執行失敗（code={:?}）：{stderr}",
            output.status.code()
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
            },
            TimelineItem {
                path: PathBuf::from("VID_20270101_110000.mp4"),
                kind: TimelineItemKind::Video,
                timestamp: Some("20270101_110000".to_string()),
                media_info: Some(sdr_info),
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
            },
            TimelineItem {
                path: PathBuf::from("b.mp4"),
                kind: TimelineItemKind::Video,
                timestamp: None,
                media_info: Some(sdr_57k.clone()),
            },
        ];
        let spec = determine_target_spec(&items, false);
        assert_eq!(spec.width, 5760);
        assert_eq!(spec.height, 2880);
        assert_eq!(spec.codec_name, "hevc");
        assert!(needs_transcode(&sdr_4k, &spec));
        assert!(!needs_transcode(&sdr_57k, &spec));
    }
}
