//! The Task manager's table (Chrome's `TaskManagerView`, ⋮ › More tools ›
//! Task manager; ADR-0052): one row per task, with its memory footprint,
//! CPU, network and process ID. Tasks sharing a process form a group: the
//! process's values show on its first row. End process stops the
//! selected task. The shell samples the values and shows the table in a
//! window of its own.

use crate::paint::{push_text, ui_font, ui_font_weight};
use chrominos_gfx::{Color, DisplayItem, DisplayList, RectF};
use chrominos_text::FontContext;

const HEADER_H: f32 = 28.0;
const ROW_H: f32 = 24.0;
const FOOTER_H: f32 = 60.0;
const PAD: f32 = 16.0;
const TEXT: Color = Color::rgba(0x1f, 0x1f, 0x1f, 0xff);
const DIM: Color = Color::rgba(0x47, 0x47, 0x47, 0xff);
const RULE: Color = Color::rgba(0xe1, 0xe3, 0xe1, 0xff);
const SELECTED: Color = Color::rgba(0xd3, 0xe3, 0xfd, 0xff);
const GROUP: Color = Color::rgba(0xf8, 0xf9, 0xfa, 0xff);
const BLUE: Color = Color::rgba(0x0b, 0x57, 0xd0, 0xff);

/// One task.
#[derive(Clone, Debug, PartialEq)]
pub struct TaskRow {
    /// "Browser", "Tab: <title>", …
    pub title: String,
    /// The process's memory footprint, bytes (on a group's first row).
    pub memory: Option<u64>,
    /// CPU use, percent of one core.
    pub cpu: Option<f32>,
    /// Network use, bytes per second (`None`: not measured).
    pub network: Option<u64>,
    /// The process ID (on a group's first row).
    pub pid: Option<i32>,
    /// The first row of a process group (a rule above it).
    pub group_start: bool,
    /// Whether End process can stop it (not the browser itself).
    pub endable: bool,
}

/// The Task manager's state.
#[derive(Clone, Debug, Default)]
pub struct TaskManagerView {
    /// The tasks, in order.
    pub rows: Vec<TaskRow>,
    /// The selected row.
    pub selected: Option<usize>,
}

/// What a click in the Task manager hit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskHit {
    /// Row `i`.
    Row(usize),
    /// End process.
    EndProcess,
}

/// The columns: title, right-aligned or not, width (the first takes
/// what is left).
const COLUMNS: [(&str, bool, f32); 5] = [("Task", false, 0.0), ("Memory footprint", true, 144.0), ("CPU", true, 64.0), ("Network", true, 84.0), ("Process ID", true, 104.0)];

impl TaskManagerView {
    /// The End process button in a `width` × `height` window.
    #[must_use]
    pub fn end_button(width: f32, height: f32) -> RectF {
        RectF::new(width - PAD - 112.0, height - FOOTER_H + 12.0, 112.0, 36.0)
    }

    /// Row `i`'s box.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn row_rect(width: f32, i: usize) -> RectF {
        RectF::new(0.0, HEADER_H + i as f32 * ROW_H, width, ROW_H)
    }

    /// What is at `(x, y)`.
    #[must_use]
    pub fn hit(&self, width: f32, height: f32, x: f32, y: f32) -> Option<TaskHit> {
        if Self::end_button(width, height).contains(x, y) {
            return Some(TaskHit::EndProcess);
        }
        if y >= height - FOOTER_H {
            return None;
        }
        (0..self.rows.len()).find(|&i| Self::row_rect(width, i).contains(x, y)).map(TaskHit::Row)
    }

    /// Whether End process is enabled.
    #[must_use]
    pub fn can_end(&self) -> bool {
        self.selected.and_then(|i| self.rows.get(i)).is_some_and(|r| r.endable)
    }

    /// The table in a `width` × `height` window (CSS px).
    #[must_use]
    pub fn paint(&self, width: f32, height: f32, fonts: &FontContext) -> DisplayList {
        let mut dl = DisplayList::default();
        dl.push(DisplayItem::FillRect { rect: RectF::new(0.0, 0.0, width, height), color: Color::WHITE });
        let font = ui_font(fonts, 13.0);
        let bold = ui_font_weight(fonts, 13.0, 500);
        // Column x ranges.
        let fixed: f32 = COLUMNS.iter().map(|c| c.2).sum();
        let mut x = 0.0;
        let cols: Vec<(f32, f32)> = COLUMNS
            .iter()
            .map(|c| {
                let w = if c.2 == 0.0 { (width - fixed).max(120.0) } else { c.2 };
                let r = (x, w);
                x += w;
                r
            })
            .collect();
        let cell = |dl: &mut DisplayList, text: &str, col: usize, cy: f32, f, color| {
            let (cx, cw) = cols[col];
            let right = COLUMNS[col].1;
            let tw = fonts.shape(text, f).width;
            let tx = if right { cx + cw - 12.0 - tw } else { cx + 12.0 };
            push_text(dl, fonts, f, text, tx, cy, cw - 24.0, color);
        };
        // Header.
        for (i, c) in COLUMNS.iter().enumerate() {
            cell(&mut dl, c.0, i, HEADER_H / 2.0, bold, DIM);
            if i > 0 {
                dl.push(DisplayItem::FillRect { rect: RectF::new(cols[i].0, 6.0, 1.0, HEADER_H - 12.0), color: RULE });
            }
        }
        dl.push(DisplayItem::FillRect { rect: RectF::new(0.0, HEADER_H - 1.0, width, 1.0), color: RULE });
        let body = RectF::new(0.0, HEADER_H, width, height - FOOTER_H - HEADER_H);
        dl.push(DisplayItem::PushClip(body));
        let mut shade = false;
        for (i, r) in self.rows.iter().enumerate() {
            let rect = Self::row_rect(width, i);
            if r.group_start {
                shade = !shade;
            }
            let bg = if self.selected == Some(i) {
                Some(SELECTED)
            } else {
                shade.then_some(GROUP)
            };
            if let Some(bg) = bg {
                dl.push(DisplayItem::FillRect { rect, color: bg });
            }
            let cy = rect.y + rect.h / 2.0;
            cell(&mut dl, &r.title, 0, cy, font, TEXT);
            if let Some(m) = r.memory {
                cell(&mut dl, &format_memory(m), 1, cy, font, TEXT);
            }
            if let Some(c) = r.cpu {
                cell(&mut dl, &format!("{c:.1}"), 2, cy, font, TEXT);
            }
            cell(&mut dl, &r.network.map_or_else(|| "–".to_owned(), format_rate), 3, cy, font, TEXT);
            if let Some(p) = r.pid {
                cell(&mut dl, &p.to_string(), 4, cy, font, TEXT);
            }
        }
        dl.push(DisplayItem::PopClip);
        // Footer: End process.
        dl.push(DisplayItem::FillRect { rect: RectF::new(0.0, height - FOOTER_H, width, 1.0), color: RULE });
        let b = Self::end_button(width, height);
        let on = self.can_end();
        if on {
            dl.push(DisplayItem::FillRoundedRect { rect: b, radius: b.h / 2.0, color: BLUE });
        } else {
            dl.push(DisplayItem::FillRoundedRect { rect: b, radius: b.h / 2.0, color: Color::rgba(0x1f, 0x1f, 0x1f, 0x1f) });
        }
        let label = "End process";
        let w = fonts.shape(label, bold).width;
        push_text(&mut dl, fonts, bold, label, b.x + (b.w - w) / 2.0, b.y + b.h / 2.0, w + 1.0, if on { Color::WHITE } else { Color::rgba(0x1f, 0x1f, 0x1f, 0x61) });
        dl
    }
}

/// Memory as Chrome's Task manager shows it: whole kilobytes, "123,456K".
#[must_use]
pub fn format_memory(bytes: u64) -> String {
    let k = bytes / 1024;
    let digits = k.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out.push('K');
    out
}

/// A network rate: "0", or "1.2 KB/s" style.
#[must_use]
pub fn format_rate(bytes_per_s: u64) -> String {
    #[allow(clippy::cast_precision_loss)]
    let b = bytes_per_s as f64;
    if bytes_per_s == 0 {
        "0".to_owned()
    } else if b < 1024.0 {
        format!("{bytes_per_s} B/s")
    } else if b < 1024.0 * 1024.0 {
        format!("{:.1} KB/s", b / 1024.0)
    } else {
        format!("{:.1} MB/s", b / 1024.0 / 1024.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_read_as_chromes() {
        assert_eq!(format_memory(123_456 * 1024), "123,456K");
        assert_eq!(format_memory(999 * 1024), "999K");
        assert_eq!(format_memory(1_000 * 1024), "1,000K");
        assert_eq!(format_rate(0), "0");
        assert_eq!(format_rate(2048), "2.0 KB/s");
    }

    #[test]
    fn rows_and_end_process_hit_test() {
        let row = |t: &str, endable| TaskRow { title: t.into(), memory: None, cpu: None, network: None, pid: None, group_start: false, endable };
        let mut v = TaskManagerView { rows: vec![row("Browser", false), row("Tab: A", true)], selected: Some(0) };
        assert!(!v.can_end());
        let r = TaskManagerView::row_rect(640.0, 1);
        assert_eq!(v.hit(640.0, 400.0, 50.0, r.y + 5.0), Some(TaskHit::Row(1)));
        v.selected = Some(1);
        assert!(v.can_end());
        let b = TaskManagerView::end_button(640.0, 400.0);
        assert_eq!(v.hit(640.0, 400.0, b.x + 5.0, b.y + 5.0), Some(TaskHit::EndProcess));
    }
}
