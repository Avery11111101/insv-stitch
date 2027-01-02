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
use crate::ffmpeg_rules::build_remux_genpts_repair_args;
use crate::media_verify::verify_video_timeline_integrity;
use crate::metadata::{
    inject_video_spatial_media, parse_size_pair, sync_photo_metadata, sync_video_camera_metadata,
};
use crate::probe::{probe_source_media, resolve_tool_path, verify_output_media};
use crate::process_util::command_no_window;
use crate::sdk::{
    build_sdk_args, probe_sdk_capabilities, run_sdk_stitch_with_progress, validate_sdk_command,
    SdkCapabilities,
};
use crate::staging::{
    clean_orphan_jobs, commit_output_file, get_free_space_bytes, new_job_id, prepare_input_path,
    JobTempDir,
};
use crate::state::StateStore;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// 批次轉檔完成統計摘要。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BatchSummary {
    pub total: usize,
    pub succeeded: usize,
    pub skipped: usize,
    pub failed: Vec<(PathBuf, String)>,
}

/// 批次轉檔執行結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BatchOutcome {
    Completed(BatchSummary),
    Paused { completed: usize, remaining: usize },
}

/// 即時進度回報資訊（供 GUI 總進度條、細項進度預覽與預估剩餘時間使用）。
#[cfg_attr(not(feature = "gui"), allow(dead_code))]
#[derive(Debug, Clone)]
pub struct ProgressUpdate {
    pub stage: String,
    pub current_item: String,
    pub completed: usize,
    pub total: usize,
    /// 整體進度（0.0..=1.0），已納入當前檔案／分段的細項進度。
    pub fraction: f32,
    /// 當前單檔（Insta360 SDK）或單段（FFmpeg）的細項進度（0.0..=1.0）。
    pub sub_fraction: Option<f32>,
    /// 由 SDK 或 FFmpeg 輸出即時解析出的細項狀態文字。
    pub detail: String,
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
        sub_fraction: None,
        detail: String::new(),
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

    let planned_outputs = plan_unique_output_paths(&config.output_dir, sources, preset);
    let mut summary = BatchSummary {
        total,
        ..Default::default()
    };

    for (idx, source) in sources.iter().enumerate() {
        if pause_flag
            .map(|f| f.load(Ordering::Relaxed))
            .unwrap_or(false)
        {
            let mut remaining = 0usize;
            for (r_offset, rest) in sources[idx..].iter().enumerate() {
                let r_key = rest.to_string_lossy().into_owned();
                let r_out = &planned_outputs[idx + r_offset];
                if !is_completed_and_valid(&state, &r_key, r_out) {
                    state.mark_pending(&r_key, r_out);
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
        let target_format = target_format_for_source_with_preset(source, preset);
        let final_output = planned_outputs[idx].clone();

        if state.is_completed(&key) {
            if is_non_empty_file(&final_output) {
                on_log(&format!(
                    "⏭️ 略過已完成（已驗證檔案存在）：{}",
                    final_output.display()
                ));
                summary.skipped += 1;
                let done = idx + 1;
                on_progress(ProgressUpdate {
                    stage: format!("略過已完成 ({done}/{total})"),
                    current_item: file_name,
                    completed: done,
                    total,
                    fraction: if total > 0 { done as f32 / total as f32 } else { 1.0 },
                    sub_fraction: Some(1.0),
                    detail: "已驗證輸出檔存在，略過重算".to_string(),
                });
                continue;
            }
            on_log(&format!(
                "🔄 狀態檔標記已完成，但目標輸出不存在或格式已變更（預期 {}），將重新轉檔。",
                final_output.display()
            ));
        }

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
            sub_fraction: Some(0.0),
            detail: if dry_run {
                "分析媒體參數...".to_string()
            } else {
                "準備啟動 Insta360 SDK...".to_string()
            },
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
            summary.succeeded += 1;
            let done = idx + 1;
            on_progress(ProgressUpdate {
                stage: format!("預覽分析完成 ({done}/{total})"),
                current_item: file_name,
                completed: done,
                total,
                fraction: if total > 0 { done as f32 / total as f32 } else { 1.0 },
                sub_fraction: Some(1.0),
                detail: "模擬預覽完成".to_string(),
            });
            continue;
        }

        let job_id = new_job_id(idx);
        let stage_label = format!("拼接轉檔中 ({}/{total})", idx + 1);
        let result = process_single_file_with_fallback(
            config,
            preset,
            &target_format,
            auto_size.as_deref(),
            sdk_caps.as_ref(),
            source,
            &final_output,
            &job_id,
            &mut on_log,
            &mut |sub_frac, detail| {
                let item_frac = sub_frac.unwrap_or(0.0).clamp(0.0, 1.0);
                let overall = if total > 0 {
                    ((idx as f32) + item_frac) / (total as f32)
                } else {
                    item_frac
                };
                on_progress(ProgressUpdate {
                    stage: stage_label.clone(),
                    current_item: file_name.clone(),
                    completed: idx,
                    total,
                    fraction: overall.clamp(0.0, 1.0),
                    sub_fraction: sub_frac,
                    detail,
                });
            },
        );
        match result {
            Ok((actual_output, spherical)) => {
                on_log(&format!("✅ 完成：{}", actual_output.display()));
                state.mark_completed(&key, &actual_output, spherical);
                summary.succeeded += 1;
            }
            Err(err) => {
                on_log(&format!("❌ 失敗：{} -> {err}", source.display()));
                state.mark_failed(&key, &final_output, err.clone());
                summary.failed.push((source.clone(), err));
            }
        }
        state.save(&config.state_file_path)?;

        let done = idx + 1;
        on_progress(ProgressUpdate {
            stage: if done < total {
                format!("已完成 {done}/{total}")
            } else if summary.failed.is_empty() {
                "全部處理完成".to_string()
            } else {
                format!("處理結束（{} 筆失敗）", summary.failed.len())
            },
            current_item: file_name,
            completed: done,
            total,
            fraction: if total > 0 { done as f32 / total as f32 } else { 1.0 },
            sub_fraction: Some(1.0),
            detail: String::new(),
        });
    }

    if summary.failed.is_empty() {
        on_log(&format!(
            "📊 批次拼接統計：總計 {}｜新完成 {}｜沿用已完成 {}｜失敗 0",
            summary.total, summary.succeeded, summary.skipped
        ));
    } else {
        on_log(&format!(
            "⚠️ 批次拼接統計：總計 {}｜新完成 {}｜沿用已完成 {}｜失敗 {}（下列素材未成功產出）：",
            summary.total,
            summary.succeeded,
            summary.skipped,
            summary.failed.len()
        ));
        for (failed_src, reason) in &summary.failed {
            let short = reason.lines().next().unwrap_or(reason);
            on_log(&format!("   - {}：{short}", failed_src.display()));
        }
    }

    Ok(BatchOutcome::Completed(summary))
}

/// 執行單檔拼接，並在特定可救援情況下自動容錯（例如照片 PNG 失敗時自動降級 JPG 重試，
/// 或 MediaSDK 輸出副檔名不同時於暫存目錄自動回收）。
#[allow(clippy::too_many_arguments)]
fn process_single_file_with_fallback<FLog: FnMut(&str), FSub: FnMut(Option<f32>, String)>(
    config: &AppConfig,
    preset: &StitchPreset,
    target_format: &OutputFormat,
    resolved_output_size: Option<&str>,
    sdk_caps: Option<&SdkCapabilities>,
    source: &Path,
    final_output: &Path,
    job_id: &str,
    on_log: &mut FLog,
    on_sub_progress: &mut FSub,
) -> Result<(PathBuf, Option<bool>), String> {
    match process_single_file(
        config,
        preset,
        target_format,
        resolved_output_size,
        sdk_caps,
        source,
        final_output,
        job_id,
        on_log,
        on_sub_progress,
    ) {
        Ok(res) => Ok(res),
        Err(first_err) if *target_format == OutputFormat::Png => {
            on_log(&format!(
                "   ⚠️ PNG 匯出失敗，自動降級改以 JPG 重試此照片（原錯誤：{}）",
                first_err.lines().next().unwrap_or(&first_err)
            ));
            let jpg_output = final_output.with_extension("jpg");
            let retry_job_id = format!("{job_id}_jpg");
            process_single_file(
                config,
                preset,
                &OutputFormat::Jpg,
                resolved_output_size,
                sdk_caps,
                source,
                &jpg_output,
                &retry_job_id,
                on_log,
                on_sub_progress,
            )
            .map_err(|retry_err| format!("PNG 失敗（{first_err}）；降級 JPG 重試亦失敗（{retry_err}）"))
        }
        Err(err) => Err(err),
    }
}

#[allow(clippy::too_many_arguments)]
fn process_single_file<FLog: FnMut(&str), FSub: FnMut(Option<f32>, String)>(
    config: &AppConfig,
    preset: &StitchPreset,
    target_format: &OutputFormat,
    resolved_output_size: Option<&str>,
    sdk_caps: Option<&SdkCapabilities>,
    source: &Path,
    final_output: &Path,
    job_id: &str,
    on_log: &mut FLog,
    on_sub_progress: &mut FSub,
) -> Result<(PathBuf, Option<bool>), String> {
    let job_dir = JobTempDir::create(&config.temp_root_dir, job_id)?;
    let (staged_input, input_mode) = prepare_input_path(source, job_dir.path())?;
    let expected_staged = job_dir
        .path()
        .join(format!("output.{}", target_format.extension()));

    on_log(&format!("   輸入模式：{input_mode}"));
    let raw_args = build_sdk_args(
        config,
        preset,
        target_format,
        resolved_output_size,
        &staged_input,
        &expected_staged,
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

    if matches!(*target_format, OutputFormat::Jpg | OutputFormat::Png) {
        on_sub_progress(None, "Insta360 SDK 同步拼接 360° 照片中...".to_string());
    } else {
        on_sub_progress(Some(0.0), "Insta360 SDK 初始化中...".to_string());
    }

    let mut latest_sdk_frac: Option<f32> = None;
    run_sdk_stitch_with_progress(
        config,
        &effective_args,
        |line| {
            on_log(&format!("   [SDK] {line}"));
        },
        |prog, detail_opt| {
            if let Some(p) = prog {
                let f = p.fraction();
                latest_sdk_frac = Some(f);
                // 保留最後 5% 給中繼資料與驗證階段，避免進度條卡在 100% 卻還在補寫標籤
                on_sub_progress(Some(f * 0.95), detail_opt.unwrap_or_else(|| p.format_detail()));
            } else if let Some(detail) = detail_opt {
                on_sub_progress(latest_sdk_frac.map(|f| f * 0.95), detail);
            }
        },
    )?;

    // 若預期檔名不存在，檢查暫存目錄是否有 SDK 寫出的其他非空輸出檔（如副檔名差異）
    let (staged_output, actual_final_output, actual_format) = if is_non_empty_file(&expected_staged)
    {
        (
            expected_staged,
            final_output.to_path_buf(),
            target_format.clone(),
        )
    } else if let Some(discovered) = discover_sdk_output_in_job_dir(job_dir.path()) {
        let ext = discovered
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or(target_format.extension())
            .to_ascii_lowercase();
        let resolved_fmt = match ext.as_str() {
            "jpg" | "jpeg" => OutputFormat::Jpg,
            "png" => OutputFormat::Png,
            "mp4" => OutputFormat::Mp4,
            _ => target_format.clone(),
        };
        let adjusted_final = final_output.with_extension(&ext);
        on_log(&format!(
            "   ℹ️ 偵測到 MediaSDK 實際輸出檔為 {}，自動調整目標為 {}",
            discovered.file_name().unwrap_or_default().to_string_lossy(),
            adjusted_final.display()
        ));
        (discovered, adjusted_final, resolved_fmt)
    } else {
        return Err(format!(
            "MediaSDK 回報成功但找不到非空暫存輸出檔（預期 {}）",
            expected_staged.display()
        ));
    };

    if preset.preserve_camera_metadata {
        on_sub_progress(Some(0.96), "同步相機中繼資料與 EXIF...".to_string());
        match actual_format {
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
    if actual_format == OutputFormat::Mp4 {
        on_sub_progress(Some(0.97), "驗證輸出結構與時間軸健康度...".to_string());
        let report = verify_output_media(&config.ffprobe_path, &staged_output)
            .map_err(|e| format!("輸出影片結構驗證失敗，拒絕標記完成：{e}"))?;
        if report.duration_secs.unwrap_or(0.0) <= 0.05 {
            return Err(format!(
                "輸出影片時長異常（{:?}s），可能轉檔中斷或損毀",
                report.duration_secs
            ));
        }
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

        // 單檔轉換後時間軸封包健康度驗證：若檢出異常凍結幀或時間戳跳空，嘗試無損重封裝修復並二次驗證
        match verify_video_timeline_integrity(&config.ffprobe_path, &staged_output, None) {
            Ok(health) if health.is_healthy => {
                on_log(&format!("   ✅ 時間軸健康度驗證通過：{}", health.summary()));
            }
            Ok(health) => {
                on_log(&format!(
                    "   ⚠️ 單檔時間軸驗證異常（{}），自動嘗試無損重封裝重建時間戳...",
                    health.summary()
                ));
                let repaired = job_dir.path().join("repaired.mp4");
                let ffmpeg = resolve_tool_path(&config.ffmpeg_path);
                let args = build_remux_genpts_repair_args(&staged_output, &repaired, None);
                let status = command_no_window(&ffmpeg)
                    .args(&args)
                    .status()
                    .map_err(|e| format!("啟動 FFmpeg 修復單檔時間軸失敗：{e}"))?;
                if !status.success() || !is_non_empty_file(&repaired) {
                    return Err(format!(
                        "單檔時間軸異常且無損重封裝修復失敗：{}",
                        health.summary()
                    ));
                }
                let recheck = verify_video_timeline_integrity(&config.ffprobe_path, &repaired, None)?;
                if !recheck.is_healthy {
                    return Err(format!(
                        "單檔經重封裝後時間軸驗證仍異常，拒絕標記完成：{}",
                        recheck.summary()
                    ));
                }
                fs::rename(&repaired, &staged_output)
                    .map_err(|e| format!("覆寫修復後的暫存檔失敗：{e}"))?;
                on_log(&format!(
                    "   ✅ 單檔時間軸自動修復成功（{}）",
                    recheck.summary()
                ));
            }
            Err(err) => {
                on_log(&format!("   ⚠️ 時間軸健康度掃描警告：{err}"));
            }
        }

        // 若 SDK 輸出缺少 360° 球面標籤，才呼叫 google/spatial-media 補寫（僅 Spherical）。
        on_sub_progress(Some(0.99), "檢查與補寫 360° 球面標籤...".to_string());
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

    let move_mode = commit_output_file(&staged_output, &actual_final_output)?;
    on_log(&format!("   回寫模式：{move_mode}"));
    Ok((actual_final_output, spherical))
}

fn is_non_empty_file(path: &Path) -> bool {
    fs::metadata(path)
        .map(|m| m.is_file() && m.len() > 0)
        .unwrap_or(false)
}

/// 判斷該來源是否已在 `state.json` 完成且實際目標檔案存在、非空。
pub fn is_completed_and_valid(state: &StateStore, source_key: &str, final_output: &Path) -> bool {
    state.is_completed(source_key) && is_non_empty_file(final_output)
}

/// 若預期的 `output.*` 不存在，掃描暫存目錄找出 MediaSDK 實際產出的非空媒體檔（排除 `input.*`）。
fn discover_sdk_output_in_job_dir(job_dir: &Path) -> Option<PathBuf> {
    let entries = fs::read_dir(job_dir).ok()?;
    let mut candidates = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if !is_non_empty_file(&p) {
            continue;
        }
        let name = p
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if name.starts_with("input.") {
            continue;
        }
        let ext = p
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if matches!(ext.as_str(), "mp4" | "jpg" | "jpeg" | "png") {
            candidates.push(p);
        }
    }
    if candidates.len() == 1 {
        candidates.into_iter().next()
    } else {
        None
    }
}

/// 為批次來源規劃不互蓋的最終輸出路徑（若不同子目錄出現同名來源檔，自動附加 `_2`、`_3` 後綴）。
pub fn plan_unique_output_paths(
    output_dir: &Path,
    sources: &[PathBuf],
    preset: &StitchPreset,
) -> Vec<PathBuf> {
    let mut used = HashSet::new();
    let mut planned = Vec::with_capacity(sources.len());
    for src in sources {
        let fmt = target_format_for_source_with_preset(src, preset);
        let base = build_final_output_path(output_dir, src, &fmt);
        let key_lower = base.to_string_lossy().to_ascii_lowercase();
        if used.insert(key_lower) {
            planned.push(base);
            continue;
        }
        let stem = src
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("stitched");
        let ext = fmt.extension();
        let mut seq = 2usize;
        loop {
            let candidate = output_dir.join(format!("{stem}_{seq}.{ext}"));
            let ck = candidate.to_string_lossy().to_ascii_lowercase();
            if used.insert(ck) {
                planned.push(candidate);
                break;
            }
            seq += 1;
        }
    }
    planned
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
        sub_fraction: p.sub_fraction,
        detail: p.detail,
    }
}

pub fn build_final_output_path(output_dir: &Path, source: &Path, target_format: &OutputFormat) -> PathBuf {
    let stem = source
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("stitched");
    output_dir.join(format!("{stem}.{}", target_format.extension()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_completed_only_when_expected_output_exists_and_non_empty() {
        let dir = std::env::temp_dir().join("insv_stitch_test_pipeline_valid");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let existing_jpg = dir.join("IMG_001.jpg");
        fs::write(&existing_jpg, b"jpeg-bytes").unwrap();
        let wanted_png = dir.join("IMG_001.png");

        let mut store = StateStore::default();
        store.mark_completed("D:\\DCIM\\IMG_001.insp", &existing_jpg, Some(true));

        assert!(is_completed_and_valid(
            &store,
            "D:\\DCIM\\IMG_001.insp",
            &existing_jpg
        ));
        // 若設定已改為 PNG，目標 PNG 不存在時不可誤判略過
        assert!(!is_completed_and_valid(
            &store,
            "D:\\DCIM\\IMG_001.insp",
            &wanted_png
        ));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn deduplicates_identical_output_names_from_different_folders() {
        let preset = StitchPreset::default();
        let sources = vec![
            PathBuf::from("D:/TripA/IMG_001.insp"),
            PathBuf::from("D:/TripB/IMG_001.insp"),
            PathBuf::from("D:/TripC/IMG_001.insp"),
        ];
        let planned = plan_unique_output_paths(Path::new("output"), &sources, &preset);
        assert_eq!(planned.len(), 3);
        assert_eq!(planned[0], PathBuf::from("output/IMG_001.jpg"));
        assert_eq!(planned[1], PathBuf::from("output/IMG_001_2.jpg"));
        assert_eq!(planned[2], PathBuf::from("output/IMG_001_3.jpg"));
    }
}
