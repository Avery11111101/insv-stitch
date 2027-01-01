//! Insta360 MediaSDKTest 命令組裝、能力探測與執行封裝。
//!
//! 支援 Windows (`MediaSDKTest.exe`) 與 macOS (`MediaSDKTest`)；
//! 執行前會先呼叫 `-help` 驗證該指令旗標是否真的可執行，避免盲傳未支援參數。

use crate::config::{AppConfig, HdrMode, OutputFormat, StitchPreset};
use crate::encoding::decode_output;
use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 由 `MediaSDKTest -help` 解析出的實際支援旗標能力。
#[derive(Debug, Clone, Default)]
pub struct SdkCapabilities {
    pub supported_flags: BTreeSet<String>,
    pub supports_10bit: bool,
    /// 是否支援 `-disable_cuda`（MediaSDK 3.2.0 預設 `false`，代表 CUDA 預設開啟）。
    pub supports_cuda_control: bool,
    /// 是否支援 `-image_processing_accel auto|cpu`。
    pub supports_image_processing_accel: bool,
    /// 是否支援 `-enable_soft_encode`（預設 `false`，代表硬體編碼預設開啟）。
    pub supports_soft_encode_toggle: bool,
    /// 是否支援 `-enable_soft_decode`（預設 `false`，代表硬體解碼預設開啟）。
    pub supports_soft_decode_toggle: bool,
    /// 若 SDK 有提供 HDR 相關旗標（如 `-enable_hdr`），記錄其名稱。
    pub hdr_flag: Option<String>,
    /// 若 SDK 有提供 Dolby Vision 相關旗標（如 `-enable_dolby_vision`），記錄其名稱。
    pub dolby_vision_flag: Option<String>,
}

/// 執行前指令驗證結果。
#[derive(Debug, Clone, Default)]
pub struct CommandCheckReport {
    /// 實際可安全傳給 SDK 的參數清單（已移除本機 SDK 不支援的選用旗標）。
    pub effective_args: Vec<String>,
    /// 無法執行或已跳過的指令警告訊息（直接顯示給使用者）。
    pub warnings: Vec<String>,
    /// 被判定本機 SDK 無法執行的旗標名稱。
    pub unsupported_flags: Vec<String>,
}

/// 從 `MediaSDKTest -help` 文字解析所有 `-xxx` / `--xxx` 旗標。
pub fn parse_sdk_capabilities(help_text: &str) -> SdkCapabilities {
    let mut supported_flags = BTreeSet::new();
    let mut hdr_flag = None;
    let mut dolby_vision_flag = None;

    for raw_line in help_text.lines() {
        let trimmed = raw_line.trim().trim_start_matches('{').trim();
        let token = trimmed
            .split(|c: char| c.is_whitespace() || c == '|')
            .next()
            .unwrap_or("");
        if token.starts_with('-') && token.len() > 1 {
            let lower = token.to_ascii_lowercase();
            if lower.contains("dolby") || lower.contains("dovi") {
                if dolby_vision_flag.is_none() {
                    dolby_vision_flag = Some(token.to_string());
                }
            } else if lower.contains("hdr") && hdr_flag.is_none() {
                hdr_flag = Some(token.to_string());
            }
            supported_flags.insert(token.to_string());
        }
    }

    let supports_10bit = supported_flags.contains("-enable_10bit");
    let supports_cuda_control = supported_flags.contains("-disable_cuda");
    let supports_image_processing_accel = supported_flags.contains("-image_processing_accel");
    let supports_soft_encode_toggle = supported_flags.contains("-enable_soft_encode");
    let supports_soft_decode_toggle = supported_flags.contains("-enable_soft_decode");
    SdkCapabilities {
        supported_flags,
        supports_10bit,
        supports_cuda_control,
        supports_image_processing_accel,
        supports_soft_encode_toggle,
        supports_soft_decode_toggle,
        hdr_flag,
        dolby_vision_flag,
    }
}

/// 執行 `MediaSDKTest -help` 探測本機 SDK 支援的旗標。
/// 注意：MediaSDKTest 在僅帶 `-help` 時通常會回傳非零結束碼（`-1`），因此改以輸出內容判斷。
pub fn probe_sdk_capabilities(sdk_exe_path: &Path) -> Result<SdkCapabilities, String> {
    if !sdk_exe_path.exists() {
        return Err(format!("找不到 SDK 執行檔：{}", sdk_exe_path.display()));
    }
    let mut cmd = Command::new(sdk_exe_path);
    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let output = cmd
        .arg("-help")
        .output()
        .map_err(|e| format!("無法執行 SDK 指令驗證（{}）：{e}", sdk_exe_path.display()))?;
    let combined = format!(
        "{}\n{}",
        decode_output(&output.stdout),
        decode_output(&output.stderr)
    );
    let caps = parse_sdk_capabilities(&combined);
    if caps.supported_flags.is_empty() {
        return Err(format!(
            "SDK -help 未回傳可辨識的指令旗標（code={:?}），可能為不相容的二進位檔或缺少動態連結庫",
            output.status.code()
        ));
    }
    Ok(caps)
}

/// 驗證預設參數與預計傳入的 SDK 旗標是否真的可在本機 SDK 執行，並回傳安全的有效參數清單。
pub fn validate_sdk_command(
    caps: &SdkCapabilities,
    preset: &StitchPreset,
    target_format: &OutputFormat,
    raw_args: &[String],
) -> CommandCheckReport {
    let mut warnings = Vec::new();
    let mut unsupported_flags = Vec::new();
    let mut effective_args = Vec::new();

    if *target_format == OutputFormat::Mp4 {
        match preset.hdr_mode {
            HdrMode::DolbyVision => {
                if let Some(ref flag) = caps.dolby_vision_flag {
                    if !raw_args.iter().any(|a| a == flag) {
                        effective_args.push(flag.clone());
                    }
                } else {
                    let os_note = if cfg!(target_os = "macos") {
                        "目前安裝的 macOS MediaSDK 未提供 Dolby Vision 指令旗標"
                    } else {
                        "Dolby Vision 僅支援 macOS（M 系列晶片），目前平台與 SDK 無法執行此指令"
                    };
                    warnings.push(format!("無法執行 Dolby Vision 匯出：{os_note}"));
                    unsupported_flags.push("dolby_vision".to_string());
                }
            }
            HdrMode::Auto => {
                if let Some(ref flag) = caps.hdr_flag {
                    if !raw_args.iter().any(|a| a == flag) {
                        effective_args.push(flag.clone());
                    }
                }
            }
            HdrMode::Off => {}
        }
    }

    // 逐項檢查要傳入的 -flag 是否存在於 SDK -help 中。
    let mut i = 0;
    while i < raw_args.len() {
        let token = &raw_args[i];
        let is_flag = token.starts_with('-') && token.len() > 1;
        if is_flag && !caps.supported_flags.contains(token) {
            warnings.push(format!(
                "目前 SDK 不支援指令旗標 `{token}`，已略過不執行。"
            ));
            unsupported_flags.push(token.clone());
            // 若下一個參數不是另一個旗標，視為該旗標的值一併跳過。
            if i + 1 < raw_args.len() && !raw_args[i + 1].starts_with('-') {
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        effective_args.push(token.clone());
        i += 1;
    }

    // 若要求 10-bit 但 SDK 缺少 -enable_10bit，額外給出明確說明。
    if *target_format == OutputFormat::Mp4
        && (preset.enable_10bit || preset.hdr_mode != HdrMode::Off)
        && !caps.supports_10bit
        && !unsupported_flags.iter().any(|f| f == "-enable_10bit")
    {
        warnings.push("目前 SDK 不支援 `-enable_10bit`，將自動維持 8-bit 輸出。".to_string());
        unsupported_flags.push("-enable_10bit".to_string());
    }

    CommandCheckReport {
        effective_args,
        warnings,
        unsupported_flags,
    }
}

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
        let want_10bit = preset.enable_10bit || preset.hdr_mode != HdrMode::Off;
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
        if preset.enable_h265_encoder || width_over_4k || want_10bit {
            args.push("-enable_h265_encoder".to_string());
        }
        if want_10bit {
            args.push("-enable_10bit".to_string());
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

    // 明確要求影像處理使用自動硬體加速（若舊版 SDK 不支援，validate_sdk_command 會自動略過）。
    args.push("-image_processing_accel".to_string());
    args.push("auto".to_string());

    args
}

/// 執行 `MediaSDKTest`（執行前已驗證旗標）並以 UTF-8/CP950 安全解碼輸出。
pub fn run_sdk_stitch(
    config: &AppConfig,
    args: &[String],
) -> Result<String, String> {
    if !config.sdk_exe_path.exists() {
        return Err(format!(
            "找不到 MediaSDK 執行檔：{}（請先自行向 Insta360 申請並解壓至純英文路徑）",
            config.sdk_exe_path.display()
        ));
    }

    let mut cmd = Command::new(&config.sdk_exe_path);
    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let output = cmd
        .args(args)
        .output()
        .map_err(|e| format!("啟動 MediaSDK 執行檔失敗：{e}"))?;

    let stdout = decode_output(&output.stdout);
    let stderr = decode_output(&output.stderr);
    if !output.status.success() {
        return Err(format!(
            "MediaSDK 執行失敗（code={:?}）\nstdout: {stdout}\nstderr: {stderr}",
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
        assert!(!args.contains(&"-enable_10bit".to_string()));
        assert!(!args.contains(&"-enable_deflicker".to_string()));
    }

    #[test]
    fn validates_hdr_and_unsupported_flags_from_help() {
        let help = "\
{-inputs                  | None   | input files }\n\
{-output                  | None   | out path }\n\
{-model_root_dir          | models | models }\n\
{-stitch_type             | optflow| template }\n\
{-output_size             | 1920x960| size }\n\
{-enable_h265_encoder     | h264   | encode }\n\
{-enable_10bit            | OFF    | 10-bit }\n\
{-enable_flowstate        | ON     | flowstate }\n\
{-enable_directionlock    | OFF    | lock }\n\
{-enable_stitchfusion     | OFF    | fusion }\n\
{-enable_deflicker        | OFF    | deflicker }\n";
        let caps = parse_sdk_capabilities(help);
        assert!(caps.supports_10bit);
        assert!(caps.hdr_flag.is_none());
        assert!(caps.dolby_vision_flag.is_none());

        let cfg = AppConfig::default();
        let mut preset = StitchPreset::default();
        preset.hdr_mode = HdrMode::DolbyVision;
        let args = build_sdk_args(
            &cfg,
            &preset,
            &OutputFormat::Mp4,
            Some("5760x2880"),
            Path::new("E:/DCIM/Camera01/VID_001.insv"),
            Path::new("D:/tmp/job_3/out.mp4"),
        );
        let report = validate_sdk_command(&caps, &preset, &OutputFormat::Mp4, &args);
        assert!(report.unsupported_flags.contains(&"dolby_vision".to_string()));
        assert!(report.warnings.iter().any(|w| w.contains("Dolby Vision")));
        assert!(report.effective_args.contains(&"-enable_10bit".to_string()));
    }

    #[test]
    fn enables_dolby_vision_flag_when_sdk_supports_it() {
        let help = "\
{-inputs              | None | input }\n\
{-enable_10bit        | OFF  | 10-bit }\n\
{-enable_dolby_vision | OFF  | Dolby Vision }\n";
        let caps = parse_sdk_capabilities(help);
        assert_eq!(caps.dolby_vision_flag.as_deref(), Some("-enable_dolby_vision"));

        let mut preset = StitchPreset::default();
        preset.hdr_mode = HdrMode::DolbyVision;
        let raw = vec![
            "-inputs".to_string(),
            "in.insv".to_string(),
            "-enable_10bit".to_string(),
        ];
        let report = validate_sdk_command(&caps, &preset, &OutputFormat::Mp4, &raw);
        assert!(report.warnings.is_empty());
        assert!(report
            .effective_args
            .contains(&"-enable_dolby_vision".to_string()));
    }

    #[test]
    fn parses_gpu_accel_flags_and_sets_auto_accel() {
        let help = "\
{-inputs                 | None  | input files }\n\
{-output                 | None  | out path }\n\
{-disable_cuda           | false | disable cuda }\n\
{-enable_soft_encode     | false | use soft encoder }\n\
{-enable_soft_decode     | false | use soft decoder }\n\
{-image_processing_accel | auto  | image_processing_accel }\n";
        let caps = parse_sdk_capabilities(help);
        assert!(caps.supports_cuda_control);
        assert!(caps.supports_image_processing_accel);
        assert!(caps.supports_soft_encode_toggle);
        assert!(caps.supports_soft_decode_toggle);

        let cfg = AppConfig::default();
        let preset = StitchPreset::default();
        let args = build_sdk_args(
            &cfg,
            &preset,
            &OutputFormat::Mp4,
            Some("5760x2880"),
            Path::new("E:/DCIM/Camera01/VID_001.insv"),
            Path::new("D:/tmp/job_4/out.mp4"),
        );
        assert!(args.contains(&"-image_processing_accel".to_string()));
        assert!(args.contains(&"auto".to_string()));
    }
}
