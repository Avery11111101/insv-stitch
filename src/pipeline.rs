//! 四層轉檔管線編排。
//!
//! 1. 來源層：ASCII 路徑直讀（SD 卡免複製）；中文路徑改用 `hard_link`。
//! 2. 探測與拼接層：依原素材解析度自動換算 2:1 尺寸，呼叫 `MediaSDKTest.exe` 寫入純 ASCII 暫存目錄。
//! 3. 中繼資料與驗證層：複製相機資訊（型號、光圈、建立時間等）、照片寫入 `GPano`、影片透過 `google/spatial-media` 注入球面標籤，並以 `ffprobe` 驗證。
//! 4. 回寫清理層：同磁碟機 `rename` 移回中文專案目錄，離開作用域自動清理 `job_*`。

use crate::config::{
    estimate_output_bytes, target_format_for_source_with_preset, AppConfig, OutputFormat,
    StitchPreset,
};
use crate::metadata::{
    inject_video_spatial_media, parse_size_pair, sync_photo_metadata, sync_video_camera_metadata,
};
use crate::probe::{probe_source_media, verify_output_media};
use crate::sdk::{
    build_sdk_args, probe_sdk_capabilities, run_sdk_stitch_streaming, validate_sdk_command,
    SdkCapabilities,
};
use crate::staging::{
    clean_orphan_jobs, commit_output_file, get_free_space_bytes, new_job_id, prepare_input_path,
    JobTempDir,
};
use crate::state::StateStore;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// 批次轉檔執行結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BatchOutcome {
    Completed,
    Paused { completed: usize, remaining: usize },
}

/// 即時進度回報資訊（供 GUI 進度條與預估剩餘時間使用）。
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
#[derive(Debug, Clone)]
pub struct ProgressUpdate {
    pub stage: String,
    pub current_item: String,
    pub completed: usize,
    pub total: usize,
    pub fraction: f32,
}

/// 執行批次轉檔任務（支援 `dry_run` 預覽命令列而不實際轉檔）。
pub fn run_batch(
    config: &AppConfig,
    preset: &StitchPreset,
    sources: &[PathBuf],
    dry_run: bool,
) -> Result<(), String> {
    run_batch_with_progress(
        config,
        preset,
        sources,
        dry_run,
        |line| println!("{line}"),
        |_| {},
    )
}

/// 執行批次轉檔任務，並即時回報日誌與進度。
pub fn run_batch_with_progress<FLog, FProg>(
    config: &AppConfig,
    preset: &StitchPreset,
    sources: &[PathBuf],
    dry_run: bool,
    on_log: FLog,
    on_progress: FProg,
) -> Result<(), String>
where
    FLog: FnMut(&str),
    FProg: FnMut(ProgressUpdate),
{
    run_batch_with_control(config, preset, sources, dry_run, None, on_log, on_progress)?;
    Ok(())
}

/// 執行批次轉檔任務，支援即時進度回報與中途暫停（已完成的檔案會保留並寫入 `state.json`，下次可自動續傳）。
pub fn run_batch_with_control<FLog, FProg>(
    config: &AppConfig,
    preset: &StitchPreset,
    sources: &[PathBuf],
    dry_run: bool,
    pause_flag: Option<&AtomicBool>,
    mut on_log: FLog,
    mut on_progress: FProg,
) -> Result<BatchOutcome, String>
where
    FLog: FnMut(&str),
    FProg: FnMut(ProgressUpdate),
{
    let total = sources.len();
    on_progress(ProgressUpdate {
        stage: "檢查環境與暫存".to_string(),
        current_item: String::new(),
        completed: 0,
        total,
        fraction: 0.0,
    });

    let cleaned = clean_orphan_jobs(&config.temp_root_dir)?;
    if cleaned > 0 {
        on_log(&format!("🧹 啟動時已清除 {cleaned} 個孤兒暫存資料夾。"));
    }

    if let Some(free) = get_free_space_bytes(&config.temp_root_dir) {
        let free_gb = free as f64 / (1024.0 * 1024.0 * 1024.0);
        on_log(&format!("💾 暫存磁碟可用空間：{free_gb:.1} GiB"));
        if !dry_run && free < config.min_free_space_bytes {
            let need_gb = config.min_free_space_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
            return Err(format!(
                "可用空間不足（需至少 {need_gb:.1} GiB，目前僅 {free_gb:.1} GiB）"
            ));
        }
    }

    let mut state = StateStore::load_or_empty(&config.state_file_path)?;

    let sdk_caps = match probe_sdk_capabilities(&config.sdk_exe_path) {
        Ok(caps) => {
            on_log(&format!(
                "🔍 SDK 指令能力驗證：-enable_10bit={}｜HDR 旗標={}｜Dolby Vision 旗標={}",
                if caps.supports_10bit { "✅" } else { "⚠️ 不支援" },
                caps.hdr_flag.as_deref().unwrap_or("無"),
                caps.dolby_vision_flag.as_deref().unwrap_or("無"),
            ));
            Some(caps)
        }
        Err(err) => {
            on_log(&format!("⚠️ 無法執行 SDK 指令能力驗證（將於執行前再檢查）：{err}"));
            None
        }
    };

    for (idx, source) in sources.iter().enumerate() {
        if pause_flag
            .map(|f| f.load(Ordering::Relaxed))
            .unwrap_or(false)
        {
            let mut remaining = 0usize;
            for rest in &sources[idx..] {
                let r_key = rest.to_string_lossy().into_owned();
                if !state.is_completed(&r_key) {
                    let r_fmt = target_format_for_source_with_preset(rest, preset);
                    let r_out = build_final_output_path(&config.output_dir, rest, &r_fmt);
                    state.mark_pending(&r_key, &r_out);
                    remaining += 1;
                }
            }
            state.save(&config.state_file_path)?;
            on_log(&format!(
                "⏸️ 已暫停轉檔：已完成 {idx}/{total}，剩餘 {remaining} 筆已記錄為待續傳，下次開始將自動跳過已完成項目。"
            ));
            return Ok(BatchOutcome::Paused {
                completed: idx,
                remaining,
            });
        }

        let file_name = source
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let key = source.to_string_lossy().into_owned();
        if state.is_completed(&key) {
            on_log(&format!("⏭️ 略過已完成：{}", source.display()));
            let done = idx + 1;
            on_progress(ProgressUpdate {
                stage: format!("略過已完成 ({done}/{total})"),
                current_item: file_name,
                completed: done,
                total,
                fraction: if total > 0 { done as f32 / total as f32 } else { 1.0 },
            });
            continue;
        }

        let target_format = target_format_for_source_with_preset(source, preset);
        let final_output = build_final_output_path(&config.output_dir, source, &target_format);
        on_log(&format!("▶️ [{}/{}] 處理：{}", idx + 1, total, source.display()));
        on_progress(ProgressUpdate {
            stage: if dry_run {
                format!("預覽分析中 ({}/{total})", idx + 1)
            } else {
                format!("拼接轉檔中 ({}/{total})", idx + 1)
            },
            current_item: file_name.clone(),
            completed: idx,
            total,
            fraction: if total > 0 { idx as f32 / total as f32 } else { 0.0 },
        });

        let auto_size = if preset.output_size.is_none() {
            match probe_source_media(&config.ffprobe_path, source) {
                Ok(info) => {
                    if let (Some(w), Some(h)) = (info.width, info.height) {
                        let mut line = format!("   原始解析度：{w}x{h}");
                        if let Some(secs) = info.duration_secs {
                            line.push_str(&format!("｜時長：{secs:.2} 秒"));
                        }
                        if let Some(ref ct) = info.creation_time {
                            line.push_str(&format!("｜建立時間：{ct}"));
                        }
                        if let Some(ref color) = info.color_summary() {
                            line.push_str(&format!("｜色彩：{color}"));
                        }
                        on_log(&line);
                    }
                    if let Some(ref sz) = info.equirectangular_size {
                        on_log(&format!("   自動偵測原畫質對應全景尺寸：{sz}"));
                    }
                    info.equirectangular_size
                }
                Err(err) => {
                    on_log(&format!("   ⚠️ 無法自動探測原素材尺寸，改用 SDK 預設：{err}"));
                    None
                }
            }
        } else {
            None
        };

        if dry_run {
            let fake_out = config
                .temp_root_dir
                .join("job_dryrun")
                .join(format!("output.{}", target_format.extension()));
            let raw_args = build_sdk_args(
                config,
                preset,
                &target_format,
                auto_size.as_deref(),
                source,
                &fake_out,
            );
            let final_args = if let Some(ref caps) = sdk_caps {
                let check = validate_sdk_command(caps, preset, &target_format, &raw_args);
                if !check.unsupported_flags.is_empty() {
                    on_log(&format!(
                        "   ⚠️ 以下指令／旗標無法於目前 SDK 執行：{}",
                        check.unsupported_flags.join(", ")
                    ));
                }
                for warn in &check.warnings {
                    on_log(&format!("   ⚠️ {warn}"));
                }
                check.effective_args
            } else {
                raw_args
            };
            on_log(&format!(
                "   [模擬預覽] {} {}",
                config.sdk_exe_path.display(),
                final_args.join(" ")
            ));
            on_log(&format!("   [模擬預覽] 預期搬移至：{}", final_output.display()));
            let done = idx + 1;
            on_progress(ProgressUpdate {
                stage: format!("預覽分析完成 ({done}/{total})"),
                current_item: file_name,
                completed: done,
                total,
                fraction: if total > 0 { done as f32 / total as f32 } else { 1.0 },
            });
            continue;
        }

        let job_id = new_job_id(idx);
        let result = process_single_file(
            config,
            preset,
            &target_format,
            auto_size.as_deref(),
            sdk_caps.as_ref(),
            source,
            &final_output,
            &job_id,
            &mut on_log,
        );
        match result {
            Ok(spherical) => {
                on_log(&format!("✅ 完成：{}", final_output.display()));
                state.mark_completed(&key, &final_output, spherical);
            }
            Err(err) => {
                on_log(&format!("❌ 失敗：{} -> {err}", source.display()));
                state.mark_failed(&key, &final_output, err);
            }
        }
        state.save(&config.state_file_path)?;

        let done = idx + 1;
        on_progress(ProgressUpdate {
            stage: if done < total {
                format!("已完成 {done}/{total}")
            } else {
                "全部處理完成".to_string()
            },
            current_item: file_name,
            completed: done,
            total,
            fraction: if total > 0 { done as f32 / total as f32 } else { 1.0 },
        });
    }

    Ok(BatchOutcome::Completed)
}

fn process_single_file<FLog: FnMut(&str)>(
    config: &AppConfig,
    preset: &StitchPreset,
    target_format: &OutputFormat,
    resolved_output_size: Option<&str>,
    sdk_caps: Option<&SdkCapabilities>,
    source: &Path,
    final_output: &Path,
    job_id: &str,
    on_log: &mut FLog,
) -> Result<Option<bool>, String> {
    let job_dir = JobTempDir::create(&config.temp_root_dir, job_id)?;
    let (staged_input, input_mode) = prepare_input_path(source, job_dir.path())?;
    let staged_output = job_dir
        .path()
        .join(format!("output.{}", target_format.extension()));

    on_log(&format!("   輸入模式：{input_mode}"));
    let raw_args = build_sdk_args(
        config,
        preset,
        target_format,
        resolved_output_size,
        &staged_input,
        &staged_output,
    );
    let effective_args = if let Some(caps) = sdk_caps {
        let check = validate_sdk_command(caps, preset, target_format, &raw_args);
        for warn in &check.warnings {
            on_log(&format!("   ⚠️ {warn}"));
        }
        check.effective_args
    } else {
        raw_args
    };
    run_sdk_stitch_streaming(config, &effective_args, |line| {
        on_log(&format!("   [SDK] {line}"));
    })?;

    if preset.preserve_camera_metadata {
        match target_format {
            OutputFormat::Jpg | OutputFormat::Png => {
                let pano_size = resolved_output_size
                    .or(preset.output_size.as_deref())
                    .and_then(parse_size_pair);
                match sync_photo_metadata(&config.exiftool_path, source, &staged_output, pano_size) {
                    Ok(()) => on_log("   ✅ 已複製相機 EXIF 並寫入 GPano 360° 全景標籤"),
                    Err(err) => on_log(&format!("   ⚠️ 照片中繼資料補寫警告：{err}")),
                }
            }
            OutputFormat::Mp4 => {
                match sync_video_camera_metadata(&config.exiftool_path, source, &staged_output) {
                    Ok(()) => on_log("   ✅ 已複製影片建立時間與可用相機標籤"),
                    Err(err) => on_log(&format!("   ⚠️ 影片中繼資料補寫警告：{err}")),
                }
            }
        }
    }

    let mut spherical = None;
    if *target_format == OutputFormat::Mp4 {
        match verify_output_media(&config.ffprobe_path, &staged_output) {
            Ok(report) => {
                on_log(&format!("   驗證：{}", report.raw_summary));
                if let Some(ref color) = report.color_summary {
                    on_log(&format!("   輸出色彩：{color}"));
                }
                if let Some(secs) = report.duration_secs {
                    let est = estimate_output_bytes(preset.bitrate_bps, secs);
                    if est > 0 {
                        let est_mb = est as f64 / (1024.0 * 1024.0);
                        on_log(&format!("   時長：{secs:.1} 秒｜依設定碼率預估：{est_mb:.1} MiB"));
                    } else {
                        on_log(&format!("   時長：{secs:.1} 秒"));
                    }
                }
                spherical = Some(report.has_spherical_metadata);
            }
            Err(err) => {
                on_log(&format!("   ⚠️ ffprobe 驗證警告：{err}"));
            }
        }

        // 若 SDK 輸出缺少 360° 球面標籤，才呼叫 google/spatial-media 補寫（僅 Spherical）。
        if preset.inject_spatial_media && spherical != Some(true) {
            match inject_video_spatial_media(config, &staged_output) {
                Ok(msg) => {
                    on_log(&format!("   ✅ {msg}"));
                    spherical = Some(true);
                }
                Err(err) => on_log(&format!("   ⚠️ YouTube 球面標籤注入警告：{err}")),
            }
        }
    } else if preset.preserve_camera_metadata {
        spherical = Some(true);
    }

    let move_mode = commit_output_file(&staged_output, final_output)?;
    on_log(&format!("   回寫模式：{move_mode}"));
    Ok(spherical)
}

/// 將子階段的進度（0.0～1.0）線性映射到總進度區間 `[start, end]`。
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
pub fn remap_progress(
    p: ProgressUpdate,
    start: f32,
    end: f32,
    stage_prefix: &str,
) -> ProgressUpdate {
    let clamped = p.fraction.clamp(0.0, 1.0);
    let mapped = start + (end - start) * clamped;
    let stage = if p.stage.is_empty() {
        stage_prefix.to_string()
    } else {
        format!("{stage_prefix}｜{}", p.stage)
    };
    ProgressUpdate {
        stage,
        current_item: p.current_item,
        completed: p.completed,
        total: p.total,
        fraction: mapped.clamp(0.0, 1.0),
    }
}

pub fn build_final_output_path(output_dir: &Path, source: &Path, target_format: &OutputFormat) -> PathBuf {
    let stem = source
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("stitched");
    output_dir.join(format!("{stem}.{}", target_format.extension()))
}
