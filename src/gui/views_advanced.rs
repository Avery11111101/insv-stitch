//! GUI 進階設定區塊（v0.4.0～v0.8.0）與時間軸微調編輯器（v0.10.0）。

use super::tooltips as tip;
use super::InsvStitchApp;
use crate::merge::{collect_timeline_items, CustomTimelineEntry, TimelineItemKind};
use eframe::egui;
use std::path::PathBuf;

/// 在「路徑與畫質設定」頁籤顯示進階 SDK 選項與 11 項調色滑桿。
pub(crate) fn show_advanced_settings_sections(app: &mut InsvStitchApp, ui: &mut egui::Ui) {
    let field_w = (ui.available_width() - 280.0).max(160.0);

    // 除錯與日誌診斷
    ui.add_space(6.0);
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.strong("除錯與日誌診斷（MediaSDK）");
        ui.add_space(4.0);
        let p = &mut app.config.default_preset;
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut p.enable_debug_log, "啟用 --debug 除錯輸出")
                .on_hover_text(tip::TIP_DEBUG_LOG);
            ui.separator();
            ui.label("日誌級別：").on_hover_text(tip::TIP_LOG_LEVEL);
            let mut cur_lvl = p.log_level.clone().unwrap_or_default();
            egui::ComboBox::from_id_salt("log_level_combo")
                .selected_text(if cur_lvl.is_empty() {
                    "預設"
                } else {
                    cur_lvl.as_str()
                })
                .show_ui(ui, |ui| {
                    if ui.selectable_value(&mut cur_lvl, String::new(), "預設").clicked() {}
                    for lvl in ["verbose", "info", "warning", "error", "fatal"] {
                        ui.selectable_value(&mut cur_lvl, lvl.to_string(), lvl);
                    }
                });
            p.log_level = if cur_lvl.is_empty() {
                None
            } else {
                Some(cur_lvl)
            };
        });
        ui.horizontal(|ui| {
            ui.label("日誌檔路徑（選填）：").on_hover_text(tip::TIP_LOG_FILE);
            ui.add(
                egui::TextEdit::singleline(&mut app.log_file_text)
                    .desired_width(field_w)
                    .hint_text("留空則僅在處理紀錄顯示"),
            )
            .on_hover_text(tip::TIP_LOG_FILE);
        });
    });

    // 畫質增強與配件補償
    ui.add_space(6.0);
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.strong("畫質增強與配件補償");
        ui.add_space(4.0);
        let p = &mut app.config.default_preset;
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut p.enable_colorplus, "ColorPlus 色彩增強")
                .on_hover_text(tip::TIP_COLORPLUS);
            ui.checkbox(&mut p.enable_coolingshell, "散熱殼偵測矯正")
                .on_hover_text(tip::TIP_COOLINGSHELL);
            ui.separator();
            ui.label("鏡頭配件代碼：").on_hover_text(tip::TIP_ACCESSORY_TYPE);
            ui.add(
                egui::TextEdit::singleline(&mut app.accessory_type_text)
                    .desired_width(80.0)
                    .hint_text("留空預設"),
            )
            .on_hover_text(tip::TIP_ACCESSORY_TYPE);
        });
    });

    // 硬體加速手動切換
    ui.add_space(6.0);
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.strong("硬體加速手動切換（容錯用）");
        ui.add_space(4.0);
        let p = &mut app.config.default_preset;
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut p.disable_cuda, "停用 CUDA")
                .on_hover_text(tip::TIP_DISABLE_CUDA);
            ui.checkbox(&mut p.enable_soft_encode, "強制軟編碼")
                .on_hover_text(tip::TIP_SOFT_ENCODE);
            ui.checkbox(&mut p.enable_soft_decode, "強制軟解碼")
                .on_hover_text(tip::TIP_SOFT_DECODE);
            ui.separator();
            ui.label("影像處理加速：").on_hover_text(tip::TIP_ACCEL_MODE);
            ui.selectable_value(&mut p.image_processing_accel, "auto".to_string(), "auto")
                .on_hover_text(tip::TIP_ACCEL_MODE);
            ui.selectable_value(&mut p.image_processing_accel, "cpu".to_string(), "cpu")
                .on_hover_text(tip::TIP_ACCEL_MODE);
        });
    });

    // 輸出格式與影格序列
    ui.add_space(6.0);
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.strong("輸出格式與影格序列");
        ui.add_space(4.0);
        let p = &mut app.config.default_preset;
        ui.horizontal_wrapped(|ui| {
            ui.label("照片輸出格式：").on_hover_text(tip::TIP_IMAGE_TYPE);
            ui.selectable_value(&mut p.image_type, "jpg".to_string(), "JPG")
                .on_hover_text(tip::TIP_IMAGE_TYPE);
            ui.selectable_value(&mut p.image_type, "png".to_string(), "PNG（無損）")
                .on_hover_text(tip::TIP_IMAGE_TYPE);
        });
        egui::Grid::new("seq_export_grid")
            .num_columns(2)
            .spacing([12.0, 4.0])
            .show(ui, |ui| {
                ui.label("影格序列目錄（選填）：")
                    .on_hover_text(tip::TIP_IMAGE_SEQ_DIR);
                ui.add(
                    egui::TextEdit::singleline(&mut app.image_seq_dir_text)
                        .desired_width(field_w)
                        .hint_text("留空不匯出圖片序列"),
                )
                .on_hover_text(tip::TIP_IMAGE_SEQ_DIR);
                ui.end_row();

                ui.label("影格區間／間隔（選填）：")
                    .on_hover_text(tip::TIP_EXPORT_FRAME_INDEX);
                ui.add(
                    egui::TextEdit::singleline(&mut app.export_frame_idx_text)
                        .desired_width(180.0)
                        .hint_text("例如 20-50-30"),
                )
                .on_hover_text(tip::TIP_EXPORT_FRAME_INDEX);
                ui.end_row();
            });
    });

    // 11 項進階調色參數
    ui.add_space(6.0);
    egui::CollapsingHeader::new("🎨 進階調色參數（11 項，預設 0 不介入）")
        .default_open(false)
        .show(ui, |ui| {
            ui.label("滑鼠移到各項上可看說明；保持 0 不會傳給 MediaSDK。")
                .on_hover_text(tip::TIP_COLOR_GRADING);
            let cg = &mut app.config.default_preset.color_grading;
            egui::Grid::new("color_grading_grid")
                .num_columns(2)
                .spacing([14.0, 4.0])
                .show(ui, |ui| {
                    ui.label("曝光 (exposure)：");
                    ui.add(egui::Slider::new(&mut cg.exposure, -100..=100));
                    ui.end_row();
                    ui.label("亮部 (highlights)：");
                    ui.add(egui::Slider::new(&mut cg.highlights, -100..=100));
                    ui.end_row();
                    ui.label("陰影 (shadows)：");
                    ui.add(egui::Slider::new(&mut cg.shadows, -100..=100));
                    ui.end_row();
                    ui.label("對比 (contrast)：");
                    ui.add(egui::Slider::new(&mut cg.contrast, -100..=100));
                    ui.end_row();
                    ui.label("亮度 (brightness)：");
                    ui.add(egui::Slider::new(&mut cg.brightness, -100..=100));
                    ui.end_row();
                    ui.label("黑點 (blackpoint)：");
                    ui.add(egui::Slider::new(&mut cg.blackpoint, -100..=100));
                    ui.end_row();
                    ui.label("飽和度 (saturation)：");
                    ui.add(egui::Slider::new(&mut cg.saturation, -100..=100));
                    ui.end_row();
                    ui.label("鮮明度 (vibrance)：");
                    ui.add(egui::Slider::new(&mut cg.vibrance, -100..=100));
                    ui.end_row();
                    ui.label("色溫 (warmth)：");
                    ui.add(egui::Slider::new(&mut cg.warmth, -100..=100));
                    ui.end_row();
                    ui.label("色調 (tint)：");
                    ui.add(egui::Slider::new(&mut cg.tint, -100..=100));
                    ui.end_row();
                    ui.label("清晰度 (definition)：");
                    ui.add(egui::Slider::new(&mut cg.definition, 0..=100));
                    ui.end_row();
                });
            if ui.button("↩ 調色全部歸零").clicked() {
                cg.reset();
            }
        });
}

/// 在「時間軸合併」頁籤顯示自訂順序、剔除與單張照片停留秒數編輯器。
pub(crate) fn show_timeline_editor(app: &mut InsvStitchApp, ui: &mut egui::Ui) {
    ui.add_space(8.0);
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.strong("步驟 3（選填）：時間軸順序、剔除與單張照片停留秒數")
                .on_hover_text(tip::TIP_TIMELINE_EDITOR);
            if ui
                .button("📋 載入／重新整理清單")
                .on_hover_text(tip::TIP_TIMELINE_EDITOR)
                .clicked()
            {
                let dir = PathBuf::from(app.merge_input_dir.trim());
                match collect_timeline_items(&dir, app.merge_include_photos) {
                    Ok(items) => {
                        app.merge_timeline_entries = items
                            .into_iter()
                            .map(|it| CustomTimelineEntry {
                                path: it.path,
                                kind: it.kind,
                                timestamp: it.timestamp,
                                photo_duration_secs: None,
                                excluded: false,
                            })
                            .collect();
                        app.logs.push(format!(
                            "📋 已載入 {} 個時間軸項目可供微調。",
                            app.merge_timeline_entries.len()
                        ));
                    }
                    Err(err) => {
                        app.logs.push(format!("⚠️ 無法載入時間軸清單：{err}"));
                    }
                }
            }
            if !app.merge_timeline_entries.is_empty() && ui.button("↩ 恢復自動排序").clicked() {
                if app.pending_auto_merge_sources.is_some() {
                    app.refresh_auto_merge_timeline();
                } else {
                    app.merge_timeline_entries.clear();
                }
            }
        });

        if app.merge_timeline_entries.is_empty() {
            ui.small("尚未載入自訂清單；直接執行合併會依資料夾拍攝時間自動排序。");
            return;
        }

        let len = app.merge_timeline_entries.len();
        let default_photo_dur = app.merge_photo_duration;
        let mut move_action: Option<(usize, usize)> = None;

        for (idx, entry) in app.merge_timeline_entries.iter_mut().enumerate() {
            ui.horizontal_wrapped(|ui| {
                let mut included = !entry.excluded;
                if ui.checkbox(&mut included, "").changed() {
                    entry.excluded = !included;
                }
                if ui
                    .add_enabled(idx > 0, egui::Button::new("↑").small())
                    .clicked()
                {
                    move_action = Some((idx, idx - 1));
                }
                if ui
                    .add_enabled(idx + 1 < len, egui::Button::new("↓").small())
                    .clicked()
                {
                    move_action = Some((idx, idx + 1));
                }
                let kind_badge = match entry.kind {
                    TimelineItemKind::Video => "影片",
                    TimelineItemKind::Photo => "照片",
                };
                let name = entry
                    .path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy();
                let label = format!("{}. [{kind_badge}] {name}", idx + 1);
                if entry.excluded {
                    ui.colored_label(egui::Color32::from_rgb(130, 130, 136), format!("{label}（已剔除）"));
                } else {
                    ui.label(label);
                }
                if entry.kind == TimelineItemKind::Photo && !entry.excluded {
                    let mut dur = entry.photo_duration_secs.unwrap_or(default_photo_dur);
                    if ui
                        .add(
                            egui::DragValue::new(&mut dur)
                                .range(0.5..=60.0)
                                .speed(0.5)
                                .suffix(" 秒"),
                        )
                        .on_hover_text("個別覆寫此張照片的停留秒數")
                        .changed()
                    {
                        entry.photo_duration_secs = Some(dur);
                    }
                }
            });
        }

        if let Some((from, to)) = move_action {
            app.merge_timeline_entries.swap(from, to);
        }
    });
}
