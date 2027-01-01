//! FFmpeg 編碼器偵測、實際可用性探測與硬體加速參數組裝。
//!
//! 負責：
//! - 依平台與優先順序挑選 GPU 硬體編碼器（VideoToolbox → NVENC → AMF → QSV），無可用 GPU 時回退 CPU。
//! - 在實際轉碼前執行極小影格探測，確認該 GPU 編碼器真的能在目前驅動與硬體下初始化。
//! - 提供對應的硬體解碼（`-hwaccel`）與速度／畫質調校參數，降低 CPU 瓶頸並提升轉檔速度。

use crate::encoding::decode_output;
use crate::probe::resolve_tool_path;
use crate::process_util::command_no_window;
use std::path::Path;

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

    /// 取得對應編碼格式（HEVC / H.264）的 CPU 保底軟體編碼器。
    pub fn cpu_fallback(self) -> EncoderKind {
        match self {
            EncoderKind::NvencHevc
            | EncoderKind::AmfHevc
            | EncoderKind::QsvHevc
            | EncoderKind::VideoToolboxHevc
            | EncoderKind::Libx265 => EncoderKind::Libx265,
            EncoderKind::NvencH264
            | EncoderKind::AmfH264
            | EncoderKind::QsvH264
            | EncoderKind::VideoToolboxH264
            | EncoderKind::Libx264 => EncoderKind::Libx264,
        }
    }

    /// 是否支援 10-bit 像素格式輸出（HEVC 家族普遍支援，H.264 硬體編碼多數僅限 8-bit）。
    pub fn supports_10bit_output(self) -> bool {
        matches!(
            self,
            EncoderKind::NvencHevc
                | EncoderKind::AmfHevc
                | EncoderKind::QsvHevc
                | EncoderKind::VideoToolboxHevc
                | EncoderKind::Libx265
        )
    }

    /// 該編碼器對單邊解析度的安全上限（避免超過硬體上限直接初始化失敗）。
    pub fn max_safe_dimension(self) -> u32 {
        match self {
            EncoderKind::NvencH264
            | EncoderKind::AmfH264
            | EncoderKind::QsvH264
            | EncoderKind::VideoToolboxH264 => 4096,
            EncoderKind::NvencHevc
            | EncoderKind::AmfHevc
            | EncoderKind::QsvHevc
            | EncoderKind::VideoToolboxHevc => 8192,
            EncoderKind::Libx265 | EncoderKind::Libx264 => 8192,
        }
    }

    pub fn label(self) -> String {
        let mode = if self.is_gpu() { "GPU 硬體加速" } else { "CPU 回退" };
        format!("{}（{mode}）", self.ffmpeg_name())
    }
}

/// 編碼器探測結果（含選用原因說明，供日誌顯示）。
#[derive(Debug, Clone)]
pub struct EncoderSelection {
    pub kind: EncoderKind,
    pub hwaccel: Option<&'static str>,
    pub reason: String,
}

/// 依優先順序回傳所有候選 GPU 編碼器。
pub fn gpu_candidates(prefer_hevc: bool) -> &'static [EncoderKind] {
    if prefer_hevc {
        &[
            EncoderKind::VideoToolboxHevc,
            EncoderKind::NvencHevc,
            EncoderKind::AmfHevc,
            EncoderKind::QsvHevc,
        ]
    } else {
        &[
            EncoderKind::VideoToolboxH264,
            EncoderKind::NvencH264,
            EncoderKind::AmfH264,
            EncoderKind::QsvH264,
        ]
    }
}

/// 從 `ffmpeg -encoders` 輸出選擇最佳編碼器（GPU 優先，無則回退 CPU）。
pub fn select_best_encoder(encoders_text: &str, prefer_hevc: bool, prefer_gpu: bool) -> EncoderKind {
    let has = |name: &str| encoders_text.contains(name);
    if prefer_gpu {
        for &candidate in gpu_candidates(prefer_hevc) {
            if has(candidate.ffmpeg_name()) {
                return candidate;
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

/// 對應編碼器的最佳硬體解碼方式（放在 `-i` 之前）。
pub fn hwaccel_for_encoder(encoder: EncoderKind) -> Option<&'static str> {
    match encoder {
        EncoderKind::NvencHevc | EncoderKind::NvencH264 => Some("cuda"),
        EncoderKind::VideoToolboxHevc | EncoderKind::VideoToolboxH264 => Some("videotoolbox"),
        EncoderKind::QsvHevc | EncoderKind::QsvH264 => Some("qsv"),
        EncoderKind::AmfHevc | EncoderKind::AmfH264 => Some("d3d11va"),
        EncoderKind::Libx265 | EncoderKind::Libx264 => None,
    }
}

/// 回傳各編碼器的速度與畫質最佳化參數。
pub fn encoder_tuning_args(encoder: EncoderKind) -> Vec<String> {
    let s = |v: &[&str]| v.iter().map(|x| (*x).to_string()).collect();
    match encoder {
        EncoderKind::NvencHevc | EncoderKind::NvencH264 => s(&[
            "-preset", "p4",
            "-tune", "hq",
            "-rc", "vbr",
            "-cq", "20",
            "-b:v", "0",
            "-spatial-aq", "1",
        ]),
        EncoderKind::AmfHevc | EncoderKind::AmfH264 => s(&[
            "-quality", "speed",
            "-rc", "cqp",
            "-qp_i", "20",
            "-qp_p", "20",
        ]),
        EncoderKind::QsvHevc | EncoderKind::QsvH264 => s(&[
            "-preset", "veryfast",
            "-global_quality", "20",
        ]),
        EncoderKind::VideoToolboxHevc | EncoderKind::VideoToolboxH264 => s(&["-q:v", "65"]),
        EncoderKind::Libx265 | EncoderKind::Libx264 => s(&[
            "-preset", "fast",
            "-crf", "20",
            "-threads", "0",
        ]),
    }
}

/// 回傳各編碼器的最精簡高相容性參數（用於進階參數在特定驅動／素材失敗時的回退重試）。
pub fn encoder_safe_compat_args(encoder: EncoderKind) -> Vec<String> {
    let s = |v: &[&str]| v.iter().map(|x| (*x).to_string()).collect();
    match encoder {
        EncoderKind::NvencHevc | EncoderKind::NvencH264 => s(&["-preset", "p4", "-cq", "22"]),
        EncoderKind::AmfHevc | EncoderKind::AmfH264 => s(&["-quality", "balanced"]),
        EncoderKind::QsvHevc | EncoderKind::QsvH264 => s(&["-preset", "medium"]),
        EncoderKind::VideoToolboxHevc | EncoderKind::VideoToolboxH264 => s(&["-q:v", "65"]),
        EncoderKind::Libx265 | EncoderKind::Libx264 => s(&[
            "-preset", "fast",
            "-crf", "20",
            "-threads", "0",
        ]),
    }
}

/// 實際以極小畫面測試該編碼器是否能在目前硬體與驅動下啟動。
pub fn probe_encoder_usable(ffmpeg_bin: &Path, encoder: EncoderKind) -> bool {
    let mut cmd = command_no_window(ffmpeg_bin);
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-f",
        "lavfi",
        "-i",
        "color=c=black:s=256x128:d=0.1:r=30",
        "-c:v",
        encoder.ffmpeg_name(),
    ]);
    if matches!(encoder, EncoderKind::NvencHevc | EncoderKind::NvencH264) {
        cmd.args(["-preset", "p4"]);
    }
    cmd.args(["-f", "null", "-"]);
    matches!(cmd.output(), Ok(out) if out.status.success())
}

/// 偵測並實際驗證目前系統 `ffmpeg` 可用的最佳編碼器與硬體解碼方案。
pub fn detect_video_encoder_with_probe(
    ffmpeg_bin: &str,
    prefer_hevc: bool,
    prefer_gpu: bool,
) -> EncoderSelection {
    let resolved = resolve_tool_path(ffmpeg_bin);
    let mut cmd = command_no_window(&resolved);
    let output = cmd.args(["-hide_banner", "-encoders"]).output();

    let text = match output {
        Ok(out) if out.status.success() => decode_output(&out.stdout),
        _ => {
            let fallback = if prefer_hevc {
                EncoderKind::Libx265
            } else {
                EncoderKind::Libx264
            };
            return EncoderSelection {
                kind: fallback,
                hwaccel: None,
                reason: "無法執行 ffmpeg -encoders，已回退 CPU".to_string(),
            };
        }
    };

    if prefer_gpu {
        let mut failed_names = Vec::new();
        for &candidate in gpu_candidates(prefer_hevc) {
            if text.contains(candidate.ffmpeg_name()) {
                if probe_encoder_usable(&resolved, candidate) {
                    let hwaccel = hwaccel_for_encoder(candidate);
                    let accel_note = hwaccel
                        .map(|h| format!("，搭配 {h} 硬體解碼"))
                        .unwrap_or_default();
                    return EncoderSelection {
                        kind: candidate,
                        hwaccel,
                        reason: format!("硬體探測通過{accel_note}"),
                    };
                }
                failed_names.push(candidate.ffmpeg_name());
            }
        }
        let cpu = select_best_encoder(&text, prefer_hevc, false);
        let reason = if failed_names.is_empty() {
            "FFmpeg 未編入 GPU 編碼器，已回退 CPU".to_string()
        } else {
            format!(
                "已嘗試 GPU 編碼器 [{}] 但無法初始化（可能缺少對應顯卡或驅動），已回退 CPU",
                failed_names.join(", ")
            )
        };
        return EncoderSelection {
            kind: cpu,
            hwaccel: None,
            reason,
        };
    }

    let cpu = select_best_encoder(&text, prefer_hevc, false);
    EncoderSelection {
        kind: cpu,
        hwaccel: None,
        reason: "使用者停用 GPU 加速，改用 CPU 多執行緒編碼".to_string(),
    }
}

/// 檢查 `ffmpeg -filters` 輸出文字是否同時包含 `zscale` 與 `tonemap` 濾鏡。
pub fn parse_tonemap_support(filters_text: &str) -> bool {
    let has_zscale = filters_text
        .lines()
        .any(|line| line.split_whitespace().nth(1) == Some("zscale"));
    let has_tonemap = filters_text
        .lines()
        .any(|line| line.split_whitespace().nth(1) == Some("tonemap"));
    has_zscale && has_tonemap
}

/// 偵測本機 `ffmpeg` 是否支援 `zscale` + `tonemap` 精準 HDR→SDR 色彩映射濾鏡。
pub fn detect_tonemap_support(ffmpeg_bin: &Path) -> bool {
    let output = command_no_window(ffmpeg_bin)
        .args(["-hide_banner", "-filters"])
        .output();
    match output {
        Ok(out) if out.status.success() => parse_tonemap_support(&decode_output(&out.stdout)),
        _ => false,
    }
}

/// 相容舊呼叫介面：直接回傳選中的 `EncoderKind`。
#[allow(dead_code)]
pub fn detect_video_encoder(ffmpeg_bin: &str, prefer_hevc: bool, prefer_gpu: bool) -> EncoderKind {
    detect_video_encoder_with_probe(ffmpeg_bin, prefer_hevc, prefer_gpu).kind
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hwaccel_and_tuning_args_match_encoder_family() {
        assert_eq!(hwaccel_for_encoder(EncoderKind::NvencHevc), Some("cuda"));
        assert_eq!(
            hwaccel_for_encoder(EncoderKind::VideoToolboxHevc),
            Some("videotoolbox")
        );
        assert_eq!(hwaccel_for_encoder(EncoderKind::AmfH264), Some("d3d11va"));
        assert_eq!(hwaccel_for_encoder(EncoderKind::QsvHevc), Some("qsv"));
        assert_eq!(hwaccel_for_encoder(EncoderKind::Libx265), None);

        let nv = encoder_tuning_args(EncoderKind::NvencHevc);
        assert!(nv.contains(&"-preset".to_string()));
        assert!(nv.contains(&"p4".to_string()));

        let cpu = encoder_tuning_args(EncoderKind::Libx265);
        assert!(cpu.contains(&"-threads".to_string()));
        assert!(cpu.contains(&"0".to_string()));
    }

    #[test]
    fn parses_tonemap_and_zscale_filter_support() {
        let supported = "\
 ... zscale            V->V       Apply resizing, colorspace and bit depth conversion.\n\
 ... tonemap           V->V       Conversion to/from different dynamic ranges.\n";
        assert!(parse_tonemap_support(supported));

        let missing_zscale = " ... tonemap           V->V       Conversion.\n";
        assert!(!parse_tonemap_support(missing_zscale));
    }
}
