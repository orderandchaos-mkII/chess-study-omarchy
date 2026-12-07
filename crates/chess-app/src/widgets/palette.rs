//! `Ctrl+K` fuzzy command palette (`AdwDialog`) and keyboard shortcuts sheet.

use adw::prelude::*;
use chess_state::palette::{CommandId, search_commands};
use gtk4::{self as gtk, gdk, glib};
use libadwaita as adw;
use std::{cell::RefCell, rc::Rc};

pub fn show_command_palette<F>(parent: &adw::ApplicationWindow, on_select: F)
where
    F: Fn(CommandId) + 'static,
{
    let dialog = adw::Dialog::builder()
        .title("Command Palette")
        .content_width(500)
        .content_height(420)
        .build();

    let outer = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let search = gtk::SearchEntry::builder()
        .placeholder_text("Type a command…")
        .margin_start(12)
        .margin_end(12)
        .margin_top(12)
        .margin_bottom(8)
        .hexpand(true)
        .build();
    outer.append(&search);
    outer.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::Single)
        .css_classes(["navigation-sidebar"])
        .build();
    let scroller = gtk::ScrolledWindow::builder()
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&list)
        .build();
    outer.append(&scroller);
    dialog.set_child(Some(&outer));

    let ids: Rc<RefCell<Vec<CommandId>>> = Rc::new(RefCell::new(Vec::new()));
    let on_select = Rc::new(on_select);

    let populate = {
        let list = list.clone();
        let ids = Rc::clone(&ids);
        move |query: &str| {
            while let Some(child) = list.first_child() {
                list.remove(&child);
            }
            let matches = search_commands(query);
            let mut slot = ids.borrow_mut();
            slot.clear();
            for cmd in matches {
                slot.push(cmd.id);
                let row_box = gtk::Box::builder()
                    .orientation(gtk::Orientation::Horizontal)
                    .spacing(12)
                    .margin_start(10)
                    .margin_end(10)
                    .margin_top(6)
                    .margin_bottom(6)
                    .build();
                let text_col = gtk::Box::builder()
                    .orientation(gtk::Orientation::Vertical)
                    .spacing(1)
                    .hexpand(true)
                    .build();
                let title = gtk::Label::builder()
                    .label(cmd.title)
                    .xalign(0.0)
                    .css_classes(["heading"])
                    .build();
                let sub = gtk::Label::builder()
                    .label(cmd.subtitle)
                    .xalign(0.0)
                    .ellipsize(gtk::pango::EllipsizeMode::End)
                    .css_classes(["dim-label", "caption"])
                    .build();
                text_col.append(&title);
                text_col.append(&sub);
                row_box.append(&text_col);
                if !cmd.shortcut.is_empty() {
                    let badge = gtk::Label::builder()
                        .label(cmd.shortcut)
                        .css_classes(["chess-pill", "dim-label"])
                        .valign(gtk::Align::Center)
                        .build();
                    row_box.append(&badge);
                }
                let row = gtk::ListBoxRow::builder().child(&row_box).build();
                list.append(&row);
            }
            if let Some(first) = list.row_at_index(0) {
                list.select_row(Some(&first));
            }
        }
    };

    populate("");

    {
        let populate = populate.clone();
        search.connect_search_changed(move |entry| {
            populate(&entry.text());
        });
    }

    let activate_selected = {
        let list = list.clone();
        let ids = Rc::clone(&ids);
        let dialog = dialog.clone();
        let on_select = Rc::clone(&on_select);
        move || {
            let idx = list.selected_row().map(|r| r.index()).unwrap_or(0);
            if idx >= 0
                && let Some(&cmd) = ids.borrow().get(idx as usize)
            {
                dialog.close();
                on_select(cmd);
            }
        }
    };

    {
        let dialog = dialog.clone();
        let ids = Rc::clone(&ids);
        let on_select = Rc::clone(&on_select);
        list.connect_row_activated(move |_, row| {
            let idx = row.index();
            if idx >= 0
                && let Some(&cmd) = ids.borrow().get(idx as usize)
            {
                dialog.close();
                on_select(cmd);
            }
        });
    }

    {
        let activate = activate_selected.clone();
        search.connect_activate(move |_| activate());
    }

    let key_ctrl = gtk::EventControllerKey::new();
    {
        let list = list.clone();
        let dialog = dialog.clone();
        let ids = Rc::clone(&ids);
        key_ctrl.connect_key_pressed(move |_, key, _, _| match key {
            gdk::Key::Escape => {
                dialog.close();
                glib::Propagation::Stop
            }
            gdk::Key::Down => {
                let len = ids.borrow().len() as i32;
                if len > 0 {
                    let cur = list.selected_row().map(|r| r.index()).unwrap_or(-1);
                    let next = (cur + 1).min(len - 1);
                    if let Some(row) = list.row_at_index(next) {
                        list.select_row(Some(&row));
                    }
                }
                glib::Propagation::Stop
            }
            gdk::Key::Up => {
                let len = ids.borrow().len() as i32;
                if len > 0 {
                    let cur = list.selected_row().map(|r| r.index()).unwrap_or(0);
                    let prev = (cur - 1).max(0);
                    if let Some(row) = list.row_at_index(prev) {
                        list.select_row(Some(&row));
                    }
                }
                glib::Propagation::Stop
            }
            gdk::Key::Return | gdk::Key::KP_Enter => {
                activate_selected();
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        });
    }
    search.add_controller(key_ctrl);

    dialog.present(Some(parent));
    search.grab_focus();
}

pub fn show_shortcuts_dialog(parent: &adw::ApplicationWindow) {
    let dialog = adw::Dialog::builder()
        .title("Keyboard Shortcuts")
        .content_width(460)
        .build();

    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());

    let content = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_start(18)
        .margin_end(18)
        .margin_top(12)
        .margin_bottom(18)
        .build();

    let sections: &[(&str, &[(&str, &str)])] = &[
        (
            "Global",
            &[
                ("Ctrl+K", "Open Command Palette"),
                (
                    "Ctrl+1 .. Ctrl+4",
                    "Switch hub (Study, Games, Train, Repertoire)",
                ),
                ("Ctrl+,", "Open Preferences"),
                ("?", "Show Keyboard Shortcuts"),
                (
                    "Escape",
                    "Dismiss selection / overlay (one layer per press)",
                ),
            ],
        ),
        (
            "Board & Study",
            &[
                ("← / → or h / l", "Previous / next move"),
                (
                    "↑ / ↓ or Home / End",
                    "First / last move (or cycle variation)",
                ),
                ("f", "Flip board orientation"),
                ("e", "Toggle live Stockfish evaluation"),
                (
                    "Tab → Arrows → Space",
                    "Keyboard roving cursor & move entry",
                ),
                (
                    "Right-click / drag",
                    "Toggle square highlight or draw arrow",
                ),
            ],
        ),
    ];

    for (heading, rows) in sections {
        let group = adw::PreferencesGroup::builder().title(*heading).build();
        for (keys, desc) in *rows {
            let row = adw::ActionRow::builder().title(*desc).build();
            let pill = gtk::Label::builder()
                .label(*keys)
                .css_classes(["chess-pill", "tabular-nums"])
                .valign(gtk::Align::Center)
                .build();
            row.add_suffix(&pill);
            group.add(&row);
        }
        content.append(&group);
    }

    let scroller = gtk::ScrolledWindow::builder()
        .propagate_natural_height(true)
        .max_content_height(520)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&content)
        .build();
    toolbar.set_content(Some(&scroller));
    dialog.set_child(Some(&toolbar));
    dialog.present(Some(parent));
}
