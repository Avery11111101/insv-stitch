//! 四層轉檔管線編排。
//!
//! 1. 來源層：ASCII 路徑直讀（SD 卡免複製）；中文路徑改用 `hard_link`。
//! 2. 拼接層：呼叫 `MediaSDKTest.exe` 寫入純 ASCII 暫存目錄。
//! 3. 驗證層：呼叫 `ffprobe` 確認 360° 球面空間媒體中繼資料。
//! 4. 回寫清理層：同磁碟機 `rename` 移回中文專案目錄，離開作用域自動清理 `job_*`。

use crate::config::{estimate_output_bytes, AppConfig, StitchPreset};
use crate::probe::verify_output_media;
use crate::sdk::{build_sdk_args, run_sdk_stitch};
use crate::staging::{
    clean_orphan_jobs, commit_output_file, get_free_space_bytes, new_job_id, prepare_input_path,
    JobTempDir,
};
use crate::state::StateStore;
use std::path::{Path, PathBuf};

/// 執行批次轉檔任務（支援 `dry_run` 預覽命令列而不實際轉檔）。
pub fn run_batch(
    config: &AppConfig,
    preset: &StitchPreset,
    sources: &[PathBuf],
    dry_run: bool,
) -> Result<(), String> {
    let cleaned = clean_orphan_jobs(&config.temp_root_dir)?;
    if cleaned > 0 {
        println!("🧹 啟動時已清除 {cleaned} 個孤兒暫存資料夾。");
    }

    if let Some(free) = get_free_space_bytes(&config.temp_root_dir) {
        let free_gb = free as f64 / (1024.0 * 1024.0 * 1024.0);
        println!("💾 暫存磁碟可用空間：{free_gb:.1} GiB");
        if !dry_run && free < config.min_free_space_bytes {
            let need_gb = config.min_free_space_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
            return Err(format!(
                "可用空間不足（需至少 {need_gb:.1} GiB，目前僅 {free_gb:.1} GiB）"
            ));
        }
    }

    let mut state = StateStore::load_or_empty(&config.state_file_path)?;

    for (idx, source) in sources.iter().enumerate() {
        let key = source.to_string_lossy().into_owned();
        if state.is_completed(&key) {
            println!("⏭️ 略過已完成：{}", source.display());
            continue;
        }

        let final_output = build_final_output_path(&config.output_dir, source, preset);
        println!("▶️ [{}/{}] 處理：{}", idx + 1, sources.len(), source.display());

        if dry_run {
            let fake_out = config
                .temp_root_dir
                .join("job_dryrun")
                .join(format!("output.{}", preset.output_format.extension()));
            let args = build_sdk_args(config, preset, source, &fake_out);
            println!("   [dry-run] {} {}", config.sdk_exe_path.display(), args.join(" "));
            println!("   [dry-run] 預期搬移至：{}", final_output.display());
            continue;
        }

        let job_id = new_job_id(idx);
        let result = process_single_file(config, preset, source, &final_output, &job_id);
        match result {
            Ok(spherical) => {
                println!("✅ 完成：{}", final_output.display());
                state.mark_completed(&key, &final_output, spherical);
            }
            Err(err) => {
                eprintln!("❌ 失敗：{} -> {err}", source.display());
                state.mark_failed(&key, &final_output, err);
            }
        }
        state.save(&config.state_file_path)?;
    }

    Ok(())
}

fn process_single_file(
    config: &AppConfig,
    preset: &StitchPreset,
    source: &Path,
    final_output: &Path,
    job_id: &str,
) -> Result<Option<bool>, String> {
    let job_dir = JobTempDir::create(&config.temp_root_dir, job_id)?;
    let (staged_input, input_mode) = prepare_input_path(source, job_dir.path())?;
    let staged_output = job_dir
        .path()
        .join(format!("output.{}", preset.output_format.extension()));

    println!("   輸入模式：{input_mode}");
    run_sdk_stitch(config, preset, &staged_input, &staged_output)?;

    let spherical = match verify_output_media(&config.ffprobe_path, &staged_output) {
        Ok(report) => {
            println!("   驗證：{}", report.raw_summary);
            if let Some(secs) = report.duration_secs {
                let est = estimate_output_bytes(preset.bitrate_bps, secs);
                if est > 0 {
                    let est_mb = est as f64 / (1024.0 * 1024.0);
                    println!("   時長：{secs:.1} 秒｜依設定碼率預估：{est_mb:.1} MiB");
                } else {
                    println!("   時長：{secs:.1} 秒");
                }
            }
            Some(report.has_spherical_metadata)
        }
        Err(err) => {
            eprintln!("   ⚠️ ffprobe 驗證警告：{err}");
            None
        }
    };

    let move_mode = commit_output_file(&staged_output, final_output)?;
    println!("   回寫模式：{move_mode}");
    Ok(spherical)
}

fn build_final_output_path(output_dir: &Path, source: &Path, preset: &StitchPreset) -> PathBuf {
    let stem = source
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("stitched");
    output_dir.join(format!("{stem}.{}", preset.output_format.extension()))
}
