//! Calm placeholder pages for hubs implemented in Milestones 3 & 4 (`Games`,
//! `Train`, `Repertoire`), keeping the 4-hub navigation rail functional now.

use adw::prelude::*;
use gtk4 as gtk;
use libadwaita as adw;

pub fn build_games_stub<F>(on_import: F) -> gtk::Widget
where
    F: Fn() + 'static,
{
    let btn = gtk::Button::builder()
        .label("Import PGN file…")
        .css_classes(["pill", "suggested-action"])
        .halign(gtk::Align::Center)
        .build();
    btn.connect_clicked(move |_| on_import());

    adw::StatusPage::builder()
        .icon_name("view-list-symbolic")
        .title("Games & Analytics")
        .description("Full Games table, 4-KPI Overview, Openings, Repertoire Insights, and Scout arrive in Milestone 3. You can already import PGNs and browse them in Study → Explorer.")
        .child(&btn)
        .build()
        .upcast()
}

pub fn build_train_stub() -> gtk::Widget {
    adw::StatusPage::builder()
        .icon_name("media-playback-start-symbolic")
        .title("Train")
        .description("Gym tactics, blunder avoidance, persisted Guess-the-Move sessions with voice notes, and session History arrive in Milestone 4.")
        .build()
        .upcast()
}

pub fn build_repertoire_stub() -> gtk::Widget {
    adw::StatusPage::builder()
        .icon_name("accessories-dictionary-symbolic")
        .title("Repertoire")
        .description("Chapter editor and cross-run line drilling arrive in Milestone 4. You can already save Study lines into repertoire chapters via the board ••• menu or Ctrl+K.")
        .build()
        .upcast()
}
