//! GUI 自動化工作流程編排模組：
//! 負責「多檔拼接轉檔（總進度 0%～70%）→ 自動依時間軸合併為單一 360° MP4（總進度 70%～100%）」。

use super::{InsvStitchApp, WorkerMessage};
use crate::merge::{
    run_timeline_merge_with_control, MergeOptions, MergeOutcome,
};
use crate::pipeline::{remap_progress, run_batch_with_control, BatchOutcome};
use std::path::PathBuf;

/// 啟動「拼接轉檔 + 自動時間軸合併」雙階段自動化背景任務。
///
/// - 階段 1（總進度 0%～70%）：批次拼接轉檔所有來源素材。
/// - 階段 2（總進度 70%～100%）：依確認後的時間軸順序合併為單一 MP4，並確保補寫 360° 球面標籤。
pub(crate) fn spawn_auto_stitch_and_merge(
    app: &mut InsvStitchApp,
    sources: Vec<PathBuf>,
    dry_run: bool,
) {
    let mut cfg = app.config.clone();
    // 自動合成單一 360° MP4 模式下強制確保有檢查與補寫 360° 球面標籤。
    cfg.default_preset.inject_spatial_media = true;

    let merge_options = MergeOptions {
        input_dir: PathBuf::from(app.merge_input_dir.trim()),
        output_path: PathBuf::from(app.merge_output_path.trim()),
        include_photos: app.merge_include_photos,
        photo_duration_secs: app.merge_photo_duration,
        force_sdr: app.merge_force_sdr,
        prefer_gpu: app.merge_prefer_gpu,
        dry_run,
        custom_items: if app.merge_timeline_entries.is_empty() {
            None
        } else {
            Some(app.merge_timeline_entries.clone())
        },
        export_youtube_timeline: app.merge_export_timeline,
        export_youtube_cc: app.merge_export_cc,
        timeline_timezone: app.merge_timezone,
    };

    let title = if dry_run {
        "自動化模擬預覽（拼接 → 時間軸合併）"
    } else {
        "自動化拼接與時間軸合併（0%～70% 轉檔，70%～100% 合併）"
    };

    app.spawn_task(title, move |tx, pause| {
        // === 階段 1：0% ~ 70% 多檔拼接轉檔 ===
        let tx_log1 = tx.clone();
        let tx_prog1 = tx.clone();
        let stitch_outcome = run_batch_with_control(
            &cfg,
            &cfg.default_preset,
            &sources,
            dry_run,
            Some(pause.as_ref()),
            move |line| {
                let _ = tx_log1.send(WorkerMessage::Log(line.to_string()));
            },
            move |p| {
                let mapped = remap_progress(p, 0.0, 0.70, "階段 1/2 拼接轉檔");
                let _ = tx_prog1.send(WorkerMessage::Progress(mapped));
            },
        )?;

        let stitch_summary = match stitch_outcome {
            BatchOutcome::Paused {
                completed,
                remaining,
            } => {
                return Ok(format!(
                    "已於階段 1 暫停轉檔：已完成 {completed} 筆（已保留），剩餘 {remaining} 筆待續傳；尚未進入時間軸合併。"
                ));
            }
            BatchOutcome::Completed(s) => s,
        };

        if !stitch_summary.failed.is_empty() {
            let _ = tx.send(WorkerMessage::Log(format!(
                "警告：階段 1 完成但有 {} 筆素材拼接失敗（總計 {}｜新完成 {}｜沿用 {}）；階段 2 將自動對接替代檔或略過缺檔。",
                stitch_summary.failed.len(),
                stitch_summary.total,
                stitch_summary.succeeded,
                stitch_summary.skipped,
            )));
        } else {
            let _ = tx.send(WorkerMessage::Log(format!(
                "階段 1 完成（總計 {}｜新完成 {}｜沿用 {}，進度 70%），開始階段 2 時間軸合併。",
                stitch_summary.total, stitch_summary.succeeded, stitch_summary.skipped
            )));
        }

        // === 階段 2：70% ~ 100% 時間軸合併與 360° 球面標籤 ===
        let tx_log2 = tx.clone();
        let tx_prog2 = tx.clone();
        let merge_outcome = run_timeline_merge_with_control(
            &cfg,
            &merge_options,
            Some(pause.as_ref()),
            move |line| {
                let _ = tx_log2.send(WorkerMessage::Log(line.to_string()));
            },
            move |p| {
                let mapped = remap_progress(p, 0.70, 1.00, "階段 2/2 時間軸合併");
                let _ = tx_prog2.send(WorkerMessage::Progress(mapped));
            },
        )?;

        match merge_outcome {
            MergeOutcome::Paused {
                completed,
                remaining,
            } => Ok(format!(
                "已完成所有多檔拼接轉檔（70%），並於時間軸合併階段暫停：已完成分段 {completed} 段，剩餘 {remaining} 項待處理。"
            )),
            MergeOutcome::Completed(report) => {
                if let Some(ref tl) = report.youtube_timeline {
                    let _ = tx.send(WorkerMessage::TimelineGenerated(tl.clone()));
                }
                if let Some(ref srt) = report.youtube_cc_srt {
                    let _ = tx.send(WorkerMessage::CcSrtGenerated(srt.clone()));
                }
                let missing_note = if report.skipped_missing.is_empty() {
                    String::new()
                } else {
                    format!("｜略過缺檔 {} 項", report.skipped_missing.len())
                };
                Ok(format!(
                    "{}自動化完成：{} 支影片、{} 張照片已依序合成為 {}（360° 標籤：{}{}）",
                    if dry_run { "[預覽] " } else { "" },
                    report.video_count,
                    report.photo_count,
                    report.output_path.display(),
                    match report.has_spherical_metadata {
                        Some(true) => "已確認",
                        Some(false) => "未偵測到",
                        None => "預覽略過",
                    },
                    missing_note,
                ))
            }
        }
    });
}
