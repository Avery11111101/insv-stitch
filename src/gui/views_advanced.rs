//! GUI 進階設定區塊（v0.4.0～v0.8.0）與時間軸微調編輯器（v0.10.0）。

use super::tooltips as tip;
use super::{InsvStitchApp, WorkerMessage};
use crate::merge::{
    apply_custom_timeline, collect_timeline_items, CustomTimelineEntry, TimelineItemKind,
};
use crate::subtitle::{default_cc_path_for_video, generate_youtube_cc_srt, write_cc_file};
use crate::timeline::{
    default_timeline_path_for_video, probe_and_generate_youtube_timeline, write_timeline_file,
};
use eframe::egui;
use std::path::PathBuf;

/// 在「路徑與畫質設定」頁籤顯示進階 SDK 選項與 11 項調色滑桿。
pub(crate) fn show_advanced_settings_sections(app: &mut InsvStitchApp, ui: &mut egui::Ui) {
    let field_w = (ui.available_width() - 280.0).max(160.0);

    // 除錯與日誌
    ui.add_space(6.0);
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.strong("除錯日誌").on_hover_text(tip::TIP_DEBUG_LOG);
        ui.add_space(4.0);
        let p = &mut app.config.default_preset;
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut p.enable_debug_log, "--debug")
                .on_hover_text(tip::TIP_DEBUG_LOG);
            ui.separator();
            ui.label("級別").on_hover_text(tip::TIP_LOG_LEVEL);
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
            ui.label("日誌檔").on_hover_text(tip::TIP_LOG_FILE);
            ui.add(
                egui::TextEdit::singleline(&mut app.log_file_text)
                    .desired_width(field_w)
                    .hint_text("選填"),
            )
            .on_hover_text(tip::TIP_LOG_FILE);
        });
    });

    // 畫質與配件
    ui.add_space(6.0);
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.strong("增強與配件");
        ui.add_space(4.0);
        let p = &mut app.config.default_preset;
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut p.enable_colorplus, "ColorPlus")
                .on_hover_text(tip::TIP_COLORPLUS);
            ui.checkbox(&mut p.enable_coolingshell, "散熱殼")
                .on_hover_text(tip::TIP_COOLINGSHELL);
            ui.separator();
            ui.label("配件代碼").on_hover_text(tip::TIP_ACCESSORY_TYPE);
            ui.add(
                egui::TextEdit::singleline(&mut app.accessory_type_text)
                    .desired_width(80.0)
                    .hint_text("預設"),
            )
            .on_hover_text(tip::TIP_ACCESSORY_TYPE);
        });
    });

    // 硬體加速
    ui.add_space(6.0);
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.strong("硬體加速").on_hover_text("僅於驅動異常或除錯對比時調整。");
        ui.add_space(4.0);
        let p = &mut app.config.default_preset;
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut p.disable_cuda, "停用 CUDA")
                .on_hover_text(tip::TIP_DISABLE_CUDA);
            ui.checkbox(&mut p.enable_soft_encode, "軟編碼")
                .on_hover_text(tip::TIP_SOFT_ENCODE);
            ui.checkbox(&mut p.enable_soft_decode, "軟解碼")
                .on_hover_text(tip::TIP_SOFT_DECODE);
            ui.separator();
            ui.label("加速").on_hover_text(tip::TIP_ACCEL_MODE);
            ui.selectable_value(&mut p.image_processing_accel, "auto".to_string(), "auto")
                .on_hover_text(tip::TIP_ACCEL_MODE);
            ui.selectable_value(&mut p.image_processing_accel, "cpu".to_string(), "cpu")
                .on_hover_text(tip::TIP_ACCEL_MODE);
        });
    });

    // 輸出格式與影格序列
    ui.add_space(6.0);
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.strong("格式與序列");
        ui.add_space(4.0);
        let p = &mut app.config.default_preset;
        ui.horizontal_wrapped(|ui| {
            ui.label("照片").on_hover_text(tip::TIP_IMAGE_TYPE);
            ui.selectable_value(&mut p.image_type, "jpg".to_string(), "JPG")
                .on_hover_text(tip::TIP_IMAGE_TYPE);
            ui.selectable_value(&mut p.image_type, "png".to_string(), "PNG")
                .on_hover_text(tip::TIP_IMAGE_TYPE);
        });
        egui::Grid::new("seq_export_grid")
            .num_columns(2)
            .spacing([12.0, 4.0])
            .show(ui, |ui| {
                ui.label("序列目錄").on_hover_text(tip::TIP_IMAGE_SEQ_DIR);
                ui.add(
                    egui::TextEdit::singleline(&mut app.image_seq_dir_text)
                        .desired_width(field_w)
                        .hint_text("選填"),
                )
                .on_hover_text(tip::TIP_IMAGE_SEQ_DIR);
                ui.end_row();

                ui.label("影格區間").on_hover_text(tip::TIP_EXPORT_FRAME_INDEX);
                ui.add(
                    egui::TextEdit::singleline(&mut app.export_frame_idx_text)
                        .desired_width(180.0)
                        .hint_text("如 20-50-30"),
                )
                .on_hover_text(tip::TIP_EXPORT_FRAME_INDEX);
                ui.end_row();
            });
    });

    // 調色參數
    ui.add_space(6.0);
    egui::CollapsingHeader::new("調色參數")
        .default_open(false)
        .show(ui, |ui| {
            let cg = &mut app.config.default_preset.color_grading;
            egui::Grid::new("color_grading_grid")
                .num_columns(2)
                .spacing([14.0, 4.0])
                .show(ui, |ui| {
                    ui.label("曝光").on_hover_text("exposure（-100～100，0 不調整）");
                    ui.add(egui::Slider::new(&mut cg.exposure, -100..=100));
                    ui.end_row();
                    ui.label("亮部").on_hover_text("highlights（-100～100，0 不調整）");
                    ui.add(egui::Slider::new(&mut cg.highlights, -100..=100));
                    ui.end_row();
                    ui.label("陰影").on_hover_text("shadows（-100～100，0 不調整）");
                    ui.add(egui::Slider::new(&mut cg.shadows, -100..=100));
                    ui.end_row();
                    ui.label("對比").on_hover_text("contrast（-100～100，0 不調整）");
                    ui.add(egui::Slider::new(&mut cg.contrast, -100..=100));
                    ui.end_row();
                    ui.label("亮度").on_hover_text("brightness（-100～100，0 不調整）");
                    ui.add(egui::Slider::new(&mut cg.brightness, -100..=100));
                    ui.end_row();
                    ui.label("黑點").on_hover_text("blackpoint（-100～100，0 不調整）");
                    ui.add(egui::Slider::new(&mut cg.blackpoint, -100..=100));
                    ui.end_row();
                    ui.label("飽和度").on_hover_text("saturation（-100～100，0 不調整）");
                    ui.add(egui::Slider::new(&mut cg.saturation, -100..=100));
                    ui.end_row();
                    ui.label("鮮明度").on_hover_text("vibrance（-100～100，0 不調整）");
                    ui.add(egui::Slider::new(&mut cg.vibrance, -100..=100));
                    ui.end_row();
                    ui.label("色溫").on_hover_text("warmth（-100～100，0 不調整）");
                    ui.add(egui::Slider::new(&mut cg.warmth, -100..=100));
                    ui.end_row();
                    ui.label("色調").on_hover_text("tint（-100～100，0 不調整）");
                    ui.add(egui::Slider::new(&mut cg.tint, -100..=100));
                    ui.end_row();
                    ui.label("清晰度").on_hover_text("definition（0～100，0 不調整）");
                    ui.add(egui::Slider::new(&mut cg.definition, 0..=100));
                    ui.end_row();
                });
            if ui.button("歸零").on_hover_text(tip::TIP_COLOR_GRADING).clicked() {
                cg.reset();
            }
        });
}

/// 在「時間軸合併」頁籤顯示自訂順序、剔除與單張照片停留秒數編輯器。
pub(crate) fn show_timeline_editor(app: &mut InsvStitchApp, ui: &mut egui::Ui) {
    ui.add_space(8.0);
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.strong("3. 排序")
                .on_hover_text(tip::TIP_TIMELINE_EDITOR);
            if ui
                .button("載入清單")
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
                            "已載入 {} 個項目。",
                            app.merge_timeline_entries.len()
                        ));
                    }
                    Err(err) => {
                        app.logs.push(format!("無法載入清單：{err}"));
                    }
                }
            }
            if !app.merge_timeline_entries.is_empty() && ui.button("自動排序").clicked() {
                if app.pending_auto_merge_sources.is_some() {
                    app.refresh_auto_merge_timeline();
                } else {
                    app.merge_timeline_entries.clear();
                }
            }
            if ui
                .add_enabled(!app.busy, egui::Button::new("生成時間軸 / CC"))
                .on_hover_text(tip::TIP_PREGENERATE_TIMELINE)
                .clicked()
            {
                let ffprobe = app.config.ffprobe_path.clone();
                let input_dir = PathBuf::from(app.merge_input_dir.trim());
                let include_photos = app.merge_include_photos;
                let photo_dur = app.merge_photo_duration;
                let tz = app.merge_timezone;
                let custom_entries = if app.merge_timeline_entries.is_empty() {
                    None
                } else {
                    Some(app.merge_timeline_entries.clone())
                };
                app.spawn_task("生成 YouTube 時間軸與 CC 字幕", move |tx, _pause| {
                    let mut items = match custom_entries {
                        Some(entries) => apply_custom_timeline(&entries),
                        None => collect_timeline_items(&input_dir, include_photos)?,
                    };
                    if items.is_empty() {
                        return Err("目前清單中沒有可生成時間軸與字幕的素材。".to_string());
                    }
                    let (chapters, text) = probe_and_generate_youtube_timeline(
                        &ffprobe,
                        &mut items,
                        photo_dur,
                        tz,
                    );
                    let (cue_count, srt) = generate_youtube_cc_srt(&items, photo_dur, tz);
                    let _ = tx.send(WorkerMessage::TimelineGenerated(text));
                    let _ = tx.send(WorkerMessage::CcSrtGenerated(srt));
                    Ok(format!(
                        "已預先生成 YT 時間軸（{} 段）與 CC 字幕（{} 條｜時區：{}）",
                        chapters.len(),
                        cue_count,
                        tz.display_label()
                    ))
                });
            }
        });

        if !app.merge_timeline_preview.is_empty() || !app.merge_cc_preview.is_empty() {
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut app.merge_preview_show_cc, false, "YT 時間軸")
                    .on_hover_text("可直接複製貼到 YouTube 說明欄（含相機、時間範圍、時區與跳轉章節）。");
                ui.selectable_value(&mut app.merge_preview_show_cc, true, "CC 字幕 (.srt)")
                    .on_hover_text("可直接上傳 YouTube Studio 的即時時間與相機資訊 CC 字幕檔。");
                ui.separator();
                if !app.merge_preview_show_cc {
                    if ui.small_button("複製").clicked() {
                        ui.ctx().copy_text(app.merge_timeline_preview.clone());
                        app.logs.push("已複製 YouTube 時間軸至剪貼簿。".to_string());
                    }
                    if ui.small_button("存檔 .txt").clicked() {
                        let out_mp4 = PathBuf::from(app.merge_output_path.trim());
                        let tl_path = default_timeline_path_for_video(&out_mp4);
                        match write_timeline_file(&tl_path, &app.merge_timeline_preview) {
                            Ok(()) => app.logs.push(format!(
                                "已儲存 YouTube 時間軸：{}",
                                tl_path.display()
                            )),
                            Err(err) => app.logs.push(format!("儲存時間軸失敗：{err}")),
                        }
                    }
                    if ui.small_button("清除").clicked() {
                        app.merge_timeline_preview.clear();
                    }
                } else {
                    if ui.small_button("複製").clicked() {
                        ui.ctx().copy_text(app.merge_cc_preview.clone());
                        app.logs.push("已複製 YouTube CC 字幕至剪貼簿。".to_string());
                    }
                    if ui.small_button("存檔 .srt").clicked() {
                        let out_mp4 = PathBuf::from(app.merge_output_path.trim());
                        let cc_path = default_cc_path_for_video(&out_mp4);
                        match write_cc_file(&cc_path, &app.merge_cc_preview) {
                            Ok(()) => app.logs.push(format!(
                                "已儲存 YouTube CC 字幕：{}",
                                cc_path.display()
                            )),
                            Err(err) => app.logs.push(format!("儲存 CC 字幕失敗：{err}")),
                        }
                    }
                    if ui.small_button("清除").clicked() {
                        app.merge_cc_preview.clear();
                    }
                }
            });
            egui::ScrollArea::vertical()
                .id_salt("yt_timeline_preview_scroll")
                .max_height(150.0)
                .show(ui, |ui| {
                    let target_text = if app.merge_preview_show_cc {
                        &mut app.merge_cc_preview
                    } else {
                        &mut app.merge_timeline_preview
                    };
                    ui.add(
                        egui::TextEdit::multiline(target_text)
                            .desired_width(f32::INFINITY)
                            .desired_rows(6)
                            .code_editor(),
                    );
                });
        }

        if app.merge_timeline_entries.is_empty() {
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
