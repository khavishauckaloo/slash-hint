//! What GTK 4 no longer offers: finding out where a window is, and placing one. Uses a
//! connection of its own.

use x11rb::connection::Connection;
use x11rb::errors::ReplyError;
use x11rb::protocol::xproto::{
    ChangeWindowAttributesAux, ConfigureWindowAux, ConnectionExt, StackMode,
};
use x11rb::rust_connection::{ConnectError, RustConnection};

pub struct X11 {
    connection: RustConnection,
    root: u32,
}

impl X11 {
    pub fn new() -> Result<X11, ConnectError> {
        let (connection, screen) = RustConnection::connect(None)?;
        let root = connection.setup().roots[screen].root;
        Ok(X11 { connection, root })
    }

    /// The top left corner of a window on the screen.
    pub fn position(&self, window: u32) -> Result<(f64, f64), ReplyError> {
        let place = self.connection.translate_coordinates(window, self.root, 0, 0)?.reply()?;
        Ok((f64::from(place.dst_x), f64::from(place.dst_y)))
    }

    /// Keep the window manager away, so that the keyboard stays with the terminal.
    pub fn unmanage(&self, window: u32) -> Result<(), ReplyError> {
        let change = ChangeWindowAttributesAux::new().override_redirect(1);
        self.connection.change_window_attributes(window, &change)?.check()
    }

    pub fn place(&self, window: u32, x: f64, y: f64) -> Result<(), ReplyError> {
        let place = ConfigureWindowAux::new().x(x as i32).y(y as i32).stack_mode(StackMode::ABOVE);
        self.connection.configure_window(window, &place)?.check()
    }
}
