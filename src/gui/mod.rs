//! 桌面圖形介面（以 `eframe` / `egui` 實作，僅在 `--features gui` 啟用時編譯）。
//!
//! 保留完整 CLI 能力：不帶參數或執行 `insv-stitch gui` 時啟動視窗，
//! 其餘子指令（`doctor`、`scan`、`stitch`、`merge`、`clean-tmp`）仍可直接於終端機執行。

mod dialog;
mod tooltips;
mod views_ops;

use crate::config::AppConfig;
use dialog::{pick_path, PickerKind, PickerTarget};
use eframe::egui;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::thread;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ActiveTab {
    Doctor,
    Stitch,
    Merge,
    Settings,
}

pub(crate) enum WorkerMessage {
    Log(String),
    DoctorLines(Vec<String>),
    ScannedFiles(Vec<PathBuf>),
    PathPicked(PickerTarget, PathBuf),
    Finished(Result<String, String>),
}

pub struct InsvStitchApp {
    pub(crate) active_tab: ActiveTab,
    pub(crate) config_path: PathBuf,
    pub(crate) config: AppConfig,

    // Doctor 頁籤狀態
    pub(crate) doctor_lines: Vec<String>,

    // Scan / Stitch 頁籤狀態
    pub(crate) scan_input: String,
    pub(crate) filter_from: String,
    pub(crate) filter_to: String,
    pub(crate) stitch_dry_run: bool,
    pub(crate) scanned_files: Vec<PathBuf>,

    // Merge 頁籤狀態
    pub(crate) merge_input_dir: String,
    pub(crate) merge_output_path: String,
    pub(crate) merge_include_photos: bool,
    pub(crate) merge_photo_duration: f64,
    pub(crate) merge_force_sdr: bool,
    pub(crate) merge_prefer_gpu: bool,
    pub(crate) merge_dry_run: bool,

    // 設定文字欄位暫存（便於直接編輯路徑與數值）
    pub(crate) output_size_text: String,
    pub(crate) bitrate_text: String,
    pub(crate) spatial_media_text: String,

    // 背景任務與日誌
    pub(crate) logs: Vec<String>,
    pub(crate) busy: bool,
    rx: Option<Receiver<WorkerMessage>>,
}

impl InsvStitchApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        configure_cjk_fonts(&cc.egui_ctx);
        configure_flat_visuals(&cc.egui_ctx);
        let config_path = PathBuf::from("config.json");
        let config = AppConfig::load_or_default(&config_path).unwrap_or_default();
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

        Self {
            active_tab: ActiveTab::Doctor,
            config_path,
            config,
            doctor_lines: Vec::new(),
            scan_input: String::new(),
            filter_from: String::new(),
            filter_to: String::new(),
            stitch_dry_run: true,
            scanned_files: Vec::new(),
            merge_input_dir,
            merge_output_path,
            merge_include_photos: false,
            merge_photo_duration: 5.0,
            merge_force_sdr: false,
            merge_prefer_gpu: true,
            merge_dry_run: false,
            output_size_text,
            bitrate_text,
            spatial_media_text,
            logs: vec!["ℹ️ 已啟動 insv-stitch 桌面介面（同時保留完整 CLI 子指令）。".to_string()],
            busy: false,
            rx: None,
        }
    }

    pub(crate) fn spawn_task<F>(&mut self, title: &str, f: F)
    where
        F: FnOnce(mpsc::Sender<WorkerMessage>) -> Result<String, String> + Send + 'static,
    {
        if self.busy {
            self.logs.push("⚠️ 目前仍有任務執行中，請稍候完成。".to_string());
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.busy = true;
        self.logs.push(format!("▶️ 開始：{title}"));
        thread::spawn(move || {
            let result = f(tx.clone());
            let _ = tx.send(WorkerMessage::Finished(result));
        });
    }

    pub(crate) fn spawn_picker(&mut self, target: PickerTarget, kind: PickerKind) {
        if self.busy {
            self.logs.push("⚠️ 目前仍有任務執行中，請稍候完成。".to_string());
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.busy = true;
        thread::spawn(move || {
            let result = match pick_path(&kind) {
                Some(path) => {
                    let msg = format!("已選取路徑：{}", path.display());
                    let _ = tx.send(WorkerMessage::PathPicked(target, path));
                    Ok(msg)
                }
                None => Ok("已取消選取路徑".to_string()),
            };
            let _ = tx.send(WorkerMessage::Finished(result));
        });
    }

    fn apply_picked_path(&mut self, target: PickerTarget, path: PathBuf) {
        let text = path.to_string_lossy().into_owned();
        match target {
            PickerTarget::ScanSource => self.scan_input = text,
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
        let mut picked = Vec::new();
        if let Some(ref rx) = self.rx {
            while let Ok(msg) = rx.try_recv() {
                match msg {
                    WorkerMessage::Log(line) => self.logs.push(line),
                    WorkerMessage::DoctorLines(lines) => self.doctor_lines = lines,
                    WorkerMessage::ScannedFiles(files) => self.scanned_files = files,
                    WorkerMessage::PathPicked(target, path) => picked.push((target, path)),
                    WorkerMessage::Finished(res) => {
                        match res {
                            Ok(summary) => self.logs.push(format!("✅ {summary}")),
                            Err(err) => self.logs.push(format!("❌ {err}")),
                        }
                        done = true;
                    }
                }
            }
        }
        for (target, path) in picked {
            self.apply_picked_path(target, path);
        }
        if done {
            self.busy = false;
            self.rx = None;
        }
    }
}

impl eframe::App for InsvStitchApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_worker();
        if self.busy {
            ctx.request_repaint();
        }

        egui::TopBottomPanel::top("top_nav").show(ctx, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.heading("insv-stitch 360° 自動拼接工作台");
                ui.separator();
                ui.selectable_value(&mut self.active_tab, ActiveTab::Doctor, "🩺 環境健檢");
                ui.selectable_value(&mut self.active_tab, ActiveTab::Stitch, "🎬 掃描與轉檔");
                ui.selectable_value(&mut self.active_tab, ActiveTab::Merge, "🎞️ 時間軸合併");
                ui.selectable_value(&mut self.active_tab, ActiveTab::Settings, "⚙️ 設定");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.busy {
                        ui.spinner();
                        ui.label("執行中...");
                    }
                });
            });
            ui.add_space(4.0);
        });

        egui::TopBottomPanel::bottom("log_panel")
            .resizable(true)
            .default_height(180.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.strong("執行日誌");
                    if ui.button("清除日誌").clicked() {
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
                ActiveTab::Doctor => views_ops::show_doctor_tab(self, ui),
                ActiveTab::Stitch => views_ops::show_stitch_tab(self, ui),
                ActiveTab::Merge => views_ops::show_merge_tab(self, ui),
                ActiveTab::Settings => views_ops::show_settings_tab(self, ui),
            });
        });
    }
}

/// 啟動 GUI 桌面視窗。
pub fn run_gui() -> Result<(), String> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1024.0, 720.0])
            .with_min_inner_size([800.0, 560.0]),
        ..Default::default()
    };
    eframe::run_native(
        "insv-stitch 360° 自動拼接工作台",
        options,
        Box::new(|cc| Ok(Box::new(InsvStitchApp::new(cc)))),
    )
    .map_err(|e| format!("啟動 GUI 失敗：{e}"))
}

/// 套用極簡平面桌面風格：無圓角、無陰影、細框線，避免過度裝飾。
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
        egui::Stroke::new(1.0, egui::Color32::from_rgb(56, 56, 62));
    visuals.widgets.inactive.bg_stroke =
        egui::Stroke::new(1.0, egui::Color32::from_rgb(70, 70, 78));
    visuals.widgets.hovered.bg_stroke =
        egui::Stroke::new(1.0, egui::Color32::from_rgb(120, 120, 130));
    visuals.widgets.active.bg_stroke =
        egui::Stroke::new(1.0, egui::Color32::from_rgb(160, 160, 172));
    ctx.set_visuals(visuals);
}

/// 載入系統繁體中文字型，避免 `egui` 預設字型顯示方塊。
fn configure_cjk_fonts(ctx: &egui::Context) {
    let candidates = [
        // Windows
        r"C:\Windows\Fonts\msjh.ttc",
        r"C:\Windows\Fonts\msjhbd.ttc",
        r"C:\Windows\Fonts\kaiu.ttf",
        r"C:\Windows\Fonts\mingliu.ttc",
        // macOS
        "/System/Library/Fonts/PingFang.ttc",
        "/System/Library/Fonts/STHeiti Light.ttc",
        "/System/Library/Fonts/Hiragino Sans GB.ttc",
    ];
    for path in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            let mut fonts = egui::FontDefinitions::default();
            fonts.font_data.insert(
                "cjk".to_owned(),
                egui::FontData::from_owned(bytes),
            );
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .insert(0, "cjk".to_owned());
            fonts
                .families
                .entry(egui::FontFamily::Monospace)
                .or_default()
                .insert(0, "cjk".to_owned());
            ctx.set_fonts(fonts);
            return;
        }
    }
}
