//! 極簡平面日期與時間選取彈窗（無外部依賴，可直接套用至起始／結束時間欄位）。

use eframe::egui;

/// 正在編輯哪個時間欄位。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DateTimeTarget {
    From,
    To,
}

/// 日期時間選取器狀態。
#[derive(Debug, Clone)]
pub(crate) struct DateTimePickerState {
    pub open: bool,
    pub target: DateTimeTarget,
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
}

impl Default for DateTimePickerState {
    fn default() -> Self {
        Self {
            open: false,
            target: DateTimeTarget::From,
            year: 2027,
            month: 1,
            day: 1,
            hour: 0,
            minute: 0,
        }
    }
}

impl DateTimePickerState {
    /// 開啟彈窗並嘗試從既有字串（`YYYY-MM-DD HH:MM` 或 `YYYY-MM-DD`）初始化數值。
    pub(crate) fn open_for(&mut self, target: DateTimeTarget, current_text: &str) {
        self.target = target;
        if let Some((y, m, d, hh, mm)) = parse_datetime_text(current_text) {
            self.year = y;
            self.month = m;
            self.day = d;
            self.hour = hh;
            self.minute = mm;
        } else {
            self.hour = if target == DateTimeTarget::To { 23 } else { 0 };
            self.minute = if target == DateTimeTarget::To { 59 } else { 0 };
        }
        self.open = true;
    }

    pub(crate) fn formatted(&self) -> String {
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}",
            self.year, self.month, self.day, self.hour, self.minute
        )
    }

    /// 繪製日期時間選取彈窗；回傳 `Some((target, Some(text)))` 代表套用，`Some((target, None))` 代表清除。
    pub(crate) fn show(&mut self, ctx: &egui::Context) -> Option<(DateTimeTarget, Option<String>)> {
        if !self.open {
            return None;
        }
        let mut result = None;
        let mut open = self.open;
        let title = match self.target {
            DateTimeTarget::From => crate::i18n::t("dt.title_from"),
            DateTimeTarget::To => crate::i18n::t("dt.title_to"),
        };
        egui::Window::new(title)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(crate::i18n::t("dt.year"));
                    ui.add(egui::DragValue::new(&mut self.year).range(2015..=2040).speed(0.2));
                    ui.label(crate::i18n::t("dt.month"));
                    ui.add(egui::DragValue::new(&mut self.month).range(1..=12).speed(0.2));
                    let max_day = days_in_month(self.year, self.month);
                    if self.day > max_day {
                        self.day = max_day;
                    }
                    ui.label(crate::i18n::t("dt.day"));
                    ui.add(egui::DragValue::new(&mut self.day).range(1..=max_day).speed(0.2));
                });

                ui.horizontal(|ui| {
                    ui.label(crate::i18n::t("dt.hour"));
                    ui.add(egui::DragValue::new(&mut self.hour).range(0..=23).speed(0.2));
                    ui.label(crate::i18n::t("dt.minute"));
                    ui.add(egui::DragValue::new(&mut self.minute).range(0..=59).speed(0.5));
                });

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button("00:00").clicked() {
                        self.hour = 0;
                        self.minute = 0;
                    }
                    if ui.button("12:00").clicked() {
                        self.hour = 12;
                        self.minute = 0;
                    }
                    if ui.button("23:59").clicked() {
                        self.hour = 23;
                        self.minute = 59;
                    }
                });

                ui.add_space(8.0);
                ui.label(self.formatted());
                ui.add_space(6.0);

                ui.horizontal(|ui| {
                    if ui.button(crate::i18n::t("app.apply")).on_hover_text(crate::i18n::t("dt.apply_hover")).clicked() {
                        result = Some((self.target, Some(self.formatted())));
                    }
                    if ui.button(crate::i18n::t("app.clear")).clicked() {
                        result = Some((self.target, None));
                    }
                    if ui.button(crate::i18n::t("app.cancel")).clicked() {
                        self.open = false;
                    }
                });
            });

        if result.is_some() {
            self.open = false;
        } else {
            self.open = open;
        }
        result
    }
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
            if leap { 29 } else { 28 }
        }
        _ => 31,
    }
}

fn parse_datetime_text(text: &str) -> Option<(i32, u32, u32, u32, u32)> {
    let trimmed = text.trim();
    if trimmed.len() < 10 {
        return None;
    }
    let mut parts = trimmed.split([' ', 'T']);
    let date = parts.next()?;
    let mut d_it = date.split('-');
    let year: i32 = d_it.next()?.parse().ok()?;
    let month: u32 = d_it.next()?.parse().ok()?;
    let day: u32 = d_it.next()?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let (hour, minute) = if let Some(time) = parts.next() {
        let mut t_it = time.split(':');
        let h = t_it.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0).min(23);
        let m = t_it.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0).min(59);
        (h, m)
    } else {
        (0, 0)
    };
    Some((year, month, day, hour, minute))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_date_and_time() {
        assert_eq!(parse_datetime_text("2027-05-18 14:35"), Some((2027, 5, 18, 14, 35)));
        assert_eq!(parse_datetime_text("2027-05-18"), Some((2027, 5, 18, 0, 0)));
    }

    #[test]
    fn leap_year_days_correct() {
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2027, 2), 28);
    }
}
