//! GUI 各按鈕、欄位、演算法與轉檔選項的滑鼠懸停說明文字（依目前語言檔動態查詢）。

use crate::i18n::t;

// === 環境健檢 ===
pub(crate) fn run_doctor() -> String { t("tip.run_doctor") }
pub(crate) fn clean_tmp() -> String { t("tip.clean_tmp") }

// === 掃描與轉檔 ===
pub(crate) fn scan_input() -> String { t("tip.scan_input") }
pub(crate) fn filter_from() -> String { t("tip.filter_from") }
pub(crate) fn filter_to() -> String { t("tip.filter_to") }
pub(crate) fn stitch_dry_run() -> String { t("tip.stitch_dry_run") }
pub(crate) fn scan_btn() -> String { t("tip.scan_btn") }
pub(crate) fn start_stitch() -> String { t("tip.start_stitch") }

// === 時間軸合併 ===
pub(crate) fn stitch_auto_merge() -> String { t("tip.stitch_auto_merge") }
pub(crate) fn merge_input_dir() -> String { t("tip.merge_input_dir") }
pub(crate) fn merge_output_path() -> String { t("tip.merge_output_path") }
pub(crate) fn merge_include_photos() -> String { t("tip.merge_include_photos") }
pub(crate) fn merge_photo_duration() -> String { t("tip.merge_photo_duration") }
pub(crate) fn merge_force_sdr() -> String { t("tip.merge_force_sdr") }
pub(crate) fn merge_prefer_gpu() -> String { t("tip.merge_prefer_gpu") }
pub(crate) fn merge_dry_run() -> String { t("tip.merge_dry_run") }
pub(crate) fn merge_start() -> String { t("tip.merge_start") }

// === 設定：路徑與外部工具 ===
pub(crate) fn sdk_exe() -> String { t("tip.sdk_exe") }
pub(crate) fn models_dir() -> String { t("tip.models_dir") }
pub(crate) fn temp_dir() -> String { t("tip.temp_dir") }
pub(crate) fn output_dir() -> String { t("tip.output_dir") }
pub(crate) fn ffprobe() -> String { t("tip.ffprobe") }
pub(crate) fn ffmpeg() -> String { t("tip.ffmpeg") }
pub(crate) fn exiftool() -> String { t("tip.exiftool") }
pub(crate) fn spatial_media() -> String { t("tip.spatial_media") }
pub(crate) fn output_size() -> String { t("tip.output_size") }
pub(crate) fn bitrate() -> String { t("tip.bitrate") }

// === 拼接演算法 ===
pub(crate) fn stitch_optflow() -> String { t("tip.stitch_optflow") }
pub(crate) fn stitch_aistitch() -> String { t("tip.stitch_aistitch") }
pub(crate) fn stitch_template() -> String { t("tip.stitch_template") }
pub(crate) fn stitch_dynamic() -> String { t("tip.stitch_dynamic") }

// === HDR 模式 ===
pub(crate) fn hdr_off() -> String { t("tip.hdr_off") }
pub(crate) fn hdr_auto() -> String { t("tip.hdr_auto") }
pub(crate) fn hdr_dolby() -> String { t("tip.hdr_dolby") }

// === 轉檔功能核取方塊 ===
pub(crate) fn h265() -> String { t("tip.h265") }
pub(crate) fn ten_bit() -> String { t("tip.10bit") }
pub(crate) fn deflicker() -> String { t("tip.deflicker") }
pub(crate) fn flowstate() -> String { t("tip.flowstate") }
pub(crate) fn direction_lock() -> String { t("tip.direction_lock") }
pub(crate) fn stitch_fusion() -> String { t("tip.stitch_fusion") }
pub(crate) fn denoise() -> String { t("tip.denoise") }
pub(crate) fn defringe() -> String { t("tip.defringe") }
pub(crate) fn spatial_media_inject() -> String { t("tip.spatial_media_inject") }
pub(crate) fn preserve_metadata() -> String { t("tip.preserve_metadata") }

// === 設定頁按鈕 ===
pub(crate) fn save_config() -> String { t("tip.save_config") }
pub(crate) fn reset_config() -> String { t("tip.reset_config") }

// === 進階 SDK 設定 ===
pub(crate) fn debug_log() -> String { t("tip.debug_log") }
pub(crate) fn log_level() -> String { t("tip.log_level") }
pub(crate) fn log_file() -> String { t("tip.log_file") }
pub(crate) fn colorplus() -> String { t("tip.colorplus") }
pub(crate) fn coolingshell() -> String { t("tip.coolingshell") }
pub(crate) fn accessory_type() -> String { t("tip.accessory_type") }
pub(crate) fn disable_cuda() -> String { t("tip.disable_cuda") }
pub(crate) fn soft_encode() -> String { t("tip.soft_encode") }
pub(crate) fn soft_decode() -> String { t("tip.soft_decode") }
pub(crate) fn accel_mode() -> String { t("tip.accel_mode") }
pub(crate) fn image_type() -> String { t("tip.image_type") }
pub(crate) fn image_seq_dir() -> String { t("tip.image_seq_dir") }
pub(crate) fn export_frame_index() -> String { t("tip.export_frame_index") }
pub(crate) fn color_grading() -> String { t("tip.color_grading") }
pub(crate) fn timeline_editor() -> String { t("tip.timeline_editor") }
pub(crate) fn merge_export_timeline() -> String { t("tip.merge_export_timeline") }
pub(crate) fn merge_export_cc() -> String { t("tip.merge_export_cc") }
pub(crate) fn merge_timezone() -> String { t("tip.merge_timezone") }
pub(crate) fn pregenerate_timeline() -> String { t("tip.pregenerate_timeline") }
