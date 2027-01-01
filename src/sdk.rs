//! Insta360 MediaSDKTest.exe 命令組裝與執行封裝。
//!
//! 嚴格對應公開文件確認的 CLI 參數，不假設未公開旗標。

use crate::config::{AppConfig, OutputFormat, StitchPreset};
use crate::encoding::decode_output;
use std::path::Path;
use std::process::Command;

/// 依據設定、預設與（選填）自動探測到的原素材尺寸，組裝 `MediaSDKTest.exe` 命令列參數。
pub fn build_sdk_args(
    config: &AppConfig,
    preset: &StitchPreset,
    target_format: &OutputFormat,
    resolved_output_size: Option<&str>,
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

    let effective_size = resolved_output_size
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            preset
                .output_size
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        });

    if let Some(size) = effective_size {
        args.push("-output_size".to_string());
        args.push(size.to_string());
    }

    if *target_format == OutputFormat::Jpg {
        args.push("-image_type".to_string());
        args.push("jpg".to_string());
    }

    if *target_format == OutputFormat::Mp4 {
        // SDK 3.2.0 確認：-bitrate 0 代表跟隨原件碼率。
        if preset.bitrate_bps > 0 {
            args.push("-bitrate".to_string());
            args.push(preset.bitrate_bps.to_string());
        }
        let width_over_4k = effective_size
            .and_then(|s| s.split('x').next())
            .and_then(|w| w.parse::<u32>().ok())
            .map(|w| w > 4096)
            .unwrap_or(false);
        if preset.enable_h265_encoder || width_over_4k {
            args.push("-enable_h265_encoder".to_string());
        }
    }

    if preset.enable_deflicker && *target_format == OutputFormat::Mp4 {
        args.push("-enable_deflicker".to_string());
    }

    // MediaSDK 3.2.0 的 -enable_flowstate 預設為 ON，關閉時必須明確傳入 -disable_flowstate。
    if preset.enable_flowstate {
        args.push("-enable_flowstate".to_string());
    } else {
        args.push("-disable_flowstate".to_string());
    }

    // -enable_directionlock 必須搭配 -enable_flowstate 才會生效。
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
    target_format: &OutputFormat,
    resolved_output_size: Option<&str>,
    input_path: &Path,
    output_path: &Path,
) -> Result<String, String> {
    if !config.sdk_exe_path.exists() {
        return Err(format!(
            "找不到 MediaSDKTest.exe：{}（請先自行向 Insta360 申請並解壓至純英文路徑）",
            config.sdk_exe_path.display()
        ));
    }

    let args = build_sdk_args(
        config,
        preset,
        target_format,
        resolved_output_size,
        input_path,
        output_path,
    );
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
    fn builds_expected_flags_with_directionlock_guard_and_disable_flowstate() {
        let cfg = AppConfig::default();
        let mut preset = StitchPreset::default();
        preset.enable_flowstate = false;
        preset.enable_directionlock = true;

        let args = build_sdk_args(
            &cfg,
            &preset,
            &OutputFormat::Mp4,
            Some("5760x2880"),
            Path::new("E:/DCIM/Camera01/VID_001.insv"),
            Path::new("D:/tmp/job_1/out.mp4"),
        );

        assert!(args.contains(&"-inputs".to_string()));
        assert!(args.contains(&"5760x2880".to_string()));
        assert!(args.contains(&"-enable_h265_encoder".to_string()));
        assert!(args.contains(&"-disable_flowstate".to_string()));
        assert!(!args.contains(&"-enable_flowstate".to_string()));
        assert!(!args.contains(&"-enable_directionlock".to_string()));
    }

    #[test]
    fn photo_args_skip_video_only_flags() {
        let cfg = AppConfig::default();
        let preset = StitchPreset::default();
        let args = build_sdk_args(
            &cfg,
            &preset,
            &OutputFormat::Jpg,
            Some("11904x5952"),
            Path::new("E:/DCIM/Camera01/IMG_001.insp"),
            Path::new("D:/tmp/job_2/out.jpg"),
        );

        assert!(args.contains(&"-image_type".to_string()));
        assert!(args.contains(&"jpg".to_string()));
        assert!(!args.contains(&"-enable_h265_encoder".to_string()));
        assert!(!args.contains(&"-enable_deflicker".to_string()));
    }
}
