//! FFmpeg 智慧規則引擎：
//!
//! 負責因應各種真實素材與硬體環境狀況進行自動決策與多層容錯調整：
//! 1. 輸入預檢與替代副檔名探測（防止缺檔或 `.png`/`.jpg` 切換導致整批中斷）。
//! 2. 視訊與音軌差異精準分流（`StreamCopy` / `AudioOnlyTranscode` / `FullTranscode` / `PhotoToClip`），
//!    自動為無音軌影片（如縮時攝影）補齊 48kHz 立體聲靜音軌，解決 concat 無聲或炸裂。
//! 3. 解析度偶數化、編碼器安全上限（避免 >4096 進 H.264 或 >8192 進硬體編碼器失敗）、
//!    `setsar=1` 與統一 `timescale=90000` 防時間軸飄移。
//! 4. 多層容錯重試階梯（GPU 硬解+硬編 → CPU 解+GPU 編 → 精簡相容 GPU/去 zscale → CPU 軟體保底），
//!    以及 Concat 無損失敗時的 `+genpts` 與重編救援。
//! 5. FFmpeg 錯誤分類與台灣用語中文診斷（過濾編譯組態洗版，不可重試的 I/O 錯誤立即中止）。

use crate::merge::{TargetVideoSpec, TimelineItemKind};
use crate::merge_encoder::{encoder_safe_compat_args, encoder_tuning_args, EncoderKind};
use crate::probe::SourceMediaInfo;
use std::fs;
use std::path::{Path, PathBuf};

/// 統一輸出的時間軸音軌預設規格。
pub const TARGET_AUDIO_SAMPLE_RATE: u32 = 48_000;
pub const TARGET_AUDIO_CHANNELS: u32 = 2;
/// 當無法從來源影片探測到 `time_base`（或純照片時間軸）時的預設視訊 timescale。
pub const DEFAULT_VIDEO_TIMESCALE: u32 = 90_000;

/// 合併前單筆輸入檔的預檢結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedItemPath {
    /// 原路徑存在且檔案大小 > 0。
    Found(PathBuf),
    /// 原路徑缺失，但在同目錄找到同名替代格式（例如 `.png` 改用既有的 `.jpg`）。
    Substituted {
        original: PathBuf,
        actual: PathBuf,
        reason: String,
    },
    /// 檔案不存在或大小為 0，無法交給 FFmpeg 處理。
    Missing { path: PathBuf, reason: String },
}

/// 單支影片片段的精準處理策略。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SegmentAction {
    /// 視訊、音訊與時間基準（`time_base`）皆與目標規格完全相容，可直接無損串流複製。
    StreamCopy,
    /// 視訊與音訊編碼皆相容，唯獨視訊 `time_base`（timescale）不一致：無損重封裝對齊（`-c copy`）。
    RemuxOnly {
        reason: String,
    },
    /// 視訊完全相容，但音軌缺失或規格（編碼／取樣率／聲道）不一致：僅重編／補齊音軌，視訊 `-c:v copy` 並對齊 timescale。
    AudioOnlyTranscode {
        inject_silence: bool,
        reason: String,
    },
    /// 視訊解析度、編碼、幀率、VFR、SAR、像素格式或 HDR→SDR 需統一：完整轉碼。
    FullTranscode {
        inject_silence: bool,
        reason: String,
    },
}

/// 單次 FFmpeg 執行嘗試計畫。
#[derive(Debug, Clone)]
pub struct FfmpegAttempt {
    pub label: String,
    pub args: Vec<String>,
}

/// FFmpeg 失敗錯誤分類（用於判斷是否該繼續降級重試或立即中止）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FfmpegErrorKind {
    /// 檔案不存在（重試無意義）。
    FileNotFound,
    /// 權限不足（重試無意義）。
    PermissionDenied,
    /// 磁碟空間不足（重試無意義）。
    DiskFull,
    /// 來源檔案損毀或非有效媒體（重試通常無意義）。
    InvalidInput,
    /// 硬體解碼／硬體加速失敗（可降級為 CPU 解碼重試）。
    HardwareAccelFailed,
    /// 濾鏡或色彩空間轉換失敗（如 `zscale` 不支援 unknown 色彩，可去濾鏡重試）。
    FilterOrColorspaceError,
    /// GPU 編碼器初始化失敗、顯存不足或超出並發／解析度上限（可降級精簡參數或 CPU 重試）。
    EncoderLimitOrOom,
    /// 其他編解碼或容器錯誤（可嘗試下一層容錯策略）。
    Other,
}

impl FfmpegErrorKind {
    /// 是否值得透過下一層降級策略進行自動重試。
    pub fn is_retryable(self) -> bool {
        !matches!(
            self,
            FfmpegErrorKind::FileNotFound
                | FfmpegErrorKind::PermissionDenied
                | FfmpegErrorKind::DiskFull
                | FfmpegErrorKind::InvalidInput
        )
    }
}

/// FFmpeg 錯誤診斷摘要。
#[derive(Debug, Clone)]
pub struct FfmpegErrorDiagnosis {
    pub kind: FfmpegErrorKind,
    pub chinese_hint: String,
    pub key_lines: Vec<String>,
}

/// 檢查輸入檔案是否存在且非空；若為照片缺檔，自動嘗試同目錄同主檔名的替代副檔名（`.png`/`.jpg`/`.jpeg`）。
pub fn resolve_merge_item_path(path: &Path, kind: &TimelineItemKind) -> ResolvedItemPath {
    if let Ok(meta) = fs::metadata(path) {
        if meta.is_file() && meta.len() > 0 {
            return ResolvedItemPath::Found(path.to_path_buf());
        }
        if meta.is_file() && meta.len() == 0 {
            return ResolvedItemPath::Missing {
                path: path.to_path_buf(),
                reason: "檔案大小為 0 位元組（空檔）".to_string(),
            };
        }
    }

    if *kind == TimelineItemKind::Photo {
        if let (Some(parent), Some(stem)) = (path.parent(), path.file_stem()) {
            let cur_ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            for alt_ext in ["jpg", "jpeg", "png"] {
                if alt_ext == cur_ext {
                    continue;
                }
                let candidate = parent.join(format!("{}.{alt_ext}", stem.to_string_lossy()));
                if let Ok(meta) = fs::metadata(&candidate) {
                    if meta.is_file() && meta.len() > 0 {
                        return ResolvedItemPath::Substituted {
                            original: path.to_path_buf(),
                            actual: candidate.clone(),
                            reason: format!(
                                "找不到預期的 .{}，已自動改用同目錄既有的 .{}",
                                if cur_ext.is_empty() { "照片" } else { &cur_ext },
                                alt_ext
                            ),
                        };
                    }
                }
            }
        }
    }

    ResolvedItemPath::Missing {
        path: path.to_path_buf(),
        reason: "找不到檔案（可能前置拼接失敗或已被移動／刪除）".to_string(),
    }
}

/// 將目標寬高對齊為偶數並限制於硬體安全上限內（維持原始長寬比）。
/// 回傳 `(調整後寬, 調整後高, 調整說明)`。
pub fn normalize_target_dimensions(
    width: u32,
    height: u32,
    max_safe_dim: u32,
) -> (u32, u32, Option<String>) {
    let mut w = width.max(2);
    let mut h = height.max(2);
    let mut notes = Vec::new();

    if max_safe_dim >= 2 && (w > max_safe_dim || h > max_safe_dim) {
        let scale = (max_safe_dim as f64 / w.max(h) as f64).min(1.0);
        // 針對常見 2:1 超高解析度照片（如 11904x5952）優先對齊標準 8K 7680x3840
        if max_safe_dim >= 7680 && w >= h.saturating_mul(2) && w > 7680 {
            w = 7680;
            h = 3840;
        } else {
            w = ((w as f64 * scale).round() as u32).max(2);
            h = ((h as f64 * scale).round() as u32).max(2);
        }
        notes.push(format!("超過編碼器安全上限 {max_safe_dim}px，自動縮放至 {w}x{h}"));
    }

    let even_w = (w & !1).max(2);
    let even_h = (h & !1).max(2);
    if even_w != w || even_h != h {
        notes.push(format!("奇數尺寸對齊為偶數 {even_w}x{even_h}"));
        w = even_w;
        h = even_h;
    }

    let note = if notes.is_empty() {
        None
    } else {
        Some(notes.join("；"))
    };
    (w, h, note)
}

/// 依單支影片探測資訊與目標規格，精準判斷應採用的處理規則。
pub fn decide_video_segment_action(
    info: &SourceMediaInfo,
    spec: &TargetVideoSpec,
) -> SegmentAction {
    let mut video_reasons = Vec::new();
    if spec.tonemap_to_sdr && (info.is_hdr() || info.is_bt2020_primaries()) {
        video_reasons.push("HDR/廣色域轉 SDR");
    }
    if info.width != Some(spec.width) || info.height != Some(spec.height) {
        video_reasons.push("解析度不同");
    }
    let codec_match = info
        .codec_name
        .as_deref()
        .map(|c| c.eq_ignore_ascii_case(&spec.codec_name))
        .unwrap_or(false);
    if !codec_match {
        video_reasons.push("視訊編碼不同");
    }
    let fps_match = info
        .fps
        .map(|f| (f - spec.fps).abs() < 0.15)
        .unwrap_or(true);
    if !fps_match {
        video_reasons.push("幀率不同");
    }
    if info.is_vfr() {
        video_reasons.push("可變幀率 (VFR) 轉定幀率");
    }
    if info.has_non_square_sar() {
        video_reasons.push("非 1:1 像素長寬比");
    }
    if info.is_full_range() && spec.tonemap_to_sdr {
        video_reasons.push("Full Range 轉標準 TV Range");
    }
    let pix_match = info
        .pix_fmt
        .as_deref()
        .map(|p| pix_fmt_compatible(p, &spec.pix_fmt))
        .unwrap_or(false);
    if !pix_match {
        video_reasons.push("像素格式不同");
    }

    let need_silence = spec.require_audio && !info.has_audio;
    let mut audio_reasons = Vec::new();
    if spec.require_audio {
        if !info.has_audio {
            audio_reasons.push("缺少音軌（自動補靜音）");
        } else {
            let ac_ok = info
                .audio_codec
                .as_deref()
                .map(|c| c.eq_ignore_ascii_case("aac"))
                .unwrap_or(false);
            if !ac_ok {
                audio_reasons.push("音訊編碼非 AAC");
            }
            if info.audio_sample_rate != Some(TARGET_AUDIO_SAMPLE_RATE) {
                audio_reasons.push("取樣率非 48kHz");
            }
            if info.audio_channels != Some(TARGET_AUDIO_CHANNELS) {
                audio_reasons.push("聲道數非立體聲");
            }
        }
    }

    if !video_reasons.is_empty() {
        let mut all = video_reasons;
        all.extend(audio_reasons);
        return SegmentAction::FullTranscode {
            inject_silence: need_silence,
            reason: all.join("、"),
        };
    }

    if !audio_reasons.is_empty() {
        return SegmentAction::AudioOnlyTranscode {
            inject_silence: need_silence,
            reason: audio_reasons.join("、"),
        };
    }

    if let Some(ts) = info.video_timescale {
        if ts != spec.video_timescale {
            return SegmentAction::RemuxOnly {
                reason: format!(
                    "時間基準 time_base 不同（1/{ts} → 1/{}）",
                    spec.video_timescale
                ),
            };
        }
    }

    SegmentAction::StreamCopy
}

fn pix_fmt_compatible(actual: &str, target: &str) -> bool {
    let a = actual.to_ascii_lowercase();
    let t = target.to_ascii_lowercase();
    if a == t {
        return true;
    }
    if t == "yuv420p" && a == "yuvj420p" {
        return true;
    }
    if (t == "yuv420p10le" || t == "p010le") && (a == "yuv420p10le" || a == "p010le") {
        return true;
    }
    false
}

/// 產生共用 FFmpeg 靜音 banner 與日誌等級前置旗標（避免編譯參數洗版）。
pub fn ffmpeg_common_prefix() -> Vec<String> {
    vec![
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "warning".to_string(),
        "-stats".to_string(),
        "-y".to_string(),
    ]
}

/// 組裝單支影片「無損重封裝對齊 timescale（`-c copy`）」參數。
pub fn build_remux_timescale_args(
    input: &Path,
    output: &Path,
    video_timescale: u32,
    require_audio: bool,
) -> Vec<String> {
    let mut args = ffmpeg_common_prefix();
    args.extend([
        "-i".to_string(),
        input.to_string_lossy().into_owned(),
        "-map".to_string(),
        "0:v:0".to_string(),
    ]);
    if require_audio {
        args.extend(["-map".to_string(), "0:a:0?".to_string()]);
    } else {
        args.push("-an".to_string());
    }
    args.extend([
        "-c".to_string(),
        "copy".to_string(),
        "-video_track_timescale".to_string(),
        video_timescale.to_string(),
        "-movflags".to_string(),
        "+faststart".to_string(),
        output.to_string_lossy().into_owned(),
    ]);
    args
}

/// 組裝單檔時間軸異常時之「無損重封裝重建時間戳（`+genpts`）」救援參數。
pub fn build_remux_genpts_repair_args(
    input: &Path,
    output: &Path,
    video_timescale: Option<u32>,
) -> Vec<String> {
    let mut args = ffmpeg_common_prefix();
    args.extend([
        "-fflags".to_string(),
        "+genpts+igndts".to_string(),
        "-i".to_string(),
        input.to_string_lossy().into_owned(),
        "-c".to_string(),
        "copy".to_string(),
        "-avoid_negative_ts".to_string(),
        "make_zero".to_string(),
    ]);
    if let Some(ts) = video_timescale {
        args.extend(["-video_track_timescale".to_string(), ts.to_string()]);
    }
    args.extend([
        "-movflags".to_string(),
        "+faststart".to_string(),
        output.to_string_lossy().into_owned(),
    ]);
    args
}

/// 產生無損重封裝對齊 timescale 之重試計畫（優先無損重封裝，失敗則自動退回完整轉碼）。
pub fn build_remux_only_attempts(
    input: &Path,
    output: &Path,
    spec: &TargetVideoSpec,
    encoder: EncoderKind,
    hwaccel: Option<&str>,
    use_tonemap_filter: bool,
) -> Vec<FfmpegAttempt> {
    let mut attempts = vec![FfmpegAttempt {
        label: format!(
            "無損重封裝對齊時間基準 (timescale={})",
            spec.video_timescale
        ),
        args: build_remux_timescale_args(input, output, spec.video_timescale, spec.require_audio),
    }];
    attempts.extend(build_video_transcode_attempts(
        input,
        output,
        spec,
        encoder,
        hwaccel,
        use_tonemap_filter,
        false,
        false,
    ));
    attempts
}

/// 若目標時間軸來源影片無 B-frame 且編碼器支援，附加 `-bf 0` 確保銜接點 PTS/DTS 單調遞增。
fn push_bframe_align_args(
    args: &mut Vec<String>,
    spec: &TargetVideoSpec,
    encoder: EncoderKind,
    safe_compat: bool,
) {
    if !spec.disable_b_frames || safe_compat {
        return;
    }
    if matches!(
        encoder,
        EncoderKind::NvencHevc
            | EncoderKind::NvencH264
            | EncoderKind::QsvHevc
            | EncoderKind::QsvH264
            | EncoderKind::Libx264
            | EncoderKind::Libx265
    ) {
        args.extend(["-bf".to_string(), "0".to_string()]);
    }
}

/// 組裝單支影片「僅音訊統一（視訊無損 `-c:v copy`）」參數。
pub fn build_audio_only_args(
    input: &Path,
    output: &Path,
    inject_silence: bool,
    video_timescale: u32,
) -> Vec<String> {
    let mut args = ffmpeg_common_prefix();
    args.extend([
        "-i".to_string(),
        input.to_string_lossy().into_owned(),
    ]);
    if inject_silence {
        args.extend([
            "-f".to_string(),
            "lavfi".to_string(),
            "-i".to_string(),
            format!(
                "anullsrc=channel_layout=stereo:sample_rate={TARGET_AUDIO_SAMPLE_RATE}"
            ),
            "-map".to_string(),
            "0:v:0".to_string(),
            "-map".to_string(),
            "1:a:0".to_string(),
            "-shortest".to_string(),
        ]);
    } else {
        args.extend([
            "-map".to_string(),
            "0:v:0".to_string(),
            "-map".to_string(),
            "0:a:0".to_string(),
        ]);
    }
    args.extend([
        "-c:v".to_string(),
        "copy".to_string(),
        "-c:a".to_string(),
        "aac".to_string(),
        "-b:a".to_string(),
        "192k".to_string(),
        "-ar".to_string(),
        TARGET_AUDIO_SAMPLE_RATE.to_string(),
        "-ac".to_string(),
        TARGET_AUDIO_CHANNELS.to_string(),
        "-video_track_timescale".to_string(),
        video_timescale.to_string(),
        "-movflags".to_string(),
        "+faststart".to_string(),
        output.to_string_lossy().into_owned(),
    ]);
    args
}

/// 組裝單支影片完整轉碼參數（支援硬體解碼、補靜音、tonemap、精簡相容模式與統一 timescale）。
pub fn build_video_transcode_args(
    input: &Path,
    output: &Path,
    spec: &TargetVideoSpec,
    encoder: EncoderKind,
    hwaccel: Option<&str>,
    use_tonemap_filter: bool,
    inject_silence: bool,
    safe_compat: bool,
) -> Vec<String> {
    let target_pix = resolve_encoder_pix_fmt(&spec.pix_fmt, encoder);
    let fps_expr = spec.effective_fps_expr();
    let mut vf = format!(
        "scale={}:{}:force_original_aspect_ratio=decrease:flags=lanczos,pad={}:{}:(ow-iw)/2:(oh-ih)/2,setsar=1,fps={fps_expr}",
        spec.width, spec.height, spec.width, spec.height
    );
    if spec.tonemap_to_sdr {
        if use_tonemap_filter {
            vf.push_str(",zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,tonemap=tonemap=hable:desat=0,zscale=t=bt709:m=bt709:r=tv,format=yuv420p");
        } else {
            vf.push_str(",format=yuv420p");
        }
    } else {
        vf.push_str(&format!(",format={target_pix}"));
    }

    let mut args = ffmpeg_common_prefix();
    if let Some(accel) = hwaccel {
        args.push("-hwaccel".to_string());
        args.push(accel.to_string());
    }
    args.extend([
        "-i".to_string(),
        input.to_string_lossy().into_owned(),
    ]);

    if inject_silence {
        args.extend([
            "-f".to_string(),
            "lavfi".to_string(),
            "-i".to_string(),
            format!(
                "anullsrc=channel_layout=stereo:sample_rate={TARGET_AUDIO_SAMPLE_RATE}"
            ),
            "-map".to_string(),
            "0:v:0".to_string(),
            "-map".to_string(),
            "1:a:0".to_string(),
        ]);
    } else if spec.require_audio {
        args.extend([
            "-map".to_string(),
            "0:v:0".to_string(),
            "-map".to_string(),
            "0:a:0?".to_string(),
        ]);
    } else {
        args.extend(["-map".to_string(), "0:v:0".to_string(), "-an".to_string()]);
    }

    args.extend([
        "-vf".to_string(),
        vf,
        "-c:v".to_string(),
        encoder.ffmpeg_name().to_string(),
        "-pix_fmt".to_string(),
        target_pix,
    ]);
    if safe_compat {
        args.extend(encoder_safe_compat_args(encoder));
    } else {
        args.extend(encoder_tuning_args(encoder));
    }
    push_bframe_align_args(&mut args, spec, encoder, safe_compat);

    if spec.tonemap_to_sdr {
        args.extend([
            "-colorspace".to_string(),
            "bt709".to_string(),
            "-color_primaries".to_string(),
            "bt709".to_string(),
            "-color_trc".to_string(),
            "bt709".to_string(),
            "-color_range".to_string(),
            "tv".to_string(),
        ]);
    }

    if spec.require_audio {
        args.extend([
            "-c:a".to_string(),
            "aac".to_string(),
            "-b:a".to_string(),
            "192k".to_string(),
            "-ar".to_string(),
            TARGET_AUDIO_SAMPLE_RATE.to_string(),
            "-ac".to_string(),
            TARGET_AUDIO_CHANNELS.to_string(),
        ]);
        if inject_silence {
            args.push("-shortest".to_string());
        }
    }

    args.extend([
        "-video_track_timescale".to_string(),
        spec.video_timescale.to_string(),
        "-movflags".to_string(),
        "+faststart".to_string(),
        output.to_string_lossy().into_owned(),
    ]);
    args
}

/// 產生影片轉碼的多層容錯重試計畫（由快至穩自動降級）。
pub fn build_video_transcode_attempts(
    input: &Path,
    output: &Path,
    spec: &TargetVideoSpec,
    encoder: EncoderKind,
    hwaccel: Option<&str>,
    use_tonemap_filter: bool,
    inject_silence: bool,
    audio_only: bool,
) -> Vec<FfmpegAttempt> {
    let mut attempts = Vec::new();
    if audio_only {
        attempts.push(FfmpegAttempt {
            label: format!(
                "視訊無損複製 + 音軌統一 (timescale={})",
                spec.video_timescale
            ),
            args: build_audio_only_args(input, output, inject_silence, spec.video_timescale),
        });
    }

    if encoder.is_gpu() {
        if hwaccel.is_some() {
            attempts.push(FfmpegAttempt {
                label: format!(
                    "硬體解碼 ({}) + {}",
                    hwaccel.unwrap_or("auto"),
                    encoder.ffmpeg_name()
                ),
                args: build_video_transcode_args(
                    input,
                    output,
                    spec,
                    encoder,
                    hwaccel,
                    use_tonemap_filter,
                    inject_silence,
                    false,
                ),
            });
        }
        attempts.push(FfmpegAttempt {
            label: format!("CPU 解碼 + {}", encoder.ffmpeg_name()),
            args: build_video_transcode_args(
                input,
                output,
                spec,
                encoder,
                None,
                use_tonemap_filter,
                inject_silence,
                false,
            ),
        });
        attempts.push(FfmpegAttempt {
            label: format!("精簡相容模式 ({}，關閉進階濾鏡)", encoder.ffmpeg_name()),
            args: build_video_transcode_args(
                input,
                output,
                spec,
                encoder,
                None,
                false,
                inject_silence,
                true,
            ),
        });
    } else if use_tonemap_filter {
        attempts.push(FfmpegAttempt {
            label: format!("{}（含 HDR→SDR 色彩映射）", encoder.ffmpeg_name()),
            args: build_video_transcode_args(
                input,
                output,
                spec,
                encoder,
                None,
                true,
                inject_silence,
                false,
            ),
        });
    }

    let cpu = encoder.cpu_fallback();
    attempts.push(FfmpegAttempt {
        label: format!("CPU 軟體編碼保底 ({})", cpu.ffmpeg_name()),
        args: build_video_transcode_args(
            input,
            output,
            spec,
            cpu,
            None,
            false,
            inject_silence,
            true,
        ),
    });

    attempts
}

/// 組裝 360° 照片轉靜態影片片段參數（統一 BT.709 / TV Range / `setsar=1` / 對齊目標 `timescale` 與無 B-frame）。
pub fn build_photo_clip_args(
    photo_path: &Path,
    output: &Path,
    duration_secs: f64,
    spec: &TargetVideoSpec,
    encoder: EncoderKind,
    safe_compat: bool,
) -> Vec<String> {
    let dur = duration_secs.max(0.5);
    let target_pix = resolve_encoder_pix_fmt(&spec.pix_fmt, encoder);
    let fps_expr = spec.effective_fps_expr();
    let vf = format!(
        "scale={}:{}:force_original_aspect_ratio=decrease:flags=lanczos,pad={}:{}:(ow-iw)/2:(oh-ih)/2,setsar=1,fps={fps_expr},format={target_pix}",
        spec.width, spec.height, spec.width, spec.height
    );
    let mut args = ffmpeg_common_prefix();
    args.extend([
        "-loop".to_string(),
        "1".to_string(),
        "-framerate".to_string(),
        fps_expr,
        "-t".to_string(),
        format!("{dur:.2}"),
        "-i".to_string(),
        photo_path.to_string_lossy().into_owned(),
    ]);
    if spec.require_audio {
        args.extend([
            "-f".to_string(),
            "lavfi".to_string(),
            "-t".to_string(),
            format!("{dur:.2}"),
            "-i".to_string(),
            format!(
                "anullsrc=channel_layout=stereo:sample_rate={TARGET_AUDIO_SAMPLE_RATE}"
            ),
            "-map".to_string(),
            "0:v:0".to_string(),
            "-map".to_string(),
            "1:a:0".to_string(),
        ]);
    } else {
        args.extend(["-map".to_string(), "0:v:0".to_string(), "-an".to_string()]);
    }
    args.extend([
        "-vf".to_string(),
        vf,
        "-c:v".to_string(),
        encoder.ffmpeg_name().to_string(),
        "-pix_fmt".to_string(),
        target_pix,
    ]);
    if safe_compat {
        args.extend(encoder_safe_compat_args(encoder));
    } else {
        args.extend(encoder_tuning_args(encoder));
    }
    push_bframe_align_args(&mut args, spec, encoder, safe_compat);
    args.extend([
        "-colorspace".to_string(),
        "bt709".to_string(),
        "-color_primaries".to_string(),
        "bt709".to_string(),
        "-color_trc".to_string(),
        "bt709".to_string(),
        "-color_range".to_string(),
        "tv".to_string(),
    ]);
    if spec.require_audio {
        args.extend([
            "-c:a".to_string(),
            "aac".to_string(),
            "-b:a".to_string(),
            "192k".to_string(),
            "-ar".to_string(),
            TARGET_AUDIO_SAMPLE_RATE.to_string(),
            "-ac".to_string(),
            TARGET_AUDIO_CHANNELS.to_string(),
            "-shortest".to_string(),
        ]);
    }
    args.extend([
        "-video_track_timescale".to_string(),
        spec.video_timescale.to_string(),
        "-movflags".to_string(),
        "+faststart".to_string(),
        output.to_string_lossy().into_owned(),
    ]);
    args
}

/// 產生照片轉影片片段的多層容錯重試計畫（GPU 最佳 → GPU 精簡相容 → CPU 保底）。
pub fn build_photo_clip_attempts(
    photo_path: &Path,
    output: &Path,
    duration_secs: f64,
    spec: &TargetVideoSpec,
    encoder: EncoderKind,
) -> Vec<FfmpegAttempt> {
    let mut attempts = Vec::new();
    if encoder.is_gpu() {
        attempts.push(FfmpegAttempt {
            label: format!("GPU 編碼照片片段 ({})", encoder.ffmpeg_name()),
            args: build_photo_clip_args(photo_path, output, duration_secs, spec, encoder, false),
        });
        attempts.push(FfmpegAttempt {
            label: format!("GPU 精簡相容模式 ({})", encoder.ffmpeg_name()),
            args: build_photo_clip_args(photo_path, output, duration_secs, spec, encoder, true),
        });
    }
    let cpu = encoder.cpu_fallback();
    attempts.push(FfmpegAttempt {
        label: format!("CPU 軟體編碼照片保底 ({})", cpu.ffmpeg_name()),
        args: build_photo_clip_args(photo_path, output, duration_secs, spec, cpu, true),
    });
    attempts
}

/// 產生 Concat 時間軸拼接的多層容錯重試計畫（極速無損 → `+genpts` 重建時間戳 → 轉碼救援）。
/// 產生 Concat 重編合併救援計畫（當無損拼接失敗或時間軸驗證不健康時自動觸發）。
pub fn build_concat_reencode_attempts(
    concat_list: &Path,
    output: &Path,
    spec: &TargetVideoSpec,
    encoder: EncoderKind,
) -> Vec<FfmpegAttempt> {
    let list_str = concat_list.to_string_lossy().into_owned();
    let out_str = output.to_string_lossy().into_owned();
    let fps_expr = spec.effective_fps_expr();

    let build_reencode_concat = |enc: EncoderKind| {
        let target_pix = resolve_encoder_pix_fmt(&spec.pix_fmt, enc);
        let mut args = ffmpeg_common_prefix();
        args.extend([
            "-fflags".to_string(),
            "+genpts".to_string(),
            "-f".to_string(),
            "concat".to_string(),
            "-safe".to_string(),
            "0".to_string(),
            "-i".to_string(),
            list_str.clone(),
            "-vf".to_string(),
            format!("fps={fps_expr}"),
            "-c:v".to_string(),
            enc.ffmpeg_name().to_string(),
            "-pix_fmt".to_string(),
            target_pix,
        ]);
        args.extend(encoder_safe_compat_args(enc));
        if spec.require_audio {
            args.extend([
                "-c:a".to_string(),
                "aac".to_string(),
                "-b:a".to_string(),
                "192k".to_string(),
                "-ar".to_string(),
                TARGET_AUDIO_SAMPLE_RATE.to_string(),
                "-ac".to_string(),
                TARGET_AUDIO_CHANNELS.to_string(),
            ]);
        } else {
            args.push("-an".to_string());
        }
        args.extend([
            "-video_track_timescale".to_string(),
            spec.video_timescale.to_string(),
            "-movflags".to_string(),
            "+faststart".to_string(),
            out_str.clone(),
        ]);
        args
    };

    let mut attempts = Vec::new();
    if encoder.is_gpu() {
        attempts.push(FfmpegAttempt {
            label: format!("無損拼接不相容，改以 GPU 重編合併 ({})", encoder.ffmpeg_name()),
            args: build_reencode_concat(encoder),
        });
    }
    let cpu = encoder.cpu_fallback();
    attempts.push(FfmpegAttempt {
        label: format!("最終保底：CPU 重編合併 ({})", cpu.ffmpeg_name()),
        args: build_reencode_concat(cpu),
    });
    attempts
}

/// 產生 Concat 時間軸拼接的多層容錯重試計畫（極速無損 → `+genpts` 重建時間戳 → 轉碼救援）。
pub fn build_concat_attempts(
    concat_list: &Path,
    output: &Path,
    spec: &TargetVideoSpec,
    encoder: EncoderKind,
) -> Vec<FfmpegAttempt> {
    let list_str = concat_list.to_string_lossy().into_owned();
    let out_str = output.to_string_lossy().into_owned();

    let mut copy_args = ffmpeg_common_prefix();
    copy_args.extend([
        "-f".to_string(),
        "concat".to_string(),
        "-safe".to_string(),
        "0".to_string(),
        "-i".to_string(),
        list_str.clone(),
        "-c".to_string(),
        "copy".to_string(),
        "-video_track_timescale".to_string(),
        spec.video_timescale.to_string(),
        "-movflags".to_string(),
        "+faststart".to_string(),
        out_str.clone(),
    ]);

    let mut genpts_args = ffmpeg_common_prefix();
    genpts_args.extend([
        "-fflags".to_string(),
        "+genpts+igndts".to_string(),
        "-f".to_string(),
        "concat".to_string(),
        "-safe".to_string(),
        "0".to_string(),
        "-i".to_string(),
        list_str.clone(),
        "-c".to_string(),
        "copy".to_string(),
        "-avoid_negative_ts".to_string(),
        "make_zero".to_string(),
        "-video_track_timescale".to_string(),
        spec.video_timescale.to_string(),
        "-movflags".to_string(),
        "+faststart".to_string(),
        out_str.clone(),
    ]);

    let mut attempts = vec![
        FfmpegAttempt {
            label: format!("無損串流拼接 (-c copy, timescale={})", spec.video_timescale),
            args: copy_args,
        },
        FfmpegAttempt {
            label: "重建時間戳無損拼接 (+genpts)".to_string(),
            args: genpts_args,
        },
    ];
    attempts.extend(build_concat_reencode_attempts(concat_list, output, spec, encoder));
    attempts
}

/// 依編碼器選擇合適的像素格式（NVENC 10-bit 須使用 `p010le` 而非 `yuv420p10le`）。
pub fn resolve_encoder_pix_fmt(target_pix_fmt: &str, encoder: EncoderKind) -> String {
    let lower = target_pix_fmt.to_ascii_lowercase();
    let want_10bit = lower.contains("10le") || lower.contains("p010");
    if want_10bit && encoder.supports_10bit_output() {
        match encoder {
            EncoderKind::NvencHevc | EncoderKind::QsvHevc | EncoderKind::AmfHevc => {
                "p010le".to_string()
            }
            EncoderKind::VideoToolboxHevc => "p010le".to_string(),
            EncoderKind::Libx265 => "yuv420p10le".to_string(),
            _ => "yuv420p".to_string(),
        }
    } else {
        "yuv420p".to_string()
    }
}

/// 過濾 FFmpeg 的版本／組態洗版列，萃取出真正關鍵的錯誤訊息並分類給予中文診斷。
pub fn classify_and_diagnose_ffmpeg_error(raw_lines: &[String]) -> FfmpegErrorDiagnosis {
    let key_lines: Vec<String> = raw_lines
        .iter()
        .map(|s| s.trim())
        .filter(|s| {
            !s.is_empty()
                && !s.starts_with("ffmpeg version ")
                && !s.starts_with("built with ")
                && !s.starts_with("configuration:")
                && !s.starts_with("libav")
                && !s.starts_with("libsw")
                && !s.starts_with("libpostproc")
                && !s.starts_with("frame=")
        })
        .map(String::from)
        .collect();

    let joined = key_lines.join("\n").to_ascii_lowercase();

    let (kind, hint) = if joined.contains("no such file or directory")
        || joined.contains("error opening input file")
    {
        (
            FfmpegErrorKind::FileNotFound,
            "找不到輸入檔案，可能前置拼接未產生該檔、格式不符（如設定為 PNG 但輸出為 JPG）或檔案已被刪除。",
        )
    } else if joined.contains("permission denied") {
        (
            FfmpegErrorKind::PermissionDenied,
            "檔案權限不足或正被其他程式鎖定占用，請確認檔案未被播放器開啟。",
        )
    } else if joined.contains("no space left on device") || joined.contains("not enough space") {
        (
            FfmpegErrorKind::DiskFull,
            "目標或暫存磁碟空間不足，請清理空間或更換暫存磁碟。",
        )
    } else if joined.contains("invalid data found when processing input")
        || joined.contains("moov atom not found")
    {
        (
            FfmpegErrorKind::InvalidInput,
            "輸入檔結構損毀或不完整（例如前一次寫入中斷），建議重新轉檔該筆素材。",
        )
    } else if joined.contains("zscale")
        || joined.contains("no path between colorspaces")
        || joined.contains("tonemap")
        || joined.contains("filtergraph")
    {
        (
            FfmpegErrorKind::FilterOrColorspaceError,
            "HDR/色彩空間濾鏡無法直接處理此素材屬性，將改用安全 BT.709 模式重試。",
        )
    } else if joined.contains("hwaccel")
        || joined.contains("cuvid")
        || joined.contains("cuda")
        || joined.contains("d3d11")
        || joined.contains("videotoolbox")
    {
        (
            FfmpegErrorKind::HardwareAccelFailed,
            "GPU 硬體解碼／加速初始化失敗，將自動切換為 CPU 解碼或軟體編碼重試。",
        )
    } else if joined.contains("nvenc")
        || joined.contains("out of memory")
        || joined.contains("incompatible client key")
        || joined.contains("maximum number of")
        || joined.contains("exceeds")
        || joined.contains("not divisible by 2")
        || joined.contains("cannot load")
        || joined.contains("error while opening encoder")
    {
        (
            FfmpegErrorKind::EncoderLimitOrOom,
            "硬體編碼器無法開啟（可能超過解析度／並發上限或顯存不足），將自動降級參數或改用 CPU 編碼重試。",
        )
    } else {
        (
            FfmpegErrorKind::Other,
            "FFmpeg 轉碼過程發生異常，將嘗試下一層容錯規則。",
        )
    };

    let tail = if key_lines.len() > 8 {
        key_lines[key_lines.len() - 8..].to_vec()
    } else {
        key_lines
    };

    FfmpegErrorDiagnosis {
        kind,
        chinese_hint: hint.to_string(),
        key_lines: tail,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_missing_png_by_substituting_existing_jpg() {
        let dir = std::env::temp_dir().join("insv_stitch_test_rules_sub");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let existing_jpg = dir.join("IMG_20270101_123745_00_024.jpg");
        fs::write(&existing_jpg, b"fake-jpeg-data").unwrap();
        let wanted_png = dir.join("IMG_20270101_123745_00_024.png");

        let res = resolve_merge_item_path(&wanted_png, &TimelineItemKind::Photo);
        let _ = fs::remove_dir_all(&dir);

        match res {
            ResolvedItemPath::Substituted { actual, .. } => assert_eq!(actual, existing_jpg),
            other => panic!("預期應自動改用既有 jpg，實際：{other:?}"),
        }
    }

    #[test]
    fn treats_zero_byte_file_as_missing() {
        let dir = std::env::temp_dir().join("insv_stitch_test_rules_zero");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let empty = dir.join("broken.mp4");
        fs::write(&empty, b"").unwrap();

        let res = resolve_merge_item_path(&empty, &TimelineItemKind::Video);
        let _ = fs::remove_dir_all(&dir);

        assert!(matches!(res, ResolvedItemPath::Missing { .. }));
    }

    #[test]
    fn decides_audio_only_transcode_when_video_matches_but_audio_differs_or_missing() {
        let spec = TargetVideoSpec {
            width: 5760,
            height: 2880,
            fps: 30.0,
            fps_expr: "30000/1001".to_string(),
            codec_name: "hevc".to_string(),
            pix_fmt: "yuv420p".to_string(),
            video_timescale: 30_000,
            disable_b_frames: true,
            tonemap_to_sdr: false,
            require_audio: true,
        };
        let silent_video = SourceMediaInfo {
            width: Some(5760),
            height: Some(2880),
            codec_name: Some("hevc".to_string()),
            fps: Some(30.0),
            video_timescale: Some(30_000),
            pix_fmt: Some("yuv420p".to_string()),
            has_audio: false,
            ..Default::default()
        };
        let action = decide_video_segment_action(&silent_video, &spec);
        assert!(matches!(
            action,
            SegmentAction::AudioOnlyTranscode {
                inject_silence: true,
                ..
            }
        ));

        let ambisonic_video = SourceMediaInfo {
            has_audio: true,
            audio_codec: Some("aac".to_string()),
            audio_sample_rate: Some(48_000),
            audio_channels: Some(4),
            ..silent_video.clone()
        };
        let action2 = decide_video_segment_action(&ambisonic_video, &spec);
        assert!(matches!(
            action2,
            SegmentAction::AudioOnlyTranscode {
                inject_silence: false,
                ..
            }
        ));

        let perfect_video = SourceMediaInfo {
            audio_channels: Some(2),
            ..ambisonic_video
        };
        assert_eq!(
            decide_video_segment_action(&perfect_video, &spec),
            SegmentAction::StreamCopy
        );

        let mismatched_ts = SourceMediaInfo {
            video_timescale: Some(90_000),
            ..perfect_video
        };
        assert!(matches!(
            decide_video_segment_action(&mismatched_ts, &spec),
            SegmentAction::RemuxOnly { .. }
        ));
    }

    #[test]
    fn photo_clip_aligns_target_timescale_fps_expr_and_disables_bframes() {
        let spec = TargetVideoSpec {
            width: 5760,
            height: 2880,
            fps: 29.97,
            fps_expr: "30000/1001".to_string(),
            codec_name: "hevc".to_string(),
            pix_fmt: "yuv420p".to_string(),
            video_timescale: 30_000,
            disable_b_frames: true,
            tonemap_to_sdr: false,
            require_audio: true,
        };
        let args = build_photo_clip_args(
            Path::new("pic.png"),
            Path::new("seg.mp4"),
            5.0,
            &spec,
            EncoderKind::NvencHevc,
            false,
        );
        let ts_pair = args.windows(2).find(|w| w[0] == "-video_track_timescale");
        assert_eq!(ts_pair.map(|w| w[1].as_str()), Some("30000"));
        let fps_pair = args.windows(2).find(|w| w[0] == "-framerate");
        assert_eq!(fps_pair.map(|w| w[1].as_str()), Some("30000/1001"));
        let bf_pair = args.windows(2).find(|w| w[0] == "-bf");
        assert_eq!(bf_pair.map(|w| w[1].as_str()), Some("0"));
    }

    #[test]
    fn normalizes_odd_and_oversized_dimensions() {
        let (w, h, note) = normalize_target_dimensions(11904, 5952, 8192);
        assert_eq!((w, h), (7680, 3840));
        assert!(note.is_some());

        let (ew, eh, enote) = normalize_target_dimensions(1921, 961, 8192);
        assert_eq!((ew, eh), (1920, 960));
        assert!(enote.is_some());
    }

    #[test]
    fn builds_multi_tier_retry_ladder_and_classifies_errors() {
        let spec = TargetVideoSpec {
            width: 5760,
            height: 2880,
            fps: 30.0,
            fps_expr: "30/1".to_string(),
            codec_name: "hevc".to_string(),
            pix_fmt: "yuv420p10le".to_string(),
            video_timescale: 30_000,
            disable_b_frames: true,
            tonemap_to_sdr: false,
            require_audio: true,
        };
        let attempts = build_video_transcode_attempts(
            Path::new("in.mp4"),
            Path::new("out.mp4"),
            &spec,
            EncoderKind::NvencHevc,
            Some("cuda"),
            false,
            true,
            false,
        );
        assert_eq!(attempts.len(), 4);
        assert!(attempts[0].args.contains(&"-hwaccel".to_string()));
        assert!(attempts[0].args.contains(&"p010le".to_string()));
        assert!(attempts[0].args.contains(&"-hide_banner".to_string()));
        assert!(attempts[3].args.contains(&"libx265".to_string()));
        assert!(attempts[3].args.contains(&"yuv420p10le".to_string()));

        let diag = classify_and_diagnose_ffmpeg_error(&[
            "ffmpeg version 9.0-full_build".to_string(),
            "configuration: --enable-gpl".to_string(),
            "Error opening input file output\\IMG_024.png.".to_string(),
            "Error opening input files: No such file or directory".to_string(),
        ]);
        assert_eq!(diag.kind, FfmpegErrorKind::FileNotFound);
        assert!(!diag.kind.is_retryable());
        assert_eq!(diag.key_lines.len(), 2);

        let diag_zscale = classify_and_diagnose_ffmpeg_error(&[
            "[Parsed_zscale_3] code 3074: no path between colorspaces".to_string(),
        ]);
        assert_eq!(diag_zscale.kind, FfmpegErrorKind::FilterOrColorspaceError);
        assert!(diag_zscale.kind.is_retryable());
    }
}
