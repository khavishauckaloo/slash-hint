//! Draw the popup inside the terminal, under the line being typed.
//!
//! Works in any terminal, over SSH and inside tmux, on X11 and Wayland alike.

use std::fmt::Write;

use unicode_width::UnicodeWidthChar;

use super::controller::Row;

/// The look of https://khavishauckaloo.github.io, from its assets/style.css. The
/// window has the same values in its styles.css. There is no other theme.
const SURFACE: u32 = 0x181818; // --card
const LINE: u32 = 0x5a3378; // --line
const TEXT: u32 = 0xeeeeee; // --fg
const MUTED: u32 = 0xa0a0a0; // --mut
const ACCENT: u32 = 0xd385ff; // --ac
const SELECTED: u32 = 0x2e1f3d; // --ac2

const WIDEST: usize = 84;

/// How many cells a text takes.
pub fn width(text: &str) -> usize {
    text.chars().map(|c| c.width().unwrap_or(0)).sum()
}

/// Exactly as wide as the room: filled up with blanks, or cut with "…".
pub fn shorten(text: &str, room: usize) -> String {
    let full = width(text);
    if full <= room {
        return text.to_owned() + &" ".repeat(room - full);
    }
    let (mut out, mut used) = (String::new(), 0);
    for c in text.chars() {
        let size = c.width().unwrap_or(0);
        if used + size + 1 > room {
            break;
        }
        out.push(c);
        used += size;
    }
    out + "…" + &" ".repeat(room.saturating_sub(used + 1))
}

/// The first row to show so that the selected one is visible.
pub fn window(selected: usize, top: usize, height: usize, total: usize) -> usize {
    let top = top.min(selected).max((selected + 1).saturating_sub(height));
    top.min(total.saturating_sub(height))
}

pub struct TerminalView {
    /// Where the cursor of the shell is, counted from 1.
    pub row: usize,
    pub column: usize,
    pub columns: usize,
    pub lines: usize,
    truecolor: bool,
    /// Lines that have something of ours on them.
    drawn: usize,
    left: usize,
    top: usize,
    height: usize,
}

impl TerminalView {
    pub fn new(
        place: (usize, usize),
        columns: usize,
        lines: usize,
        truecolor: bool,
    ) -> TerminalView {
        let (row, column) = place;
        TerminalView {
            row,
            column,
            columns,
            lines,
            truecolor,
            drawn: 0,
            left: 1,
            top: 0,
            height: 0,
        }
    }

    pub fn has_room(&self) -> bool {
        self.columns >= 24 && self.lines >= 6
    }

    fn colour(&self, value: u32, layer: u8) -> String {
        let [_, r, g, b] = value.to_be_bytes().map(u32::from);
        if self.truecolor {
            return format!("{layer};2;{r};{g};{b}");
        }
        // The nearest of the 24 greys in the 256-colour table; the look has no others.
        format!("{layer};5;{}", 232 + (((r + g + b) / 3).saturating_sub(3) / 10).min(23))
    }

    fn style(&self, ink: u32, paper: u32, bold: bool) -> String {
        let bold = if bold { "1;" } else { "" };
        format!("\x1b[0;{bold}{};{}m", self.colour(ink, 38), self.colour(paper, 48))
    }

    /// Show some rows with one of them selected. Returns what to write.
    pub fn draw(&mut self, rows: &[Row], selected: usize, top: usize, height: usize) -> String {
        let height = height.min(rows.len()).min(self.lines.saturating_sub(3));
        if height == 0 {
            return self.close();
        }
        let mut out = String::from("\x1b[?25l");
        // Scroll the screen up if there are too few lines under the cursor.
        let missing = (self.row + height + 2).saturating_sub(self.lines);
        if missing > 0 {
            let _ = write!(out, "\x1b[{};1H{}", self.lines, "\n".repeat(missing));
            self.row = self.row.saturating_sub(missing).max(1);
        }
        (self.top, self.height) = (top, height);
        let shown = &rows[top..top + height];

        let room = WIDEST.min(self.columns.saturating_sub(1)).saturating_sub(4);
        // Of all rows, so that it holds still while scrolling.
        let label = rows.iter().map(|row| row.kind.len()).max().unwrap_or(0);
        let longest = rows.iter().take(200).map(|row| width(&row.text)).max().unwrap_or(0);
        let name = longest.min(room.saturating_sub(label + 3).max(10));
        let about = shown.iter().map(|row| width(&row.description)).max().unwrap_or(0);
        let about = about.min(room.saturating_sub(label + name + 4));
        let about = if about < 6 { 0 } else { about };
        let place = if rows.len() > height {
            format!(" {} of {} ", selected + 1, rows.len())
        } else {
            String::new()
        };
        let beside = if about > 0 { about + 2 } else { 0 } + 2 + label;
        let name = name.max(place.len().saturating_sub(beside + 1));
        let inner = name + beside;
        self.left = self.column.min(self.columns.saturating_sub(inner + 4)).max(1);

        let edge = self.style(LINE, SURFACE, false);
        let _ = write!(out, "{}{edge}╭{}╮", self.at(0), "─".repeat(inner + 2));
        for (index, row) in shown.iter().enumerate() {
            let chosen = top + index == selected;
            let (ink, paper) = if chosen { (ACCENT, SELECTED) } else { (TEXT, SURFACE) };
            let muted = self.style(MUTED, paper, false);
            let text = shorten(&row.text.replace('\n', " "), name);
            let _ = write!(
                out,
                "{}{edge}│{} {text}",
                self.at(index + 1),
                self.style(ink, paper, chosen)
            );
            if about > 0 {
                let _ = write!(out, "{muted}  {}", shorten(&row.description, about));
            }
            let _ = write!(out, "{muted}  {:>label$} {edge}│", row.kind);
        }
        let rest = "─".repeat(inner + 1 - place.len());
        let muted = self.style(MUTED, SURFACE, false);
        let _ = write!(out, "{}{edge}╰{rest}{muted}{place}{edge}─╯", self.at(height + 1));
        for extra in height + 2..self.drawn {
            let _ = write!(out, "\x1b[{};1H\x1b[0m\x1b[2K", self.row + 1 + extra);
        }
        self.drawn = height + 2;
        out + "\x1b[0m\x1b[?25h" + &self.home()
    }

    /// The start of one of our lines, emptied.
    fn at(&self, line: usize) -> String {
        let line = self.row + 1 + line;
        format!("\x1b[{line};1H\x1b[0m\x1b[2K\x1b[{line};{}H", self.left)
    }

    /// Back to where the shell had the cursor.
    pub fn home(&self) -> String {
        format!("\x1b[{};{}H", self.row, self.column)
    }

    /// Remove every trace.
    pub fn close(&mut self) -> String {
        let lines = (0..std::mem::take(&mut self.drawn))
            .map(|line| format!("\x1b[{};1H\x1b[0m\x1b[2K", self.row + 1 + line));
        lines.collect::<String>() + &self.home()
    }

    /// The row under the mouse.
    pub fn hit(&self, column: usize, line: usize) -> Option<usize> {
        let index = line.checked_sub(self.row + 2)?;
        (index < self.height && column >= self.left).then_some(self.top + index)
    }
}
