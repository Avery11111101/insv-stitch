//! Insta360 MediaSDKTest.exe 命令組裝與執行封裝。
//!
//! 嚴格對應公開文件確認的 CLI 參數，不假設未公開旗標。

use crate::config::{AppConfig, OutputFormat, StitchPreset};
use crate::encoding::decode_output;
use std::path::Path;
use std::process::Command;

/// 依據設定與預設組裝 `MediaSDKTest.exe` 的命令列參數。
pub fn build_sdk_args(
    config: &AppConfig,
    preset: &StitchPreset,
    input_path: &Path,
    output_path: &Path,
) -> Vec<String> {
    let mut args = vec![
        "-inputs".to_string(),
        input_path.to_string_lossy().into_owned(),
        "-output".to_string(),
        output_path.to_string_lossy().into_owned(),
        "-model_root_dir".to_string(),
        config.model_root_dir.to_string_lossy().into_owned(),
        "-stitch_type".to_string(),
        preset.stitch_type.as_sdk_arg().to_string(),
    ];

    if let Some(size) = &preset.output_size {
        if !size.trim().is_empty() {
            args.push("-output_size".to_string());
            args.push(size.trim().to_string());
        }
    }

    if preset.bitrate_bps > 0 && preset.output_format == OutputFormat::Mp4 {
        args.push("-bitrate".to_string());
        args.push(preset.bitrate_bps.to_string());
    }

    if preset.enable_h265_encoder && preset.output_format == OutputFormat::Mp4 {
        args.push("-enable_h265_encoder".to_string());
    }
    if preset.enable_deflicker {
        args.push("-enable_deflicker".to_string());
    }
    if preset.enable_flowstate {
        args.push("-enable_flowstate".to_string());
    }
    // 企劃書規定：-enable_directionlock 必須搭配 -enable_flowstate 才會生效。
    if preset.enable_directionlock && preset.enable_flowstate {
        args.push("-enable_directionlock".to_string());
    }
    if preset.enable_stitchfusion {
        args.push("-enable_stitchfusion".to_string());
    }
    if preset.enable_denoise {
        args.push("-enable_denoise".to_string());
    }
    if preset.enable_defringe {
        args.push("-enable_defringe".to_string());
    }

    args
}

/// 執行 `MediaSDKTest.exe` 並以 UTF-8/CP950 安全解碼輸出。
pub fn run_sdk_stitch(
    config: &AppConfig,
    preset: &StitchPreset,
    input_path: &Path,
    output_path: &Path,
) -> Result<String, String> {
    if !config.sdk_exe_path.exists() {
        return Err(format!(
            "找不到 MediaSDKTest.exe：{}（請先自行向 Insta360 申請並解壓至純英文路徑）",
            config.sdk_exe_path.display()
        ));
    }

    let args = build_sdk_args(config, preset, input_path, output_path);
    let output = Command::new(&config.sdk_exe_path)
        .args(&args)
        .output()
        .map_err(|e| format!("啟動 MediaSDKTest.exe 失敗：{e}"))?;

    let stdout = decode_output(&output.stdout);
    let stderr = decode_output(&output.stderr);
    if !output.status.success() {
        return Err(format!(
            "MediaSDKTest.exe 執行失敗（code={:?}）\nstdout: {stdout}\nstderr: {stderr}",
            output.status.code()
        ));
    }
    Ok(format!("{stdout}{stderr}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_expected_flags_with_directionlock_guard() {
        let cfg = AppConfig::default();
        let mut preset = StitchPreset::default();
        preset.enable_flowstate = false;
        preset.enable_directionlock = true;

        let args = build_sdk_args(
            &cfg,
            &preset,
            Path::new("E:/DCIM/Camera01/VID_001.insv"),
            Path::new("D:/tmp/job_1/out.mp4"),
        );

        assert!(args.contains(&"-inputs".to_string()));
        assert!(args.contains(&"-output_size".to_string()));
        assert!(args.contains(&"-enable_h265_encoder".to_string()));
        assert!(!args.contains(&"-enable_directionlock".to_string()));
    }
}
