//! 桌面圖形介面（以 `eframe` / `egui` 實作，僅在 `--features gui` 啟用時編譯）。
//!
//! 以直觀的卡片式工作流程呈現（非 CLI 指令包裝）：
//! - 即時進度條、目前步驟、已耗時間與預估剩餘時間（ETA）
//! - 來源支援資料夾與多檔選取、日期時間互動選取器
//! - 所有路徑與常用參數皆支援「手動輸入 + 按鈕選取」
//! - 仍保留完整 CLI 子指令能力

mod datetime_picker;
mod dialog;
mod monitor;
mod tooltips;
mod updater;
mod views_advanced;
mod views_ops;
mod workflow;

use crate::config::AppConfig;
use crate::i18n::{self, t, tf};
use crate::merge::{build_planned_timeline_entries, CustomTimelineEntry};
use crate::pipeline::ProgressUpdate;
use crate::timeline::TimezoneOption;
use datetime_picker::{DateTimePickerState, DateTimeTarget};
use dialog::{pick_paths, PickerKind, PickerTarget};
use monitor::ResourceMonitor;
use updater::{check_github_updates, open_url_in_browser, UpdateStatus};
use eframe::egui;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::thread;
use std::time::Instant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ActiveTab {
    Stitch,
    Merge,
    Doctor,
    Settings,
}

pub(crate) enum WorkerMessage {
    Log(String),
    Progress(ProgressUpdate),
    DoctorLines(Vec<String>),
    ScannedFiles(Vec<PathBuf>),
    AutoMergeReady(Vec<PathBuf>, bool),
    TimelineGenerated(String),
    CcSrtGenerated(String),
    PathsPicked(PickerTarget, Vec<PathBuf>),
    Finished(Result<String, String>),
}

/// 已儲存的設定快照，用於偵測「路徑與畫質設定」頁籤是否有未儲存變更。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SettingsSnapshot {
    config: AppConfig,
    output_size_text: String,
    bitrate_text: String,
    spatial_media_text: String,
    log_file_text: String,
    accessory_type_text: String,
    image_seq_dir_text: String,
    export_frame_idx_text: String,
}

pub struct InsvStitchApp {
    pub(crate) active_tab: ActiveTab,
    pub(crate) config_path: PathBuf,
    pub(crate) config: AppConfig,

    // Doctor 頁籤狀態
    pub(crate) doctor_lines: Vec<String>,

    // 掃描與批次轉檔頁籤狀態
    pub(crate) scan_input: String,
    pub(crate) manual_sources: Vec<PathBuf>,
    pub(crate) filter_from: String,
    pub(crate) filter_to: String,
    pub(crate) stitch_dry_run: bool,
    pub(crate) stitch_auto_merge: bool,
    pub(crate) pending_auto_merge_sources: Option<Vec<PathBuf>>,
    pub(crate) pending_auto_merge_dry_run: bool,
    pub(crate) scanned_files: Vec<PathBuf>,
    pub(crate) dt_picker: DateTimePickerState,

    // 時間軸合併頁籤狀態
    pub(crate) merge_input_dir: String,
    pub(crate) merge_output_path: String,
    pub(crate) merge_include_photos: bool,
    pub(crate) merge_photo_duration: f64,
    pub(crate) merge_force_sdr: bool,
    pub(crate) merge_prefer_gpu: bool,
    pub(crate) merge_dry_run: bool,
    pub(crate) merge_export_timeline: bool,
    pub(crate) merge_export_cc: bool,
    pub(crate) merge_timezone: TimezoneOption,
    pub(crate) merge_timeline_preview: String,
    pub(crate) merge_cc_preview: String,
    pub(crate) merge_preview_show_cc: bool,
    pub(crate) merge_timeline_entries: Vec<CustomTimelineEntry>,

    // 設定文字欄位暫存（便於直接編輯路徑與數值）
    pub(crate) output_size_text: String,
    pub(crate) bitrate_text: String,
    pub(crate) spatial_media_text: String,
    pub(crate) log_file_text: String,
    pub(crate) accessory_type_text: String,
    pub(crate) image_seq_dir_text: String,
    pub(crate) export_frame_idx_text: String,
    pub(crate) saved_settings_snapshot: SettingsSnapshot,
    pub(crate) pending_tab_switch: Option<ActiveTab>,

    // 即時進度、系統資源監控、更新檢查與背景任務
    pub(crate) progress: Option<ProgressUpdate>,
    pub(crate) task_started_at: Option<Instant>,
    pub(crate) last_task_summary: Option<String>,
    pub(crate) logs: Vec<String>,
    pub(crate) busy: bool,
    pub(crate) pause_requested: bool,
    pause_flag: Option<Arc<AtomicBool>>,
    update_status: Option<UpdateStatus>,
    update_banner_dismissed: bool,
    update_rx: Option<Receiver<UpdateStatus>>,
    monitor: ResourceMonitor,
    rx: Option<Receiver<WorkerMessage>>,
}

impl InsvStitchApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        configure_cjk_fonts(&cc.egui_ctx);
        configure_flat_visuals(&cc.egui_ctx);
        let config_path = PathBuf::from("config.json");
        let config = AppConfig::load_or_default(&config_path).unwrap_or_default();
        i18n::init_language(Some(&config.language));
        let merge_input_dir = config.output_dir.to_string_lossy().into_owned();
        let merge_output_path = config
            .output_dir
            .join("merged_360.mp4")
            .to_string_lossy()
            .into_owned();
        let output_size_text = config.default_preset.output_size.clone().unwrap_or_default();
        let bitrate_text = config.default_preset.bitrate_bps.to_string();
        let spatial_media_text = config
            .spatial_media_path
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let log_file_text = config
            .default_preset
            .log_file
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let accessory_type_text = config
            .default_preset
            .camera_accessory_type
            .map(|v| v.to_string())
            .unwrap_or_default();
        let image_seq_dir_text = config
            .default_preset
            .image_sequence_dir
            .as_ref()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();
        let export_frame_idx_text = config
            .default_preset
            .export_frame_index
            .clone()
            .unwrap_or_default();

        let saved_settings_snapshot = SettingsSnapshot {
            config: config.clone(),
            output_size_text: output_size_text.clone(),
            bitrate_text: bitrate_text.clone(),
            spatial_media_text: spatial_media_text.clone(),
            log_file_text: log_file_text.clone(),
            accessory_type_text: accessory_type_text.clone(),
            image_seq_dir_text: image_seq_dir_text.clone(),
            export_frame_idx_text: export_frame_idx_text.clone(),
        };

        Self {
            active_tab: ActiveTab::Stitch,
            config_path,
            config,
            doctor_lines: Vec::new(),
            scan_input: String::new(),
            manual_sources: Vec::new(),
            filter_from: String::new(),
            filter_to: String::new(),
            stitch_dry_run: true,
            stitch_auto_merge: false,
            pending_auto_merge_sources: None,
            pending_auto_merge_dry_run: false,
            scanned_files: Vec::new(),
            dt_picker: DateTimePickerState::default(),
            merge_input_dir,
            merge_output_path,
            merge_include_photos: false,
            merge_photo_duration: 5.0,
            merge_force_sdr: false,
            merge_prefer_gpu: true,
            merge_dry_run: false,
            merge_export_timeline: true,
            merge_export_cc: true,
            merge_timezone: TimezoneOption::Auto,
            merge_timeline_preview: String::new(),
            merge_cc_preview: String::new(),
            merge_preview_show_cc: false,
            merge_timeline_entries: Vec::new(),
            output_size_text,
            bitrate_text,
            spatial_media_text,
            log_file_text,
            accessory_type_text,
            image_seq_dir_text,
            export_frame_idx_text,
            saved_settings_snapshot,
            pending_tab_switch: None,
            progress: None,
            task_started_at: None,
            last_task_summary: None,
            logs: vec!["已啟動，建議先至「環境檢查」確認工具狀態。".to_string()],
            busy: false,
            pause_requested: false,
            pause_flag: None,
            update_status: None,
            update_banner_dismissed: false,
            update_rx: Some(spawn_update_check()),
            monitor: ResourceMonitor::start(),
            rx: None,
        }
    }

    pub(crate) fn spawn_task<F>(&mut self, title: &str, f: F)
    where
        F: FnOnce(mpsc::Sender<WorkerMessage>, Arc<AtomicBool>) -> Result<String, String>
            + Send
            + 'static,
    {
        if self.busy {
            self.logs.push("目前仍有任務執行中，請稍候。".to_string());
            return;
        }
        let (tx, rx) = mpsc::channel();
        let pause = Arc::new(AtomicBool::new(false));
        let pause_worker = Arc::clone(&pause);
        self.rx = Some(rx);
        self.pause_flag = Some(pause);
        self.pause_requested = false;
        self.busy = true;
        self.task_started_at = Some(Instant::now());
        self.progress = Some(ProgressUpdate {
            stage: format!("準備執行：{title}"),
            current_item: String::new(),
            completed: 0,
            total: 0,
            fraction: 0.0,
            sub_fraction: None,
            detail: String::new(),
        });
        self.logs.push(format!("開始：{title}"));
        thread::spawn(move || {
            let result = f(tx.clone(), pause_worker);
            let _ = tx.send(WorkerMessage::Finished(result));
        });
    }

    pub(crate) fn request_pause(&mut self) {
        if let Some(ref flag) = self.pause_flag {
            flag.store(true, Ordering::Relaxed);
            self.pause_requested = true;
            self.logs.push("已要求暫停，完成目前檔案後會安全停下。".to_string());
        }
    }

    fn poll_update_check(&mut self) {
        if let Some(ref rx) = self.update_rx {
            if let Ok(status) = rx.try_recv() {
                if status.has_newer_stable {
                    if let Some(ref st) = status.latest_stable {
                        self.logs.push(format!(
                            "發現新正式版 {}（目前 v{}）。",
                            st.tag, status.current_version
                        ));
                    }
                }
                self.update_status = Some(status);
                self.update_rx = None;
            }
        }
    }

    pub(crate) fn spawn_picker(&mut self, target: PickerTarget, kind: PickerKind) {
        if self.busy {
            self.logs.push("目前仍有任務執行中，請稍候。".to_string());
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.busy = true;
        thread::spawn(move || {
            let paths = pick_paths(&kind);
            let result = if paths.is_empty() {
                Ok("已取消選取路徑".to_string())
            } else if paths.len() == 1 {
                let msg = format!("已選取路徑：{}", paths[0].display());
                let _ = tx.send(WorkerMessage::PathsPicked(target, paths));
                Ok(msg)
            } else {
                let msg = format!("已同時選取 {} 個檔案", paths.len());
                let _ = tx.send(WorkerMessage::PathsPicked(target, paths));
                Ok(msg)
            };
            let _ = tx.send(WorkerMessage::Finished(result));
        });
    }

    fn apply_picked_paths(&mut self, target: PickerTarget, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        if target == PickerTarget::ScanSource {
            if paths.len() > 1 {
                self.manual_sources = paths;
                self.scan_input = self
                    .manual_sources
                    .iter()
                    .map(|p| p.to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("; ");
            } else {
                let only = paths[0].clone();
                if only.is_file() {
                    self.manual_sources = vec![only.clone()];
                } else {
                    self.manual_sources.clear();
                }
                self.scan_input = only.to_string_lossy().into_owned();
            }
            return;
        }

        let path = paths[0].clone();
        let text = path.to_string_lossy().into_owned();
        match target {
            PickerTarget::ScanSource => unreachable!(),
            PickerTarget::MergeInputDir => self.merge_input_dir = text,
            PickerTarget::MergeOutputFile => self.merge_output_path = text,
            PickerTarget::SdkExePath => self.config.sdk_exe_path = path,
            PickerTarget::ModelRootDir => self.config.model_root_dir = path,
            PickerTarget::TempRootDir => self.config.temp_root_dir = path,
            PickerTarget::OutputDir => self.config.output_dir = path,
            PickerTarget::FfprobePath => self.config.ffprobe_path = text,
            PickerTarget::FfmpegPath => self.config.ffmpeg_path = text,
            PickerTarget::ExiftoolPath => self.config.exiftool_path = text,
            PickerTarget::SpatialMediaPath => self.spatial_media_text = text,
        }
    }

    fn poll_worker(&mut self) {
        let mut done = false;
        let mut refresh_timeline = false;
        let mut picked_batches = Vec::new();
        if let Some(ref rx) = self.rx {
            while let Ok(msg) = rx.try_recv() {
                match msg {
                    WorkerMessage::Log(line) => self.logs.push(line),
                    WorkerMessage::Progress(p) => self.progress = Some(p),
                    WorkerMessage::DoctorLines(lines) => self.doctor_lines = lines,
                    WorkerMessage::ScannedFiles(files) => self.scanned_files = files,
                    WorkerMessage::AutoMergeReady(files, dry_run) => {
                        self.scanned_files = files.clone();
                        let has_photo = files.iter().any(|p| {
                            matches!(
                                p.extension()
                                    .and_then(|e| e.to_str())
                                    .map(|e| e.to_ascii_lowercase())
                                    .as_deref(),
                                Some("insp" | "jpg" | "jpeg" | "png")
                            )
                        });
                        if has_photo {
                            self.merge_include_photos = true;
                        }
                        self.merge_input_dir =
                            self.config.output_dir.to_string_lossy().into_owned();
                        if self.merge_output_path.trim().is_empty() {
                            self.merge_output_path = self
                                .config
                                .output_dir
                                .join("merged_360.mp4")
                                .to_string_lossy()
                                .into_owned();
                        }
                        self.pending_auto_merge_sources = Some(files);
                        self.pending_auto_merge_dry_run = dry_run;
                        refresh_timeline = true;
                        self.active_tab = ActiveTab::Merge;
                    }
                    WorkerMessage::TimelineGenerated(text) => {
                        self.merge_timeline_preview = text;
                    }
                    WorkerMessage::CcSrtGenerated(srt) => {
                        self.merge_cc_preview = srt;
                    }
                    WorkerMessage::PathsPicked(target, paths) => picked_batches.push((target, paths)),
                    WorkerMessage::Finished(res) => {
                        match res {
                            Ok(summary) => {
                                self.last_task_summary = Some(summary.clone());
                                self.logs.push(summary);
                            }
                            Err(err) => {
                                self.last_task_summary = Some(format!("失敗：{err}"));
                                self.logs.push(format!("失敗：{err}"));
                            }
                        }
                        done = true;
                    }
                }
            }
        }
        if refresh_timeline {
            self.refresh_auto_merge_timeline();
        }
        for (target, paths) in picked_batches {
            self.apply_picked_paths(target, paths);
        }
        if done {
            self.busy = false;
            self.pause_requested = false;
            self.pause_flag = None;
            self.rx = None;
            self.task_started_at = None;
            self.progress = None;
        }
    }

    pub(crate) fn refresh_auto_merge_timeline(&mut self) {
        if let Some(ref sources) = self.pending_auto_merge_sources {
            self.merge_timeline_entries = build_planned_timeline_entries(
                sources,
                &self.config.output_dir,
                &self.config.default_preset,
                self.merge_include_photos,
            );
        }
    }

    pub(crate) fn capture_settings_snapshot(&self) -> SettingsSnapshot {
        SettingsSnapshot {
            config: self.config.clone(),
            output_size_text: self.output_size_text.clone(),
            bitrate_text: self.bitrate_text.clone(),
            spatial_media_text: self.spatial_media_text.clone(),
            log_file_text: self.log_file_text.clone(),
            accessory_type_text: self.accessory_type_text.clone(),
            image_seq_dir_text: self.image_seq_dir_text.clone(),
            export_frame_idx_text: self.export_frame_idx_text.clone(),
        }
    }

    pub(crate) fn is_settings_dirty(&self) -> bool {
        self.capture_settings_snapshot() != self.saved_settings_snapshot
    }

    pub(crate) fn save_settings_from_ui(&mut self) -> Result<(), String> {
        let trim_opt = |s: &str| {
            let t = s.trim();
            if t.is_empty() {
                None
            } else {
                Some(t.to_string())
            }
        };
        self.config.default_preset.output_size = trim_opt(&self.output_size_text);
        if let Ok(bps) = self.bitrate_text.trim().parse::<u64>() {
            self.config.default_preset.bitrate_bps = bps;
        }
        self.config.spatial_media_path = trim_opt(&self.spatial_media_text).map(PathBuf::from);
        self.config.default_preset.log_file = trim_opt(&self.log_file_text).map(PathBuf::from);
        self.config.default_preset.camera_accessory_type =
            trim_opt(&self.accessory_type_text).and_then(|s| s.parse::<i32>().ok());
        self.config.default_preset.image_sequence_dir =
            trim_opt(&self.image_seq_dir_text).map(PathBuf::from);
        self.config.default_preset.export_frame_index = trim_opt(&self.export_frame_idx_text);
        self.config.save(&self.config_path)?;
        self.saved_settings_snapshot = self.capture_settings_snapshot();
        self.logs
            .push(format!("已儲存設定：{}", self.config_path.display()));
        Ok(())
    }

    pub(crate) fn revert_settings_to_saved(&mut self) {
        let snap = self.saved_settings_snapshot.clone();
        self.config = snap.config;
        self.output_size_text = snap.output_size_text;
        self.bitrate_text = snap.bitrate_text;
        self.spatial_media_text = snap.spatial_media_text;
        self.log_file_text = snap.log_file_text;
        self.accessory_type_text = snap.accessory_type_text;
        self.image_seq_dir_text = snap.image_seq_dir_text;
        self.export_frame_idx_text = snap.export_frame_idx_text;
    }

    pub(crate) fn request_tab_switch(&mut self, target: ActiveTab) {
        if target == self.active_tab {
            return;
        }
        if self.active_tab == ActiveTab::Settings && self.is_settings_dirty() {
            self.pending_tab_switch = Some(target);
            return;
        }
        self.active_tab = target;
    }

    fn show_unsaved_settings_modal(&mut self, ctx: &egui::Context) {
        let Some(target) = self.pending_tab_switch else {
            return;
        };
        let mut open = true;
        egui::Window::new(t("unsaved.title"))
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .open(&mut open)
            .show(ctx, |ui| {
                ui.label(t("unsaved.prompt"))
                    .on_hover_text(t("unsaved.hover"));
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button(t("unsaved.save_leave")).clicked() {
                        match self.save_settings_from_ui() {
                            Ok(()) => {
                                self.active_tab = target;
                                self.pending_tab_switch = None;
                            }
                            Err(err) => {
                                self.logs.push(tf("settings.save_err", &[("err", &err)]));
                                self.pending_tab_switch = None;
                            }
                        }
                    }
                    if ui.button(t("unsaved.discard")).clicked() {
                        self.revert_settings_to_saved();
                        self.logs.push(t("unsaved.discarded_log"));
                        self.active_tab = target;
                        self.pending_tab_switch = None;
                    }
                    if ui.button(t("app.cancel")).clicked() {
                        self.pending_tab_switch = None;
                    }
                });
            });
        if !open {
            self.pending_tab_switch = None;
        }
    }

    fn show_resource_strip(&self, ui: &mut egui::Ui) {
        let snap = self.monitor.snapshot();
        let cpu_text = snap
            .cpu_percent
            .map(|v| format!("CPU {v:.0}%"))
            .unwrap_or_else(|| t("monitor.cpu_detecting"));
        let ram_text = match (snap.ram_used_gb, snap.ram_total_gb) {
            (Some(used), Some(total)) if total > 0.0 => {
                let pct = (used / total) * 100.0;
                format!("RAM {used:.1}/{total:.1} GB ({pct:.0}%)")
            }
            (None, Some(total)) => tf("monitor.ram_total", &[("total", &format!("{total:.1}"))]),
            _ => t("monitor.ram_detecting"),
        };
        let gpu_text = match (snap.gpu_percent, snap.gpu_vram_used_mb, snap.gpu_vram_total_mb) {
            (Some(util), Some(used), Some(total)) => {
                let name = snap.gpu_name.as_deref().unwrap_or("GPU");
                format!("{name} {util:.0}% | VRAM {used}/{total} MB")
            }
            (Some(util), _, _) => format!("GPU {util:.0}%"),
            _ => t("monitor.gpu_unavailable"),
        };

        ui.horizontal_wrapped(|ui| {
            ui.small(cpu_text);
            ui.separator();
            ui.small(ram_text);
            ui.separator();
            ui.small(gpu_text)
                .on_hover_text(t("monitor.gpu_hover"));
        });
    }

    fn show_progress_bar(&mut self, ui: &mut egui::Ui) {
        if let Some(ref p) = self.progress {
            let stage = p.stage.clone();
            let current_item = p.current_item.clone();
            let completed = p.completed;
            let total = p.total;
            let fraction = p.fraction.clamp(0.0, 1.0);
            let sub_fraction = p.sub_fraction.map(|v| v.clamp(0.0, 1.0));
            let detail = p.detail.clone();
            let elapsed = self
                .task_started_at
                .map(|t| t.elapsed().as_secs_f64())
                .unwrap_or(0.0);
            let eta_text = if elapsed >= 2.0 && fraction >= 0.01 && fraction < 0.999 {
                let remain = elapsed * (1.0 - fraction as f64) / fraction as f64;
                tf("progress.eta", &[("time", &format_duration(remain))])
            } else if completed > 0 && total > completed {
                let per_item = elapsed / completed as f64;
                let remain = per_item * (total - completed) as f64;
                tf("progress.eta", &[("time", &format_duration(remain))])
            } else if total > 0 {
                t("progress.estimating")
            } else {
                t("progress.working")
            };

            let mut want_pause = false;
            let pause_requested = self.pause_requested;
            let has_pause = self.pause_flag.is_some();

            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.strong(&stage);
                    if !current_item.is_empty() {
                        ui.label(format!(" | {current_item}"));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if has_pause {
                            let label = if pause_requested {
                                t("progress.pausing")
                            } else {
                                t("progress.pause")
                            };
                            if ui
                                .add_enabled(!pause_requested, egui::Button::new(label))
                                .on_hover_text(t("progress.pause_hover"))
                                .clicked()
                            {
                                want_pause = true;
                            }
                        }
                        ui.label(format!("{} | {eta_text}", format_duration(elapsed)));
                    });
                });
                let bar = if total > 0 {
                    egui::ProgressBar::new(fraction)
                        .animate(true)
                        .text(tf(
                            "progress.total",
                            &[
                                ("completed", &completed.to_string()),
                                ("total", &total.to_string()),
                                ("pct", &format!("{:.1}", fraction * 100.0)),
                            ],
                        ))
                } else {
                    egui::ProgressBar::new(0.0).animate(true).text(t("progress.analyzing"))
                };
                ui.add(bar);

                if let Some(sub) = sub_fraction {
                    ui.add_space(3.0);
                    let sub_text = if detail.is_empty() {
                        tf(
                            "progress.current_item",
                            &[("pct", &format!("{:.0}", sub * 100.0))],
                        )
                    } else {
                        detail
                    };
                    let sub_bar = egui::ProgressBar::new(sub)
                        .desired_height(15.0)
                        .animate(sub < 1.0)
                        .text(sub_text);
                    ui.add(sub_bar);
                } else if !detail.is_empty() {
                    ui.add_space(2.0);
                    ui.small(detail);
                }
            });
            if want_pause {
                self.request_pause();
            }
        } else if let Some(ref summary) = self.last_task_summary {
            ui.label(summary);
        }
    }

    fn show_update_banner(&mut self, ui: &mut egui::Ui) {
        let Some(ref status) = self.update_status else {
            return;
        };
        if !status.has_newer_stable || self.update_banner_dismissed {
            return;
        }
        let Some(ref stable) = status.latest_stable else {
            return;
        };
        let url = stable.html_url.clone();
        let tag = stable.tag.clone();
        let cur = status.current_version.clone();
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(
                egui::Color32::from_rgb(120, 220, 140),
                tf("update.banner", &[("tag", &tag), ("version", &cur)]),
            );
            if ui.button(t("app.download")).clicked() {
                open_url_in_browser(&url);
            }
            if ui.button(t("app.dismiss")).clicked() {
                self.update_banner_dismissed = true;
            }
        });
    }
}

fn spawn_update_check() -> Receiver<UpdateStatus> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(check_github_updates());
    });
    rx
}

impl eframe::App for InsvStitchApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_worker();
        self.poll_update_check();
        if self.busy {
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(1500));
        }

        if let Some((target, new_value)) = self.dt_picker.show(ctx) {
            let val = new_value.unwrap_or_default();
            match target {
                DateTimeTarget::From => self.filter_from = val,
                DateTimeTarget::To => self.filter_to = val,
            }
        }

        self.show_unsaved_settings_modal(ctx);

        egui::TopBottomPanel::top("top_nav").show(ctx, |ui| {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.heading(format!(
                    "insv-stitch v{}",
                    env!("CARGO_PKG_VERSION")
                ));
                ui.separator();
                let settings_label = if self.is_settings_dirty() {
                    t("tab.settings_dirty")
                } else {
                    t("tab.settings")
                };
                for (tab, label) in [
                    (ActiveTab::Stitch, t("tab.stitch")),
                    (ActiveTab::Merge, t("tab.merge")),
                    (ActiveTab::Doctor, t("tab.doctor")),
                    (ActiveTab::Settings, settings_label),
                ] {
                    if ui.selectable_label(self.active_tab == tab, label).clicked() {
                        self.request_tab_switch(tab);
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.busy {
                        ui.spinner();
                        ui.label(t("app.status_busy"));
                    } else {
                        ui.label(t("app.status_ready"));
                    }
                    ui.menu_button(t("update.menu"), |ui| {
                        if ui.button(t("update.recheck")).clicked() {
                            self.update_banner_dismissed = false;
                            self.update_rx = Some(spawn_update_check());
                            ui.close_menu();
                        }
                        if let Some(ref st) = self.update_status {
                            ui.separator();
                            ui.label(tf("update.current_version", &[("version", &st.current_version)]));
                            if let Some(ref stable) = st.latest_stable {
                                if ui.button(tf("update.stable_btn", &[("tag", &stable.tag)])).clicked() {
                                    open_url_in_browser(&stable.html_url);
                                    ui.close_menu();
                                }
                            } else {
                                ui.label(t("update.stable_none"));
                            }
                            if let Some(ref pre) = st.latest_prerelease {
                                if ui.button(tf("update.pre_btn", &[("tag", &pre.tag)])).clicked() {
                                    open_url_in_browser(&pre.html_url);
                                    ui.close_menu();
                                }
                            } else {
                                ui.label(t("update.pre_none"));
                            }
                            if let Some(ref err) = st.error {
                                ui.colored_label(egui::Color32::from_rgb(220, 170, 90), err);
                            }
                        } else {
                            ui.separator();
                            ui.label(tf("update.current_version", &[("version", env!("CARGO_PKG_VERSION"))]));
                            ui.label(t("update.checking"));
                        }
                    });
                });
            });
            self.show_update_banner(ui);
            ui.add_space(4.0);
        });

        egui::TopBottomPanel::bottom("log_panel")
            .resizable(true)
            .default_height(190.0)
            .show(ctx, |ui| {
                self.show_resource_strip(ui);
                ui.add_space(2.0);
                self.show_progress_bar(ui);
                ui.add_space(2.0);
                ui.horizontal(|ui| {
                    ui.strong(t("app.logs"));
                    if ui.button(t("app.clear")).clicked() {
                        self.logs.clear();
                    }
                });
                egui::ScrollArea::vertical()
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        for line in &self.logs {
                            ui.label(line);
                        }
                    });
            });

        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| match self.active_tab {
                ActiveTab::Stitch => views_ops::show_stitch_tab(self, ui),
                ActiveTab::Merge => views_ops::show_merge_tab(self, ui),
                ActiveTab::Doctor => views_ops::show_doctor_tab(self, ui),
                ActiveTab::Settings => views_ops::show_settings_tab(self, ui),
            });
        });
    }
}

fn format_duration(secs: f64) -> String {
    let total = secs.max(0.0).round() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        tf(
            "progress.hours_format",
            &[
                ("h", &h.to_string()),
                ("m", &format!("{m:02}")),
                ("s", &format!("{s:02}")),
            ],
        )
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// 啟動 GUI 桌面視窗。
pub fn run_gui() -> Result<(), String> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1060.0, 760.0])
            .with_min_inner_size([840.0, 600.0]),
        ..Default::default()
    };
    eframe::run_native(
        &tf("app.window_title", &[("version", env!("CARGO_PKG_VERSION"))]),
        options,
        Box::new(|cc| Ok(Box::new(InsvStitchApp::new(cc)))),
    )
    .map_err(|e| format!("啟動 GUI 失敗：{e}"))
}

/// 套用極簡平面桌面風格：無圓角、無陰影、細框線。
fn configure_flat_visuals(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.window_shadow = egui::Shadow::NONE;
    visuals.popup_shadow = egui::Shadow::NONE;
    visuals.window_rounding = egui::Rounding::ZERO;
    visuals.menu_rounding = egui::Rounding::ZERO;
    visuals.panel_fill = egui::Color32::from_rgb(24, 24, 26);
    visuals.window_fill = egui::Color32::from_rgb(24, 24, 26);
    visuals.faint_bg_color = egui::Color32::from_rgb(32, 32, 36);
    visuals.extreme_bg_color = egui::Color32::from_rgb(18, 18, 20);
    for w in [
        &mut visuals.widgets.noninteractive,
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.open,
    ] {
        w.rounding = egui::Rounding::ZERO;
        w.expansion = 0.0;
    }
    visuals.widgets.noninteractive.bg_stroke =
        egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(56, 56, 62));
    visuals.widgets.inactive.bg_stroke =
        egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(70, 70, 78));
    visuals.widgets.hovered.bg_stroke =
        egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(120, 120, 130));
    visuals.widgets.active.bg_stroke =
        egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(160, 160, 172));
    ctx.set_visuals(visuals);
}

/// 載入系統 CJK（繁體中文＋日文）字型，避免 `egui` 預設字型顯示方塊。
fn configure_cjk_fonts(ctx: &egui::Context) {
    let tc_candidates = [
        // Windows Traditional Chinese
        r"C:\Windows\Fonts\msjh.ttc",
        r"C:\Windows\Fonts\msjhbd.ttc",
        r"C:\Windows\Fonts\kaiu.ttf",
        r"C:\Windows\Fonts\mingliu.ttc",
        // macOS Traditional Chinese
        "/System/Library/Fonts/PingFang.ttc",
        "/System/Library/Fonts/STHeiti Light.ttc",
        "/System/Library/Fonts/Hiragino Sans GB.ttc",
    ];
    let ja_candidates = [
        // Windows Japanese
        r"C:\Windows\Fonts\YuGothR.ttc",
        r"C:\Windows\Fonts\meiryo.ttc",
        r"C:\Windows\Fonts\msgothic.ttc",
        // macOS Japanese
        "/System/Library/Fonts/ヒラギノ角ゴシック W3.ttc",
        "/System/Library/Fonts/Hiragino Sans W3.ttc",
    ];

    let mut fonts = egui::FontDefinitions::default();
    let mut loaded = false;

    for (name, candidates) in [("cjk_tc", tc_candidates.as_slice()), ("cjk_ja", ja_candidates.as_slice())] {
        for path in candidates {
            if let Ok(bytes) = std::fs::read(path) {
                fonts
                    .font_data
                    .insert(name.to_owned(), egui::FontData::from_owned(bytes));
                fonts
                    .families
                    .entry(egui::FontFamily::Proportional)
                    .or_default()
                    .push(name.to_owned());
                fonts
                    .families
                    .entry(egui::FontFamily::Monospace)
                    .or_default()
                    .push(name.to_owned());
                loaded = true;
                break;
            }
        }
    }

    if loaded {
        ctx.set_fonts(fonts);
    }
}
