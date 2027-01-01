//! The window: a list next to the text cursor that never takes the keyboard away from
//! the terminal.

use std::cell::{Cell, RefCell};
use std::error::Error;
use std::rc::Rc;

use gdk4_x11::X11Surface;
use gtk::gdk::{self, Rectangle};
use gtk::prelude::*;
use gtk::{EventControllerMotion, GestureClick, ListBox, PolicyType, SelectionMode, glib};
use serde_json::Value;
use xorez_hint::ui::controller::Row;

use crate::row;
use crate::x11::X11;

const WIDTH: i32 = 460;
const HEIGHT: i32 = 7 * 46;

pub struct Popup {
    window: gtk::Window,
    scroll: gtk::ScrolledWindow,
    list: ListBox,
    x11: Rc<X11>,
    number: Cell<Option<u32>>,
    rows: RefCell<Value>,
}

impl Popup {
    pub fn new() -> Result<Popup, Box<dyn Error>> {
        let list = ListBox::builder().selection_mode(SelectionMode::Browse).focusable(false);
        let list = list.build();
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(HEIGHT)
            .width_request(WIDTH)
            .child(&list)
            .build();
        let window = gtk::Window::builder()
            .decorated(false)
            .resizable(false)
            .focusable(false)
            .can_focus(false)
            .title("Xorez Hint")
            .css_classes(["xorez-hint"])
            .child(&scroll)
            .build();
        let x11 = Rc::new(X11::new()?);
        Ok(Popup { window, scroll, list, x11, number: Cell::default(), rows: RefCell::default() })
    }

    /// Say when a row is pointed at or clicked.
    pub fn connect(&self, report: impl Fn(&str, i32) + 'static) {
        let report = Rc::new(report);
        let motion = EventControllerMotion::new();
        let (list, tell) = (self.list.clone(), report.clone());
        motion.connect_motion(move |_, _, y| {
            let row = list.row_at_y(y as i32).filter(|row| !row.is_selected());
            if let Some(row) = row {
                list.select_row(Some(&row));
                tell("hover", row.index());
            }
        });
        self.list.add_controller(motion);
        let click = GestureClick::new();
        let list = self.list.clone();
        click.connect_released(move |_, _, _, y| {
            if let Some(row) = list.row_at_y(y as i32) {
                report("click", row.index());
            }
        });
        self.list.add_controller(click);
    }

    pub fn hide(&self) {
        self.window.set_visible(false);
    }

    /// Fill the list and put the window under the text cursor. False if that is not
    /// possible.
    pub fn show(&self, message: &Value) -> bool {
        self.fill(&message["rows"]);
        self.select(message["selected"].as_i64().unwrap_or(0) as i32);
        self.place(message).is_some()
    }

    fn fill(&self, rows: &Value) {
        if *self.rows.borrow() != *rows {
            self.list.remove_all();
            for row in rows.as_array().into_iter().flatten() {
                self.list.append(&row::build(&Row::read(row)));
            }
            self.rows.replace(rows.clone());
        }
    }

    fn place(&self, message: &Value) -> Option<()> {
        let number = |value: &Value| value.as_f64();
        let terminal = u32::try_from(message["window"].as_u64()?).ok()?;
        let origin = self.x11.position(terminal).ok()?;
        let cell = (number(&message["cell"][0])?, number(&message["cell"][1])?);
        let own = self.realize()?;
        self.window.set_visible(true);
        let mut x = origin.0 + (number(&message["column"])? - 1.0) * cell.0;
        let mut y = origin.1 + number(&message["row"])? * cell.1 + 4.0;
        let (_, size) = self.window.preferred_size();
        if let Some(area) = monitor(x, y) {
            let right = f64::from(area.x() + area.width() - size.width() - 8);
            x = x.min(right).max(f64::from(area.x()));
            // Too close to the bottom: above the line instead.
            if y + f64::from(size.height()) > f64::from(area.y() + area.height()) {
                y -= f64::from(size.height()) + cell.1 + 8.0;
            }
        }
        // Again once GTK has shown it, because it has an opinion of its own.
        let x11 = self.x11.clone();
        glib::idle_add_local_once(move || drop(x11.place(own, x, y)));
        self.x11.place(own, x, y).ok()
    }

    /// The number X11 knows our window by. It is kept away from the window manager
    /// before it is seen for the first time.
    fn realize(&self) -> Option<u32> {
        if self.number.get().is_none() {
            WidgetExt::realize(&self.window);
            let surface = self.window.surface()?.downcast::<X11Surface>().ok()?;
            let number = surface.xid() as u32;
            self.x11.unmanage(number).ok()?;
            self.number.set(Some(number));
        }
        self.number.get()
    }

    /// Select a row and scroll to it.
    fn select(&self, index: i32) {
        let Some(row) = self.list.row_at_index(index) else { return };
        self.list.select_row(Some(&row));
        let (list, bar) = (self.list.clone(), self.scroll.vadjustment());
        glib::idle_add_local_once(move || {
            let Some(area) = row.compute_bounds(&list) else { return };
            let (top, bottom) = (f64::from(area.y()), f64::from(area.y() + area.height()));
            bar.clamp_page(top, bottom);
        });
    }
}

/// The part of the screen that has this point.
fn monitor(x: f64, y: f64) -> Option<Rectangle> {
    let monitors = gdk::Display::default()?.monitors();
    let monitors = monitors.iter::<gdk::Monitor>().flatten();
    let mut areas = monitors.map(|monitor| monitor.geometry());
    areas.find(|area| area.contains_point(x as i32, y as i32))
}
