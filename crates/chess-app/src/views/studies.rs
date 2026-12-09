//! **Studies** hub (`Ctrl+2`): dedicated library for saved studies, unlocked game
//! copies, and auto-saved drafts — kept completely separate from played `Games`.

use adw::prelude::*;
use chess_state::{
    games::format_unix_date,
    studies::{StudiesFilter, StudiesState, StudyListItem},
};
use gtk4 as gtk;
use libadwaita as adw;
use std::{
    cell::Cell,
    rc::Rc,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Debug)]
pub enum StudiesAction {
    NewStudy,
    OpenStudy(i64),
    RenameStudy { id: i64, current_title: String },
    DuplicateStudy(i64),
    DeleteStudy(i64),
    SetFilter(StudiesFilter),
    SetSearch(String),
    ClearFilters,
}

type ActionCallback = Rc<dyn Fn(StudiesAction)>;

pub struct StudiesView {
    root: gtk::Box,
    content_col: gtk::Box,
    summary_lbl: gtk::Label,
    filter_buttons: [(StudiesFilter, gtk::ToggleButton); 3],
    search_entry: gtk::SearchEntry,
    rows_box: gtk::Box,
    scroller: gtk::ScrolledWindow,
    syncing_ui: Rc<Cell<bool>>,
    on_action: ActionCallback,
}

impl StudiesView {
    pub fn new<F>(initial: &StudiesState, on_action: F) -> Self
    where
        F: Fn(StudiesAction) + 'static,
    {
        let on_action: ActionCallback = Rc::new(on_action);
        let syncing_ui = Rc::new(Cell::new(false));

        let root = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .hexpand(true)
            .vexpand(true)
            .build();

        let content_col = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .margin_start(16)
            .margin_end(16)
            .margin_top(12)
            .margin_bottom(12)
            .hexpand(true)
            .vexpand(true)
            .build();

        // ── Header Card ──────────────────────────────────────────────────────
        let header_card = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(12)
            .css_classes(["chess-stat-card"])
            .build();

        let header_text = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(3)
            .hexpand(true)
            .build();
        header_text.append(
            &gtk::Label::builder()
                .label("Studies")
                .xalign(0.0)
                .css_classes(["title-3"])
                .build(),
        );
        let summary_lbl = gtk::Label::builder()
            .label("Saved analysis, game forks, and automatic drafts.")
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(gtk::pango::WrapMode::WordChar)
            .max_width_chars(64)
            .css_classes(["caption", "dim-label", "tabular-nums"])
            .build();
        header_text.append(&summary_lbl);
        header_card.append(&header_text);

        let new_inner = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .build();
        new_inner.append(&gtk::Image::from_icon_name("list-add-symbolic"));
        new_inner.append(&gtk::Label::new(Some("New study")));
        let new_btn = gtk::Button::builder()
            .child(&new_inner)
            .valign(gtk::Align::Center)
            .can_focus(false)
            .tooltip_text("Open a fresh board in Study (auto-saves as a draft on your first edit)")
            .css_classes(["suggested-action"])
            .build();
        {
            let cb = Rc::clone(&on_action);
            new_btn.connect_clicked(move |_| cb(StudiesAction::NewStudy));
        }
        header_card.append(&new_btn);
        content_col.append(&header_card);

        // ── Filter Strip + Search ────────────────────────────────────────────
        let toolbar = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(10)
            .build();

        let filter_strip = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .css_classes(["linked", "chess-tab-strip"])
            .build();
        let make_filter = |filter: StudiesFilter| {
            let btn = gtk::ToggleButton::builder()
                .label(filter.label())
                .can_focus(false)
                .build();
            let cb = Rc::clone(&on_action);
            let guard = Rc::clone(&syncing_ui);
            btn.connect_toggled(move |b| {
                if !guard.get() && b.is_active() {
                    cb(StudiesAction::SetFilter(filter));
                }
            });
            btn
        };
        let f_all = make_filter(StudiesFilter::All);
        let f_games = make_filter(StudiesFilter::FromGames);
        let f_drafts = make_filter(StudiesFilter::Drafts);
        f_games.set_group(Some(&f_all));
        f_drafts.set_group(Some(&f_all));
        syncing_ui.set(true);
        match initial.filter {
            StudiesFilter::All => f_all.set_active(true),
            StudiesFilter::FromGames => f_games.set_active(true),
            StudiesFilter::Drafts => f_drafts.set_active(true),
        }
        syncing_ui.set(false);
        filter_strip.append(&f_all);
        filter_strip.append(&f_games);
        filter_strip.append(&f_drafts);
        toolbar.append(&filter_strip);

        let search_entry = gtk::SearchEntry::builder()
            .placeholder_text("Search studies or moves… (/)")
            .hexpand(true)
            .build();
        {
            let cb = Rc::clone(&on_action);
            let guard = Rc::clone(&syncing_ui);
            search_entry.connect_search_changed(move |entry| {
                if !guard.get() {
                    cb(StudiesAction::SetSearch(entry.text().to_string()));
                }
            });
        }
        toolbar.append(&search_entry);
        content_col.append(&toolbar);

        // ── Study Rows List ──────────────────────────────────────────────────
        let rows_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(4)
            .hexpand(true)
            .build();
        let scroller = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_width(false)
            .hexpand(true)
            .vexpand(true)
            .child(&rows_box)
            .build();
        content_col.append(&scroller);

        let clamp = adw::Clamp::builder()
            .maximum_size(1020)
            .tightening_threshold(840)
            .unit(adw::LengthUnit::Px)
            .hexpand(true)
            .vexpand(true)
            .child(&content_col)
            .build();
        root.append(&clamp);

        let view = Self {
            root,
            content_col,
            summary_lbl,
            filter_buttons: [
                (StudiesFilter::All, f_all),
                (StudiesFilter::FromGames, f_games),
                (StudiesFilter::Drafts, f_drafts),
            ],
            search_entry,
            rows_box,
            scroller,
            syncing_ui,
            on_action,
        };
        view.sync(initial);
        view
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    pub fn focus_search(&self) {
        self.search_entry.grab_focus();
    }

    pub fn set_narrow(&self, narrow: bool) {
        let m = if narrow { 10 } else { 16 };
        self.content_col.set_margin_start(m);
        self.content_col.set_margin_end(m);
    }

    pub fn disable_transitions_for_capture(&self) {}

    pub fn sync(&self, st: &StudiesState) {
        self.syncing_ui.set(true);

        for (filter, btn) in &self.filter_buttons {
            if *filter == st.filter {
                btn.set_active(true);
            }
        }
        if !self.search_entry.has_focus() && self.search_entry.text().as_str() != st.search {
            self.search_entry.set_text(&st.search);
        }

        let total = st.items.len();
        let from_games = st
            .items
            .iter()
            .filter(|i| i.source_game_id.is_some())
            .count();
        let drafts = st.items.iter().filter(|i| i.is_draft).count();
        if total == 0 {
            self.summary_lbl.set_label(
                "Saved analysis, unlocked game copies, and automatic drafts — kept separate from Games.",
            );
        } else {
            let mut parts = vec![plural(total, "study", "studies")];
            if from_games > 0 {
                parts.push(format!("{from_games} from games"));
            }
            if drafts > 0 {
                parts.push(plural(drafts, "draft", "drafts"));
            }
            self.summary_lbl.set_label(&parts.join(" · "));
        }

        clear_box(&self.rows_box);
        let filtered = st.filtered();
        if total == 0 {
            self.rows_box.append(&self.empty_studies_card());
        } else if filtered.is_empty() {
            self.rows_box.append(&self.empty_filter_card());
        } else {
            let now = unix_now();
            for item in filtered {
                self.rows_box.append(&self.build_study_row(item, now));
            }
        }

        self.scroller.vadjustment().set_value(0.0);
        self.syncing_ui.set(false);
    }

    fn build_study_row(&self, item: &StudyListItem, now: i64) -> gtk::Box {
        let outer = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(8)
            .css_classes(["chess-games-row"])
            .build();

        let text_col = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(3)
            .hexpand(true)
            .margin_top(4)
            .margin_bottom(4)
            .build();

        // Line 1: Title + concise tags
        let line1 = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(6)
            .build();
        let title_lbl = gtk::Label::builder()
            .label(&item.title)
            .xalign(0.0)
            .hexpand(true)
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .css_classes(["heading"])
            .build();
        line1.append(&title_lbl);

        if item.is_draft {
            line1.append(
                &gtk::Label::builder()
                    .label("Draft")
                    .valign(gtk::Align::Center)
                    .css_classes(["chess-pill", "dim-label"])
                    .build(),
            );
        } else if item.source_game_id.is_some() {
            line1.append(
                &gtk::Label::builder()
                    .label("From game")
                    .valign(gtk::Align::Center)
                    .css_classes(["chess-chip"])
                    .build(),
            );
        }
        if item.has_notes {
            line1.append(
                &gtk::Label::builder()
                    .label("Notes")
                    .valign(gtk::Align::Center)
                    .css_classes(["chess-pill", "dim-label"])
                    .build(),
            );
        }
        if item.has_variations {
            line1.append(
                &gtk::Label::builder()
                    .label("Lines")
                    .valign(gtk::Align::Center)
                    .css_classes(["chess-pill", "dim-label"])
                    .build(),
            );
        }
        text_col.append(&line1);

        // Line 2: Move preview + metadata
        let line2 = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(10)
            .build();
        let preview_text = if item.preview.is_empty() {
            "Starting position".to_string()
        } else {
            item.preview.clone()
        };
        line2.append(
            &gtk::Label::builder()
                .label(&preview_text)
                .xalign(0.0)
                .hexpand(true)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .css_classes(["caption", "dim-label", "tabular-nums"])
                .build(),
        );
        let meta = format!(
            "{} · {}",
            plural(item.move_count, "move", "moves"),
            format_updated(item.updated, now)
        );
        line2.append(
            &gtk::Label::builder()
                .label(&meta)
                .xalign(1.0)
                .css_classes(["caption", "dim-label", "tabular-nums"])
                .build(),
        );
        text_col.append(&line2);

        let open_btn = gtk::Button::builder()
            .child(&text_col)
            .hexpand(true)
            .can_focus(false)
            .tooltip_text("Open study in Study board")
            .css_classes(["flat"])
            .build();
        {
            let id = item.id;
            let cb = Rc::clone(&self.on_action);
            open_btn.connect_clicked(move |_| cb(StudiesAction::OpenStudy(id)));
        }
        outer.append(&open_btn);

        // Action icons on right: Rename, Duplicate, Delete
        let actions = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(2)
            .valign(gtk::Align::Center)
            .build();

        let rename_btn = gtk::Button::builder()
            .icon_name("document-edit-symbolic")
            .tooltip_text(if item.is_draft {
                "Rename draft into a saved study"
            } else {
                "Rename study"
            })
            .can_focus(false)
            .css_classes(["flat"])
            .build();
        {
            let id = item.id;
            let current_title = item.title.clone();
            let cb = Rc::clone(&self.on_action);
            rename_btn.connect_clicked(move |_| {
                cb(StudiesAction::RenameStudy {
                    id,
                    current_title: current_title.clone(),
                });
            });
        }
        actions.append(&rename_btn);

        let dup_btn = gtk::Button::builder()
            .icon_name("edit-copy-symbolic")
            .tooltip_text("Duplicate study")
            .can_focus(false)
            .css_classes(["flat"])
            .build();
        {
            let id = item.id;
            let cb = Rc::clone(&self.on_action);
            dup_btn.connect_clicked(move |_| cb(StudiesAction::DuplicateStudy(id)));
        }
        actions.append(&dup_btn);

        let del_btn = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text("Delete study (never deletes played games)")
            .can_focus(false)
            .css_classes(["flat", "destructive-action"])
            .build();
        {
            let id = item.id;
            let cb = Rc::clone(&self.on_action);
            del_btn.connect_clicked(move |_| cb(StudiesAction::DeleteStudy(id)));
        }
        actions.append(&del_btn);

        outer.append(&actions);
        outer
    }

    fn empty_studies_card(&self) -> gtk::Box {
        let box_ = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .halign(gtk::Align::Center)
            .margin_top(48)
            .margin_bottom(48)
            .build();
        box_.append(
            &gtk::Label::builder()
                .label("No studies yet")
                .css_classes(["title-4"])
                .build(),
        );
        box_.append(
            &gtk::Label::builder()
                .label(
                    "Explore on a blank board to auto-save a draft, or click Save as Study on any played game to fork an unlocked copy.",
                )
                .wrap(true)
                .wrap_mode(gtk::pango::WrapMode::WordChar)
                .max_width_chars(54)
                .justify(gtk::Justification::Center)
                .css_classes(["dim-label"])
                .build(),
        );
        let btn = gtk::Button::builder()
            .label("Start a new study")
            .halign(gtk::Align::Center)
            .margin_top(4)
            .css_classes(["suggested-action"])
            .build();
        let cb = Rc::clone(&self.on_action);
        btn.connect_clicked(move |_| cb(StudiesAction::NewStudy));
        box_.append(&btn);
        box_
    }

    fn empty_filter_card(&self) -> gtk::Box {
        let box_ = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .halign(gtk::Align::Center)
            .margin_top(42)
            .margin_bottom(42)
            .build();
        box_.append(
            &gtk::Label::builder()
                .label("No matching studies")
                .css_classes(["title-4"])
                .build(),
        );
        box_.append(
            &gtk::Label::builder()
                .label("Adjust or clear your filter and search query.")
                .css_classes(["dim-label", "caption"])
                .build(),
        );
        let btn = gtk::Button::builder()
            .label("Clear filters")
            .halign(gtk::Align::Center)
            .margin_top(4)
            .build();
        let cb = Rc::clone(&self.on_action);
        btn.connect_clicked(move |_| cb(StudiesAction::ClearFilters));
        box_.append(&btn);
        box_
    }
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn format_updated(ts: i64, now: i64) -> String {
    if ts <= 0 {
        return "—".into();
    }
    let delta = now.saturating_sub(ts);
    if delta < 60 {
        "Just now".into()
    } else if delta < 3_600 {
        format!("{}m ago", delta / 60)
    } else if delta < 86_400 {
        format!("{}h ago", delta / 3_600)
    } else if delta < 172_800 {
        "Yesterday".into()
    } else {
        format_unix_date(ts)
    }
}

fn plural(n: usize, singular: &str, plural: &str) -> String {
    if n == 1 {
        format!("1 {singular}")
    } else {
        format!("{n} {plural}")
    }
}

fn clear_box(container: &gtk::Box) {
    while let Some(child) = container.first_child() {
        container.remove(&child);
    }
}
