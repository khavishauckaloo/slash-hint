//! The terminal in raw mode, with everything undone at the end.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
use std::time::{Duration, Instant};

use nix::libc::{TIOCGWINSZ, winsize};
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use nix::sys::termios::{SetArg, Termios, cfmakeraw, tcgetattr, tcsetattr};

nix::ioctl_read_bad!(window_size, TIOCGWINSZ, winsize);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Key {
    Up,
    Down,
    PageUp,
    PageDown,
    Accept,
    Backspace,
    Close,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    Key(Key),
    Text(String),
    Mouse {
        button: u32,
        column: usize,
        line: usize,
        pressed: bool,
    },
    /// The terminal says that it was entered or left.
    Focus,
    Other,
}

/// The size in characters and, where the terminal knows it, in pixels.
#[derive(Clone, Copy, Debug)]
pub struct Size {
    pub columns: usize,
    pub lines: usize,
    pub wide: usize,
    pub high: usize,
}

pub struct Screen {
    tty: File,
    saved: Termios,
    /// Read but not used yet.
    pub left: Vec<u8>,
}

impl Screen {
    pub fn open() -> io::Result<Screen> {
        let tty = OpenOptions::new().read(true).write(true).open("/dev/tty")?;
        let saved = tcgetattr(&tty)?;
        let mut raw = saved.clone();
        cfmakeraw(&mut raw);
        tcsetattr(&tty, SetArg::TCSADRAIN, &raw)?;
        Ok(Screen { tty, saved, left: Vec::new() })
    }

    pub fn write(&mut self, text: &str) {
        // A terminal that is gone needs no cleaning up either.
        let _ = self.tty.write_all(text.as_bytes());
    }

    /// Read what arrives within this time.
    pub fn read(&mut self, limit: Duration) {
        let limit = PollTimeout::try_from(limit).unwrap_or(PollTimeout::MAX);
        let mut part = [0; 4096];
        if poll(&mut [PollFd::new(self.tty.as_fd(), PollFlags::POLLIN)], limit) == Ok(1) {
            let size = self.tty.read(&mut part).unwrap_or(0);
            self.left.extend_from_slice(&part[..size]);
        }
    }

    pub fn size(&self) -> Size {
        let mut found = winsize { ws_row: 0, ws_col: 0, ws_xpixel: 0, ws_ypixel: 0 };
        // SAFETY: the call fills in this structure and nothing else.
        let _ = unsafe { window_size(self.tty.as_raw_fd(), &mut found) };
        let or = |value: u16, usual: usize| if value == 0 { usual } else { value.into() };
        Size {
            columns: or(found.ws_col, 80),
            lines: or(found.ws_row, 24),
            wide: found.ws_xpixel.into(),
            high: found.ws_ypixel.into(),
        }
    }

    /// Ask the terminal something. The answer is numbers between `start` and `end`, and
    /// is taken out of what was read. None if it does not answer.
    pub fn question(
        &mut self,
        text: &str,
        start: &[u8],
        end: u8,
        limit: Duration,
    ) -> Option<(usize, usize)> {
        self.write(text);
        let until = Instant::now() + limit;
        loop {
            let left = until.checked_duration_since(Instant::now())?;
            self.read(left);
            for at in 0..self.left.len() {
                let Some(rest) = self.left[at..].strip_prefix(start) else { continue };
                let Some(size) = rest.iter().position(|byte| *byte == end) else { continue };
                if let [one, two] = numbers(&rest[..size])[..] {
                    self.left.drain(at..at + start.len() + size + 1);
                    return Some((one, two));
                }
            }
        }
    }

    /// Row and column of the cursor.
    pub fn cursor(&mut self) -> Option<(usize, usize)> {
        self.question("\x1b[6n", b"\x1b[", b'R', Duration::from_millis(300))
    }

    /// The size of one character in pixels, wide and high.
    pub fn cell(&mut self) -> Option<(f64, f64)> {
        let size = self.size();
        if size.wide > 0 && size.high > 0 {
            let cell = |pixels: usize, count: usize| pixels as f64 / count as f64;
            return Some((cell(size.wide, size.columns), cell(size.high, size.lines)));
        }
        let limit = Duration::from_millis(150);
        let (high, wide) = self.question("\x1b[16t", b"\x1b[6;", b't', limit)?;
        Some((wide as f64, high as f64))
    }

    /// Everything that has arrived.
    pub fn inputs(&mut self) -> Vec<Input> {
        let mut out = Vec::new();
        while !self.left.is_empty() {
            let size = match length(&self.left) {
                Some(size) => size,
                None => {
                    // Escape itself, or the start of an arrow or a letter.
                    self.read(Duration::from_millis(30));
                    length(&self.left).unwrap_or(self.left.len())
                }
            };
            let bytes: Vec<u8> = self.left.drain(..size).collect();
            out.push(understand(&bytes));
        }
        out
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.write("\x1b[?1003l\x1b[?1006l\x1b[0m");
        // TCSADRAIN keeps keys that were typed ahead for the shell.
        let _ = tcsetattr(&self.tty, SetArg::TCSADRAIN, &self.saved);
    }
}

impl AsFd for Screen {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.tty.as_fd()
    }
}

/// How long the first key is, or None if more may be coming.
fn length(bytes: &[u8]) -> Option<usize> {
    let size = match bytes[0] {
        0x1b => match bytes.get(1)? {
            b'[' => {
                let end = bytes[2..].iter().position(|byte| (0x40..0x7f).contains(byte))?;
                end + 3
            }
            b'O' => 3,
            _ => 1,
        },
        0xc0..0xe0 => 2,
        0xe0..0xf0 => 3,
        0xf0.. => 4,
        _ => 1,
    };
    (bytes.len() >= size).then_some(size)
}

fn numbers(bytes: &[u8]) -> Vec<usize> {
    let parts = bytes.split(|byte| *byte == b';');
    parts.filter_map(|part| std::str::from_utf8(part).ok()?.parse().ok()).collect()
}

fn understand(bytes: &[u8]) -> Input {
    let key = match bytes {
        b"\x1b[A" | b"\x1bOA" | b"\x10" | b"\x1b[Z" => Key::Up,
        b"\x1b[B" | b"\x1bOB" | b"\x0e" | b"\t" => Key::Down,
        b"\x1b[5~" => Key::PageUp,
        b"\x1b[6~" => Key::PageDown,
        b"\r" | b"\n" | b"\x1b[C" | b"\x1bOC" => Key::Accept,
        b"\x7f" | b"\x08" => Key::Backspace,
        b"\x1b" | b"\x03" | b"\x07" => Key::Close,
        b"\x1b[I" | b"\x1b[O" => return Input::Focus,
        [0x1b, b'[', b'<', middle @ .., end @ (b'M' | b'm')] => {
            return match numbers(middle)[..] {
                [button, column, line] => {
                    Input::Mouse { button: button as u32, column, line, pressed: *end == b'M' }
                }
                _ => Input::Other,
            };
        }
        [first, ..] if *first >= 0x20 => {
            return Input::Text(String::from_utf8_lossy(bytes).into_owned());
        }
        _ => return Input::Other,
    };
    Input::Key(key)
}
