//! Chess Study for Omarchy — GTK 4 / Libadwaita entry point (`chess-study`).

mod app;
mod assets;
mod theme;
mod views;
mod widgets;

use adw::prelude::*;
use chess_state::config::{APP_ID, AppPaths};
use gtk4 as gtk;
use libadwaita as adw;

fn main() -> gtk::glib::ExitCode {
    let paths = AppPaths::resolve();
    if let Err(err) = paths.ensure_dirs() {
        eprintln!("chess-study: warning creating XDG directories: {err}");
    }
    if let Err(err) = chess_core::store::initialize(&paths.database) {
        eprintln!(
            "chess-study: warning initializing database {}: {err}",
            paths.database.display()
        );
    }

    let application = adw::Application::builder().application_id(APP_ID).build();

    let paths_for_activate = paths.clone();
    application.connect_activate(move |gtk_app| {
        if let Some(existing) = gtk_app.active_window() {
            existing.present();
            return;
        }
        app::build_window(gtk_app, paths_for_activate.clone());
    });

    application.run()
}
