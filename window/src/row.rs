//! One suggestion in the window.

use gtk::pango::EllipsizeMode;
use gtk::prelude::*;
use gtk::{Align, Image, Label, ListBoxRow, Orientation};
use xorez_hint::ui::controller::Row;

fn icon(kind: &str) -> &'static str {
    match kind {
        "COMMAND" | "SUBCOMMAND" | "EXECUTABLE" => "xorez-hint-command-symbolic",
        "OPTION" => "xorez-hint-option-symbolic",
        "FILE" => "xorez-hint-file-symbolic",
        "DIRECTORY" => "xorez-hint-directory-symbolic",
        "HISTORY" => "xorez-hint-history-symbolic",
        "HOST" => "xorez-hint-host-symbolic",
        _ => "xorez-hint-argument-symbolic",
    }
}

fn label(text: &str, style: &str) -> Label {
    let label = Label::builder().label(text).xalign(0.0).max_width_chars(46);
    label.ellipsize(EllipsizeMode::End).css_classes([style]).build()
}

pub fn build(row: &Row) -> ListBoxRow {
    let text = gtk::Box::builder().orientation(Orientation::Vertical).hexpand(true);
    let text = text.valign(Align::Center).build();
    text.append(&label(&row.text, "name"));
    if !row.description.is_empty() {
        text.append(&label(&row.description, "about"));
    }
    let kind = label(&row.kind, "kind");
    kind.set_ellipsize(EllipsizeMode::None);
    kind.set_valign(Align::Center);
    let line = gtk::Box::builder().spacing(9).build();
    line.append(&Image::from_icon_name(icon(&row.kind)));
    line.append(&text);
    line.append(&kind);
    ListBoxRow::builder().focusable(false).child(&line).build()
}
