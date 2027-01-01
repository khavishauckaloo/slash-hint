//! Run one popup: read keys, ask the daemon, draw.
//!
//! This is a short-lived program started by Tab. It owns the terminal while it is open,
//! puts the line back as it found it, and prints the result on standard output for the
//! shell to use. It never runs a command, and never adds a line break to one.

use std::io;
use std::os::fd::AsFd;
use std::time::Duration;

use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use nix::sys::signal::Signal;
use serde_json::{Value, json};

use super::screen::{Input, Key, Screen};
use super::terminal::{TerminalView, width, window};
use super::window::{Event, WindowView};
use crate::communication::client::{Client, Unavailable};
use crate::communication::protocol::{to_bytes, to_characters};
use crate::core::tokenizer::Shell;
use crate::utils::config::Renderer;
use crate::utils::env::Env;
use crate::utils::paths::Paths;
use crate::utils::platform::truecolor;
use crate::utils::signals::Signals;

/// How it ended. After NoDaemon and Nothing the shell does what Tab did before Xorez
/// Hint.
#[derive(Debug, PartialEq)]
pub enum End {
    /// The new line and the cursor in it, as a byte position.
    Accepted(String, usize),
    Closed,
    NoDaemon,
    Nothing,
}

impl From<Unavailable> for End {
    fn from(_: Unavailable) -> End {
        End::NoDaemon
    }
}

/// Without a terminal there is nothing to draw in.
impl From<io::Error> for End {
    fn from(_: io::Error) -> End {
        End::Nothing
    }
}

#[derive(Clone, Debug)]
pub struct Options {
    pub shell: Shell,
    pub session: i32,
    pub buffer: String,
    pub cursor: usize,
    pub cwd: String,
    /// The prompt of bash, which is off the screen by the time the popup runs.
    pub prompt: Option<String>,
    pub rows: usize,
    pub renderer: Renderer,
}

/// One suggestion as the daemon sends it.
#[derive(Clone, Debug)]
pub struct Row {
    pub text: String,
    pub description: String,
    pub kind: String,
    buffer: String,
    cursor: usize,
}

impl Row {
    pub fn read(data: &Value) -> Row {
        let text = |name: &str| data[name].as_str().unwrap_or_default().to_owned();
        let buffer = text("buffer");
        let cursor = data["cursor"].as_u64().unwrap_or(0) as usize;
        Row {
            text: text("text"),
            description: text("description"),
            kind: text("kind"),
            cursor: to_bytes(&buffer, cursor).unwrap_or(buffer.len()),
            buffer,
        }
    }
}

struct Popup<'a> {
    env: &'a Env,
    options: Options,
    client: Client,
    buffer: String,
    cursor: usize,
    rows: Vec<Row>,
    selected: usize,
    top: usize,
    /// The number of the newest question.
    request: u32,
}

/// The popup once it is on the screen.
struct Shown<'a> {
    popup: Popup<'a>,
    screen: Screen,
    view: TerminalView,
    window: Option<WindowView>,
    signals: Signals,
}

pub fn run(env: &Env, options: Options) -> End {
    let first = Popup::ask_first(env, options);
    first.and_then(|popup| Shown::open(popup)?.run()).unwrap_or_else(|end| end)
}

impl<'a> Popup<'a> {
    /// The quick answer, then the one with the shell's own completions.
    fn ask_first(env: &'a Env, options: Options) -> Result<Popup<'a>, End> {
        let client = Client::connect(&Paths::of(env).socket(), Duration::from_millis(500))?;
        let (buffer, cursor) = (options.buffer.clone(), options.cursor);
        let mut popup = Popup {
            env,
            options,
            client,
            buffer,
            cursor,
            rows: Vec::new(),
            selected: 0,
            top: 0,
            request: 0,
        };
        popup.ask(false)?;
        popup.rows = popup.answer()?;
        popup.ask(true)?;
        if popup.rows.len() < 2 {
            // With one row or none, wait: the shells may know more.
            popup.client.set_timeout(Duration::from_millis(1500))?;
            let more = popup.answer().unwrap_or_default();
            if !more.is_empty() {
                popup.rows = more;
            }
        }
        match popup.rows.len() {
            0 => Err(End::Nothing),
            1 => Err(popup.accept()), // nothing to choose from
            _ => Ok(popup),
        }
    }

    fn ask(&mut self, native: bool) -> Result<(), Unavailable> {
        self.request += 1;
        self.client.send(json!({
            "type": "complete", "request_id": self.request.to_string(), "buffer": self.buffer,
            "cursor": to_characters(&self.buffer, self.cursor), "cwd": self.options.cwd,
            "shell": self.options.shell.name(), "session": self.options.session,
            "path": self.env.get("PATH"), "native": native,
        }))
    }

    /// The answer to the newest question. Older ones are skipped.
    fn answer(&mut self) -> Result<Vec<Row>, Unavailable> {
        let wanted = self.request.to_string();
        loop {
            let message = self.client.receive()?;
            if message["type"] == "error" {
                return Err(Unavailable::Other(message["code"].to_string()));
            }
            if message["request_id"] == wanted {
                let rows = message["suggestions"].as_array();
                return Ok(rows.into_iter().flatten().map(Row::read).collect());
            }
        }
    }

    /// More rows for the same line. They go below, so that nothing moves while somebody
    /// is reading or about to press Enter.
    fn add(&mut self, rows: Vec<Row>) {
        for row in rows {
            let same = |known: &Row| known.buffer.trim_end() == row.buffer.trim_end();
            if !self.rows.iter().any(same) {
                self.rows.push(row);
            }
        }
    }

    fn accept(&mut self) -> End {
        let row = &self.rows[self.selected];
        // The choice counts even if the daemon has just left.
        let _ = self.client.send(json!({
            "type": "feedback", "text": row.buffer, "accepted": true, "category": row.kind,
            "session": self.options.session, "shell": self.options.shell.name(),
        }));
        End::Accepted(row.buffer.clone(), row.cursor)
    }

    fn is_changed(&self) -> bool {
        self.buffer != self.options.buffer || self.cursor != self.options.cursor
    }

    /// Close, keeping what was typed meanwhile.
    fn finish(&self) -> End {
        if self.is_changed() {
            End::Accepted(self.buffer.clone(), self.cursor)
        } else {
            End::Closed
        }
    }

    fn move_to(&mut self, key: Key) {
        let (last, page) = (self.rows.len() - 1, self.options.rows);
        self.selected = match key {
            Key::Up => self.selected.checked_sub(1).unwrap_or(last),
            Key::Down if self.selected == last => 0,
            Key::Down => self.selected + 1,
            Key::PageUp => self.selected.saturating_sub(page),
            _ => (self.selected + page).min(last),
        };
    }
}

impl<'a> Shown<'a> {
    fn open(popup: Popup<'a>) -> Result<Shown<'a>, End> {
        let closing = [Signal::SIGHUP, Signal::SIGTERM, Signal::SIGWINCH];
        let signals = Signals::catch(&closing)?;
        let mut screen = Screen::open()?;
        let size = screen.size();
        if let Some(prompt) = &popup.options.prompt {
            screen.write(&prompt_line(prompt, &popup.buffer, popup.cursor, size.columns));
        }
        let place = screen.cursor().ok_or(End::Nothing)?;
        let view = TerminalView::new(place, size.columns, size.lines, truecolor(popup.env));
        let window = match popup.options.renderer {
            Renderer::Terminal => None,
            _ => WindowView::open(popup.env, &mut screen),
        };
        if window.is_none() && !view.has_room() {
            return Err(End::Nothing);
        }
        screen.write("\x1b[?1003h\x1b[?1006h");
        Ok(Shown { popup, screen, view, window, signals })
    }

    fn run(mut self) -> Result<End, End> {
        self.draw();
        let end = loop {
            match self.step() {
                Ok(None) => {}
                Ok(Some(end)) => break end,
                Err(_) => break End::NoDaemon,
            }
        };
        let traces = self.view.close();
        self.screen.write(&traces);
        self.restore_line();
        Ok(end)
    }

    /// Wait for something and deal with it. Returns how it ended, if it did.
    fn step(&mut self) -> Result<Option<End>, Unavailable> {
        // Something may have been read already and be waiting in a buffer.
        let held = !self.screen.left.is_empty() || self.popup.client.has_answer();
        let mut files = vec![self.signals.as_fd(), self.screen.as_fd(), self.popup.client.as_fd()];
        files.extend(self.window.iter().map(WindowView::as_fd));
        let mut files: Vec<PollFd> =
            files.into_iter().map(|file| PollFd::new(file, PollFlags::POLLIN)).collect();
        // A signal that interrupts this is in the pipe the next time.
        let _ = poll(&mut files, if held { PollTimeout::ZERO } else { PollTimeout::NONE });
        let ready: Vec<bool> = files.iter().map(|file| file.any().unwrap_or(true)).collect();
        if ready[0] {
            return Ok(Some(End::Closed)); // the terminal was closed or changed its size
        }
        if ready[2] || self.popup.client.has_answer() {
            // The answer with the shell's own completions, for the line as it is now.
            let message = self.popup.client.receive()?;
            let rows = message["suggestions"].as_array();
            self.popup.add(rows.into_iter().flatten().map(Row::read).collect());
            self.draw();
        }
        if ready.get(3) == Some(&true) {
            let events = self.window.as_mut().map(WindowView::events).unwrap_or_default();
            for event in events {
                match event {
                    Event::Hover(index) => self.point(index),
                    Event::Click(index) => {
                        self.point(index);
                        return Ok(Some(self.popup.accept()));
                    }
                    Event::Failed => {
                        // Go on in the terminal.
                        self.window = None;
                        self.draw();
                    }
                }
            }
        }
        if ready[1] || !self.screen.left.is_empty() { self.keys() } else { Ok(None) }
    }

    fn keys(&mut self) -> Result<Option<End>, Unavailable> {
        self.screen.read(Duration::ZERO);
        let inputs = self.screen.inputs();
        if inputs.is_empty() {
            return Ok(Some(End::Closed)); // the terminal is gone
        }
        let mut edited = false;
        for input in inputs {
            let done = match input {
                Input::Text(text) => {
                    edited = true;
                    self.edit(Some(&text))
                }
                Input::Key(Key::Backspace) => {
                    edited = true;
                    self.edit(None)
                }
                Input::Key(Key::Accept) => Some(self.popup.accept()),
                Input::Key(Key::Close) => Some(self.popup.finish()),
                Input::Key(key) => {
                    self.popup.move_to(key);
                    None
                }
                Input::Mouse { button, column, line, pressed } => {
                    self.mouse(button, column, line, pressed)
                }
                Input::Focus => None,
                Input::Other => Some(self.popup.finish()),
            };
            if done.is_some() {
                return Ok(done);
            }
        }
        if edited {
            self.popup.ask(false)?;
            let rows = self.popup.answer()?;
            if rows.is_empty() {
                return Ok(Some(self.popup.finish()));
            }
            (self.popup.rows, self.popup.selected, self.popup.top) = (rows, 0, 0);
            self.popup.ask(true)?;
        }
        self.draw();
        Ok(None)
    }

    fn mouse(&mut self, button: u32, column: usize, line: usize, pressed: bool) -> Option<End> {
        let hit = self.view.hit(column, line).filter(|_| self.window.is_none());
        match (button, hit) {
            (64, _) => self.popup.move_to(Key::Up),
            (65, _) => self.popup.move_to(Key::Down),
            (32.., Some(index)) => self.popup.selected = index,
            (0, Some(index)) if pressed => {
                self.popup.selected = index;
                return Some(self.popup.accept());
            }
            (0, None) if pressed => return Some(self.popup.finish()),
            _ => {}
        }
        None
    }

    fn point(&mut self, index: usize) {
        if index < self.popup.rows.len() && index != self.popup.selected {
            self.popup.selected = index;
            self.draw();
        }
    }

    fn draw(&mut self) {
        let Popup { rows, selected, top, options, .. } = &mut self.popup;
        if let Some(window) = &mut self.window {
            return window.draw(&self.view, rows, *selected);
        }
        let height = options.rows.min(rows.len()).min(self.view.lines.saturating_sub(3));
        *top = window(*selected, *top, height, rows.len());
        let text = self.view.draw(rows, *selected, *top, height);
        self.screen.write(&text);
    }

    // --- the typed line ---

    /// Add text at the cursor, or remove one character for None. When the line no
    /// longer fits on this row the shell has to draw it, so the popup ends.
    fn edit(&mut self, text: Option<&str>) -> Option<End> {
        let before = (self.popup.buffer.clone(), self.popup.cursor);
        let popup = &mut self.popup;
        match text {
            Some(text) => {
                popup.buffer.insert_str(popup.cursor, text);
                popup.cursor += text.len();
            }
            None => {
                let last = popup.buffer[..popup.cursor].chars().next_back()?;
                popup.cursor -= last.len_utf8();
                popup.buffer.remove(popup.cursor);
            }
        }
        (!self.show_line(&before)).then(|| self.popup.finish())
    }

    /// Echo what was typed while the popup is open. Returns false when it does not fit
    /// on this row.
    fn show_line(&mut self, (old, at): &(String, usize)) -> bool {
        let (head, tail) = self.popup.buffer.split_at(self.popup.cursor);
        let (old_head, old_tail) = old.split_at(*at);
        let (now, then) = (width(head), width(old_head));
        let column = (self.view.column + now).saturating_sub(then);
        if column < 1 || column + width(tail) >= self.view.columns {
            return false;
        }
        let typed = if now > then { &head[(*at).min(head.len())..] } else { "" };
        let gone = then.saturating_sub(now) + width(old_tail).saturating_sub(width(tail));
        let (row, start) = (self.view.row, self.view.column.min(column));
        self.view.column = column;
        let blank = " ".repeat(gone);
        let line = format!("\x1b[{row};{start}H{typed}{tail}{blank}{}", self.view.home());
        self.screen.write(&line);
        true
    }

    fn restore_line(&mut self) {
        if self.popup.options.prompt.is_some() {
            self.screen.write("\r\x1b[0m\x1b[2K"); // bash draws it again
            return;
        }
        let (buffer, cursor) = (self.popup.options.buffer.clone(), self.popup.options.cursor);
        let now = (
            std::mem::replace(&mut self.popup.buffer, buffer),
            std::mem::replace(&mut self.popup.cursor, cursor),
        );
        self.show_line(&now);
    }
}

/// In bash the prompt and the line are off the screen by now: show them, if they fit on
/// one row.
fn prompt_line(prompt: &str, buffer: &str, cursor: usize, columns: usize) -> String {
    let last = prompt.rsplit('\n').next().unwrap_or(prompt);
    let last: String = last.chars().filter(|c| !matches!(c, '\u{1}' | '\u{2}')).collect();
    if width(&without_escapes(&last)) + width(buffer) >= columns || buffer.contains('\n') {
        return String::new();
    }
    let back = match width(&buffer[cursor..]) {
        0 => String::new(),
        cells => format!("\x1b[{cells}D"),
    };
    format!("\r{last}\x1b[0m{buffer}{back}")
}

/// A prompt without its colours and titles.
fn without_escapes(text: &str) -> String {
    let (mut out, mut rest) = (String::new(), text);
    while let Some((before, after)) = rest.split_once('\x1b') {
        out.push_str(before);
        let end = match after.chars().next() {
            Some('[') => after[1..].find(|c: char| ('@'..='~').contains(&c)).map(|at| at + 2),
            Some(']') => {
                let bell = after.find('\x07').map(|at| at + 1);
                let slash = after.find("\x1b\\").map(|at| at + 2);
                bell.into_iter().chain(slash).min()
            }
            Some(other) => Some(other.len_utf8()),
            None => None,
        };
        rest = end.map_or("", |end| &after[end..]);
    }
    out + rest
}
