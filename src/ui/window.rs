//! Show the popup as a window next to the cursor. The window is a program of its own,
//! slash-hint-window; this is the side that talks to it.
//!
//! Only possible on X11, in a terminal that tells programs its window number. Wayland
//! deliberately does not tell a program where other windows are, so there the popup is
//! drawn in the terminal instead.

use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::{Value, json};

use super::controller::Row;
use super::screen::Screen;
use super::terminal::TerminalView;
use crate::communication::client::reach;
use crate::utils::env::Env;
use crate::utils::paths::Paths;
use crate::utils::platform::window_id;
use crate::utils::process::alone;

/// What the window reports.
#[derive(Debug, PartialEq)]
pub enum Event {
    Hover(usize),
    Click(usize),
    /// It could not be placed, or it is gone.
    Failed,
}

pub struct WindowView {
    stream: UnixStream,
    left: Vec<u8>,
    terminal: u32,
    cell: (f64, f64),
}

impl WindowView {
    /// None if a window is not possible here, or not yet: it is then started for the
    /// next Tab, and this one is drawn in the terminal.
    pub fn open(env: &Env, screen: &mut Screen) -> Option<WindowView> {
        let terminal = window_id(env)?;
        let cell = screen.cell()?;
        let Ok(stream) = reach(&Paths::of(env).window_socket()) else {
            start(env);
            return None;
        };
        let limit = Some(Duration::from_millis(500));
        stream.set_read_timeout(limit).and_then(|()| stream.set_write_timeout(limit)).ok()?;
        Some(WindowView { stream, left: Vec::new(), terminal, cell })
    }

    pub fn draw(&mut self, place: &TerminalView, rows: &[Row], selected: usize) {
        let rows: Vec<Value> = rows
            .iter()
            .map(|row| json!({"text": row.text, "description": row.description, "kind": row.kind}))
            .collect();
        let message = json!({
            "type": "show", "window": self.terminal, "row": place.row, "column": place.column,
            "cell": [self.cell.0, self.cell.1], "selected": selected, "rows": rows,
        });
        // If it is gone, reading from it will say so and the terminal takes over.
        let _ = self.stream.write_all(format!("{message}\n").as_bytes());
    }

    pub fn events(&mut self) -> Vec<Event> {
        let mut part = [0; 4096];
        let size = self.stream.read(&mut part).unwrap_or(0);
        if size == 0 {
            return vec![Event::Failed];
        }
        self.left.extend_from_slice(&part[..size]);
        let mut events = Vec::new();
        while let Some(end) = self.left.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = self.left.drain(..=end).collect();
            let message: Value = serde_json::from_slice(&line).unwrap_or_default();
            let index = message["index"].as_u64().unwrap_or(0) as usize;
            events.push(match message["type"].as_str() {
                Some("hover") => Event::Hover(index),
                Some("click") => Event::Click(index),
                _ => Event::Failed,
            });
        }
        events
    }
}

impl AsFd for WindowView {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.stream.as_fd()
    }
}

/// The program that shows the window.
pub fn program(env: &Env) -> PathBuf {
    env.root().join("lib/slash-hint/slash-hint-window")
}

/// Start the window program in the background, on its own.
fn start(env: &Env) {
    let mut command = Command::new(program(env));
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    // Without GTK it does not start, and the popup stays in the terminal.
    let _ = alone(&mut command).spawn();
}

/// End the window program, if it is running.
pub fn stop(env: &Env) {
    let _ = reach(&Paths::of(env).window_socket())
        .and_then(|mut stream| stream.write_all(b"{\"type\":\"quit\"}\n"));
}
