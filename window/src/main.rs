//! The program behind the optional GTK popup.
//!
//! GTK takes too long to start on every Tab, so this stays in memory between popups and
//! stops after fifteen minutes without one. The popup tells it what to show through a
//! socket, one JSON object per line.

mod popup;
mod row;
mod x11;

use std::cell::{Cell, RefCell};
use std::fs::{self, Permissions};
use std::io::{ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::process::exit;
use std::rc::Rc;
use std::time::Duration;

use gtk::glib::{self, ControlFlow, IOCondition, MainLoop};
use gtk::{gdk, gio};
use serde_json::{Value, json};
use slash_hint::communication::security::is_from;
use slash_hint::utils::env::Env;
use slash_hint::utils::paths::{Paths, make_private};

use popup::Popup;

/// Minutes without a popup until it stops.
const QUIET: u64 = 15;

fn main() {
    if std::env::args().any(|word| word == "--check") {
        // That it runs at all means that libadwaita is there too.
        println!("GTK {}.{} and libadwaita", gtk::major_version(), gtk::minor_version());
        return;
    }
    let paths = Paths::of(&Env::current());
    if UnixStream::connect(paths.window_socket()).is_ok() {
        return; // one is running already
    }
    if let Err(why) = run(&paths) {
        eprintln!("slash-hint: {why}");
        exit(1);
    }
}

fn run(paths: &Paths) -> Result<(), String> {
    gdk::set_allowed_backends("x11");
    let screen = "the window popup needs an X11 display";
    gtk::init().and_then(|()| adw::init()).map_err(|_| screen)?;
    let display = gdk::Display::default().ok_or(screen)?;
    gio::resources_register_include!("window.gresource").map_err(|error| error.to_string())?;
    // The look is fixed; the desktop's light or dark setting does not change it.
    adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceDark);
    let style = gtk::CssProvider::new();
    style.load_from_resource("/slash-hint/styles.css");
    let first = gtk::STYLE_PROVIDER_PRIORITY_USER;
    gtk::style_context_add_provider_for_display(&display, &style, first);
    gtk::IconTheme::for_display(&display).add_resource_path("/slash-hint/icons");

    let address = paths.window_socket();
    let listener = listen(paths, &address).map_err(|error| error.to_string())?;
    let program = Rc::new(Program {
        client: RefCell::default(),
        used: Cell::new(true),
        popup: Popup::new().map_err(|error| error.to_string())?,
        main: MainLoop::new(None, false),
    });
    program.popup.connect(glib::clone!(
        #[strong]
        program,
        move |kind, index| program.send(&json!({"type": kind, "index": index}))
    ));
    glib_unix::unix_fd_add_local(
        listener.as_raw_fd(),
        IOCondition::IN,
        glib::clone!(
            #[strong]
            program,
            move |_, _| {
                if let Ok((stream, _)) = listener.accept() {
                    program.welcome(stream);
                }
                ControlFlow::Continue
            }
        ),
    );
    glib::timeout_add_local(
        Duration::from_secs(QUIET * 60),
        glib::clone!(
            #[strong]
            program,
            move || {
                // Two looks in a row without a popup between them.
                if program.client.borrow().is_none() && !program.used.replace(false) {
                    program.main.quit();
                }
                ControlFlow::Continue
            }
        ),
    );
    program.main.run();
    let _ = fs::remove_file(address);
    Ok(())
}

fn listen(paths: &Paths, address: &PathBuf) -> std::io::Result<UnixListener> {
    make_private(&paths.runtime)?;
    let _ = fs::remove_file(address); // nobody answered there
    let listener = UnixListener::bind(address)?;
    fs::set_permissions(address, Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

struct Client {
    stream: UnixStream,
    left: Vec<u8>,
}

struct Program {
    /// The popup that is open. Only one can be, because only one has the keyboard.
    client: RefCell<Option<Client>>,
    /// Whether there was one lately.
    used: Cell<bool>,
    popup: Popup,
    main: MainLoop,
}

impl Program {
    fn welcome(self: &Rc<Self>, stream: UnixStream) {
        if !is_from(&stream, slash_hint::utils::paths::user())
            || stream.set_nonblocking(true).is_err()
        {
            return;
        }
        let number = stream.as_raw_fd();
        self.used.set(true);
        *self.client.borrow_mut() = Some(Client { stream, left: Vec::new() });
        let program = self.clone();
        let when = IOCondition::IN | IOCondition::HUP;
        glib_unix::unix_fd_add_local(number, when, move |number, _| program.read(number));
    }

    /// Read from the open popup. The window hides when it leaves.
    fn read(&self, number: i32) -> ControlFlow {
        let messages = {
            let mut client = self.client.borrow_mut();
            // An older one that was replaced is closed already.
            let Some(open) = client.as_mut().filter(|open| open.stream.as_raw_fd() == number)
            else {
                return ControlFlow::Break;
            };
            let mut part = [0; 1 << 16];
            match open.stream.read(&mut part) {
                Err(error) if error.kind() == ErrorKind::WouldBlock => {}
                Ok(0) | Err(_) => {
                    *client = None;
                    self.popup.hide();
                    return ControlFlow::Break;
                }
                Ok(size) => open.left.extend_from_slice(&part[..size]),
            }
            let mut messages = Vec::new();
            while let Some(end) = open.left.iter().position(|byte| *byte == b'\n') {
                let line: Vec<u8> = open.left.drain(..=end).collect();
                messages.push(serde_json::from_slice::<Value>(&line).unwrap_or_default());
            }
            messages
        };
        for message in messages {
            match message["type"].as_str() {
                Some("quit") => self.main.quit(),
                Some("show") if self.popup.show(&message) => {}
                _ => self.send(&json!({"type": "failed"})),
            }
        }
        ControlFlow::Continue
    }

    fn send(&self, message: &Value) {
        if let Some(client) = &mut *self.client.borrow_mut() {
            // If it left, reading says so next.
            let _ = client.stream.write_all(format!("{message}\n").as_bytes());
        }
    }
}
