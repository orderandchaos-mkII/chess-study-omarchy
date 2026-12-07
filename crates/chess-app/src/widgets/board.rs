//! Custom HiDPI chessboard widget rendered onto a `gtk::DrawingArea` with
//! `resvg`-cached SVG pieces, optional JPEG wood grain, click-to-move, pointer
//! drag-and-drop, right-click arrows/highlights, single-Tab-stop roving
//! keyboard focus, and a `gtk::Popover` promotion picker.

use crate::{assets::AssetCache, widgets::eval_bar};
use chess_core::chess::LegalMove;
use chess_state::{
    CoordMode, PieceSet,
    board::{
        AnnotationColor, Arrow, BoardAction, BoardGeometry, BoardInteraction, DragState, Highlight,
        Orientation, Piece, PieceColor, PieceRole, Square, king_square, parse_fen_pieces,
    },
    eval::EvalScore,
};
use chess_theme::{BoardPreset, OmarchyPalette};
use gtk4::{self as gtk, cairo, gdk, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    f64::consts::TAU,
    rc::Rc,
};

type MoveCallback = Rc<RefCell<Option<Rc<dyn Fn(String)>>>>;
type StageWidthCallback = Rc<RefCell<Option<Rc<dyn Fn(i32)>>>>;
type AnnotationsCallback = Rc<RefCell<Option<Rc<dyn Fn(Vec<Highlight>, Vec<Arrow>)>>>>;

const EVAL_BAR_WIDTH: f64 = 28.0;
const EVAL_BAR_GAP: f64 = 10.0;

#[derive(Clone, Copy)]
struct RightPreview {
    from: Square,
    to: Square,
    color: AnnotationColor,
}

fn resolve_annotation_color(base: AnnotationColor, mods: gdk::ModifierType) -> AnnotationColor {
    if mods.contains(gdk::ModifierType::ALT_MASK) {
        AnnotationColor::Blue
    } else if mods.contains(gdk::ModifierType::CONTROL_MASK) {
        AnnotationColor::Yellow
    } else if mods.contains(gdk::ModifierType::SHIFT_MASK) {
        if base == AnnotationColor::Red {
            AnnotationColor::Green
        } else {
            AnnotationColor::Red
        }
    } else {
        base
    }
}

#[derive(Clone)]
pub struct BoardRenderModel {
    pub fen: String,
    pub turn: String,
    pub in_check: bool,
    pub legal_moves: Vec<LegalMove>,
    pub orientation: Orientation,
    pub interaction: BoardInteraction,
    pub palette: OmarchyPalette,
    pub preset: BoardPreset,
    pub piece_set: PieceSet,
    pub wood_grain: f64,
    pub coords: CoordMode,
    /// Optional single engine best-move hint arrow `(from, to)`.
    pub engine_arrow: Option<(Square, Square)>,
    /// Show the monochrome vertical evaluation bar hugged beside the board.
    pub show_eval_bar: bool,
    /// Evaluation score rendered in the vertical eval bar.
    pub eval_score: Option<EvalScore>,
    /// When `true`, blocks user piece moves (e.g. while Stockfish is thinking in Play mode).
    pub input_locked: bool,
    /// Active brush color for square highlights and arrows.
    pub annotation_color: AnnotationColor,
    /// When `true`, left-click/drag also toggles highlights and arrows (trackpad-friendly).
    pub draw_mode: bool,
    /// Transient preview arrow while holding right-drag (or left-drag in `draw_mode`).
    right_preview: Option<RightPreview>,
}

impl BoardRenderModel {
    #[allow(clippy::too_many_arguments)]
    pub fn with_defaults(
        fen: String,
        turn: String,
        in_check: bool,
        legal_moves: Vec<LegalMove>,
        orientation: Orientation,
        interaction: BoardInteraction,
        palette: OmarchyPalette,
        preset: BoardPreset,
        piece_set: PieceSet,
        wood_grain: f64,
        coords: CoordMode,
        show_eval_bar: bool,
    ) -> Self {
        Self {
            fen,
            turn,
            in_check,
            legal_moves,
            orientation,
            interaction,
            palette,
            preset,
            piece_set,
            wood_grain,
            coords,
            engine_arrow: None,
            show_eval_bar,
            eval_score: None,
            input_locked: false,
            annotation_color: AnnotationColor::Green,
            draw_mode: false,
            right_preview: None,
        }
    }
}

pub struct BoardWidget {
    area: gtk::DrawingArea,
    model: Rc<RefCell<BoardRenderModel>>,
    promo_popover: gtk::Popover,
    cursor_name: Rc<Cell<Option<&'static str>>>,
    on_move: MoveCallback,
    on_stage_width: StageWidthCallback,
    on_annotations: AnnotationsCallback,
    last_stage_width: Rc<Cell<i32>>,
}

fn set_cursor_cached(
    area: &gtk::DrawingArea,
    slot: &Cell<Option<&'static str>>,
    next: Option<&'static str>,
) {
    if slot.get() != next {
        slot.set(next);
        area.set_cursor_from_name(next);
    }
}

fn unfocus_editable_in_window(area: &gtk::DrawingArea) {
    if let Some(win) = area.root().and_then(|r| r.downcast::<gtk::Window>().ok())
        && let Some(focused) = gtk::prelude::GtkWindowExt::focus(&win)
        && (focused.is::<gtk::Editable>() || focused.is::<gtk::TextView>())
    {
        gtk::prelude::GtkWindowExt::set_focus(&win, gtk::Widget::NONE);
    }
}

impl BoardWidget {
    pub fn new(initial: BoardRenderModel, assets: Rc<RefCell<AssetCache>>) -> Self {
        let area = gtk::DrawingArea::builder()
            .hexpand(true)
            .vexpand(true)
            .focusable(true)
            .content_width(140)
            .content_height(140)
            .build();

        let model = Rc::new(RefCell::new(initial));
        let on_move: MoveCallback = Rc::new(RefCell::new(None));
        let on_stage_width: StageWidthCallback = Rc::new(RefCell::new(None));
        let on_annotations: AnnotationsCallback = Rc::new(RefCell::new(None));
        let last_stage_width: Rc<Cell<i32>> = Rc::new(Cell::new(-1));
        let cursor_name: Rc<Cell<Option<&'static str>>> = Rc::new(Cell::new(None));

        let promo_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Horizontal)
            .spacing(4)
            .margin_start(4)
            .margin_end(4)
            .margin_top(4)
            .margin_bottom(4)
            .build();
        let promo_popover = gtk::Popover::builder()
            .has_arrow(true)
            .autohide(true)
            .child(&promo_box)
            .build();
        promo_popover.set_parent(&area);

        {
            let promo_popover = promo_popover.clone();
            area.connect_destroy(move |_| {
                promo_popover.unparent();
            });
        }
        {
            let promo_popover = promo_popover.clone();
            let model = Rc::clone(&model);
            let on_stage_width = Rc::clone(&on_stage_width);
            let last_stage_width = Rc::clone(&last_stage_width);
            area.connect_resize(move |_, w, h| {
                if promo_popover.is_visible() {
                    promo_popover.present();
                }
                let m = model.borrow();
                let sw = stage_total_width(f64::from(w), f64::from(h), m.coords, m.show_eval_bar);
                drop(m);
                if sw > 0 && last_stage_width.get() != sw {
                    last_stage_width.set(sw);
                    if let Some(cb) = on_stage_width.borrow().as_ref().cloned() {
                        glib::idle_add_local_once(move || cb(sw));
                    }
                }
            });
        }
        {
            let model = Rc::clone(&model);
            let area = area.clone();
            promo_popover.connect_closed(move |_| {
                if let Ok(mut m) = model.try_borrow_mut()
                    && m.interaction.pending_promotion.take().is_some()
                {
                    m.interaction.selected = None;
                    area.queue_draw();
                }
            });
        }

        // Drawing callback
        {
            let model = Rc::clone(&model);
            let assets = Rc::clone(&assets);
            area.set_draw_func(move |widget, cr, width, height| {
                let m = model.borrow();
                let scale = widget.scale_factor().max(1) as f64;
                let mut cache = assets.borrow_mut();
                draw_board(
                    cr,
                    f64::from(width),
                    f64::from(height),
                    scale,
                    &m,
                    &mut cache,
                );
            });
        }

        // Helper to trigger move or promotion popover
        let dispatch_action = {
            let area = area.clone();
            let model = Rc::clone(&model);
            let assets = Rc::clone(&assets);
            let promo_popover = promo_popover.clone();
            let promo_box = promo_box.clone();
            let on_move = Rc::clone(&on_move);
            Rc::new(move |action: BoardAction| match action {
                BoardAction::None => {
                    area.queue_draw();
                }
                BoardAction::PlayMove(uci) => {
                    area.queue_draw();
                    let cb = on_move.borrow().as_ref().cloned();
                    if let Some(cb) = cb {
                        cb(uci);
                    }
                }
                BoardAction::PromptPromotion { to, .. } => {
                    area.queue_draw();
                    open_promotion_popover(
                        &area,
                        &model,
                        &assets,
                        &promo_popover,
                        &promo_box,
                        &on_move,
                        to,
                    );
                }
            })
        };

        // Left-button click & drag-and-drop
        let left_drag = gtk::GestureDrag::builder().button(1).build();
        let drag_origin = Rc::new(RefCell::new((0.0f64, 0.0f64)));
        {
            let area = area.clone();
            let model = Rc::clone(&model);
            let drag_origin = Rc::clone(&drag_origin);
            let cursor_name = Rc::clone(&cursor_name);
            let promo_popover = promo_popover.clone();
            left_drag.connect_drag_begin(move |_, x, y| {
                unfocus_editable_in_window(&area);
                promo_popover.popdown();
                *drag_origin.borrow_mut() = (x, y);
                let mut m = model.borrow_mut();
                let geo = board_geometry(
                    f64::from(area.width()),
                    f64::from(area.height()),
                    m.coords,
                    m.show_eval_bar,
                );
                let Some(sq) = geo.point_to_square(x, y, m.orientation) else {
                    m.interaction.selected = None;
                    m.interaction.dragging = None;
                    if !m.interaction.preserve_annotations {
                        m.interaction.highlights.clear();
                        m.interaction.arrows.clear();
                    }
                    area.queue_draw();
                    return;
                };
                if m.draw_mode {
                    m.interaction.selected = None;
                    m.interaction.dragging = None;
                    m.interaction.right_drag_start = Some(sq);
                    m.right_preview = None;
                    set_cursor_cached(&area, &cursor_name, Some("crosshair"));
                    area.queue_draw();
                    return;
                }
                if m.input_locked {
                    if !m.interaction.preserve_annotations {
                        m.interaction.highlights.clear();
                        m.interaction.arrows.clear();
                    }
                    area.queue_draw();
                    return;
                }
                let pieces = parse_fen_pieces(&m.fen);
                let has_moves = !m
                    .interaction
                    .legal_targets_from(sq, &m.legal_moves)
                    .is_empty();
                if let Some(piece) = pieces[sq.index()]
                    && has_moves
                {
                    m.interaction.dragging = Some(DragState {
                        from: sq,
                        piece,
                        pointer_x: x,
                        pointer_y: y,
                        hover: Some(sq),
                        moved: false,
                    });
                    m.interaction.cursor = sq;
                    set_cursor_cached(&area, &cursor_name, Some("grabbing"));
                    area.queue_draw();
                }
            });
        }
        {
            let area = area.clone();
            let model = Rc::clone(&model);
            let drag_origin = Rc::clone(&drag_origin);
            left_drag.connect_drag_update(move |gesture, dx, dy| {
                let (sx, sy) = *drag_origin.borrow();
                let px = sx + dx;
                let py = sy + dy;
                let mods = gesture.current_event_state();
                let mut m = model.borrow_mut();
                let geo = board_geometry(
                    f64::from(area.width()),
                    f64::from(area.height()),
                    m.coords,
                    m.show_eval_bar,
                );
                let hover = geo.point_to_square(px, py, m.orientation);
                if m.draw_mode {
                    let color = resolve_annotation_color(m.annotation_color, mods);
                    let next = m
                        .interaction
                        .right_drag_start
                        .and_then(|from| hover.filter(|&to| to != from).map(|to| (from, to)))
                        .map(|(from, to)| RightPreview { from, to, color });
                    let changed = match (m.right_preview, next) {
                        (None, None) => false,
                        (Some(a), Some(b)) => {
                            a.from != b.from || a.to != b.to || a.color != b.color
                        }
                        _ => true,
                    };
                    if changed {
                        m.right_preview = next;
                        area.queue_draw();
                    }
                    return;
                }
                let inter = &mut m.interaction;
                if let Some(ref mut drag) = inter.dragging {
                    if dx.hypot(dy) > 4.0 {
                        drag.moved = true;
                        inter.selected = Some(drag.from);
                    }
                    drag.pointer_x = px;
                    drag.pointer_y = py;
                    drag.hover = hover;
                    area.queue_draw();
                }
            });
        }
        {
            let area = area.clone();
            let model = Rc::clone(&model);
            let drag_origin = Rc::clone(&drag_origin);
            let cursor_name = Rc::clone(&cursor_name);
            let dispatch = Rc::clone(&dispatch_action);
            let on_ann = Rc::clone(&on_annotations);
            left_drag.connect_drag_end(move |gesture, dx, dy| {
                let (sx, sy) = *drag_origin.borrow();
                let end_x = sx + dx;
                let end_y = sy + dy;
                let mods = gesture.current_event_state();
                let (action, next_cursor, ann_update) = {
                    let mut m = model.borrow_mut();
                    let geo = board_geometry(
                        f64::from(area.width()),
                        f64::from(area.height()),
                        m.coords,
                        m.show_eval_bar,
                    );
                    let target = geo.point_to_square(end_x, end_y, m.orientation);
                    if m.draw_mode {
                        m.right_preview = None;
                        let color = resolve_annotation_color(m.annotation_color, mods);
                        let changed = if let Some(end) = target {
                            m.interaction.finish_right_drag(end, color)
                        } else {
                            m.interaction.right_drag_start = None;
                            false
                        };
                        let upd = changed.then(|| {
                            (
                                m.interaction.highlights.clone(),
                                m.interaction.arrows.clone(),
                            )
                        });
                        (BoardAction::None, target.map(|_| "crosshair"), upd)
                    } else {
                        let action = if m.input_locked {
                            m.interaction.dragging = None;
                            m.interaction.selected = None;
                            BoardAction::None
                        } else {
                            let legal = m.legal_moves.clone();
                            if m.interaction.dragging.is_some() {
                                m.interaction.finish_drag(target, &legal)
                            } else if let Some(sq) = target {
                                m.interaction.select_or_move(sq, &legal)
                            } else {
                                m.interaction.selected = None;
                                if !m.interaction.preserve_annotations {
                                    m.interaction.highlights.clear();
                                    m.interaction.arrows.clear();
                                }
                                BoardAction::None
                            }
                        };
                        let hovering_movable = !m.input_locked
                            && target.is_some_and(|sq| {
                                !m.interaction
                                    .legal_targets_from(sq, &m.legal_moves)
                                    .is_empty()
                            });
                        (action, hovering_movable.then_some("grab"), None)
                    }
                };
                set_cursor_cached(&area, &cursor_name, next_cursor);
                if let Some((hls, arrs)) = ann_update {
                    area.queue_draw();
                    if let Some(cb) = on_ann.borrow().as_ref().cloned() {
                        cb(hls, arrs);
                    }
                } else {
                    dispatch(action);
                }
            });
        }
        {
            let area = area.clone();
            let model = Rc::clone(&model);
            let cursor_name = Rc::clone(&cursor_name);
            left_drag.connect_cancel(move |_, _| {
                set_cursor_cached(&area, &cursor_name, None);
                if model.borrow_mut().interaction.cancel_left_drag() {
                    area.queue_draw();
                }
            });
        }
        area.add_controller(left_drag);

        // Hover cursor feedback over movable pieces
        let motion_ctrl = gtk::EventControllerMotion::new();
        {
            let area = area.clone();
            let model = Rc::clone(&model);
            let cursor_name = Rc::clone(&cursor_name);
            motion_ctrl.connect_motion(move |_, x, y| {
                let m = model.borrow();
                if m.draw_mode {
                    let geo = board_geometry(
                        f64::from(area.width()),
                        f64::from(area.height()),
                        m.coords,
                        m.show_eval_bar,
                    );
                    let over_board = geo.point_to_square(x, y, m.orientation).is_some();
                    set_cursor_cached(&area, &cursor_name, over_board.then_some("crosshair"));
                    return;
                }
                if m.interaction.dragging.is_some() {
                    set_cursor_cached(&area, &cursor_name, Some("grabbing"));
                    return;
                }
                if m.input_locked {
                    set_cursor_cached(&area, &cursor_name, None);
                    return;
                }
                let geo = board_geometry(
                    f64::from(area.width()),
                    f64::from(area.height()),
                    m.coords,
                    m.show_eval_bar,
                );
                let movable = geo.point_to_square(x, y, m.orientation).is_some_and(|sq| {
                    !m.interaction
                        .legal_targets_from(sq, &m.legal_moves)
                        .is_empty()
                });
                set_cursor_cached(&area, &cursor_name, movable.then_some("grab"));
            });
        }
        {
            let area = area.clone();
            let cursor_name = Rc::clone(&cursor_name);
            motion_ctrl.connect_leave(move |_| {
                set_cursor_cached(&area, &cursor_name, None);
            });
        }
        area.add_controller(motion_ctrl);

        // Right-button square highlight & live arrow drawing
        let right_drag = gtk::GestureDrag::builder().button(3).build();
        let right_origin = Rc::new(RefCell::new((0.0f64, 0.0f64)));
        {
            let area = area.clone();
            let model = Rc::clone(&model);
            let right_origin = Rc::clone(&right_origin);
            right_drag.connect_drag_begin(move |_, x, y| {
                unfocus_editable_in_window(&area);
                *right_origin.borrow_mut() = (x, y);
                let mut m = model.borrow_mut();
                let geo = board_geometry(
                    f64::from(area.width()),
                    f64::from(area.height()),
                    m.coords,
                    m.show_eval_bar,
                );
                m.interaction.right_drag_start = geo.point_to_square(x, y, m.orientation);
                m.right_preview = None;
            });
        }
        {
            let area = area.clone();
            let model = Rc::clone(&model);
            let right_origin = Rc::clone(&right_origin);
            right_drag.connect_drag_update(move |gesture, dx, dy| {
                let (sx, sy) = *right_origin.borrow();
                let mods = gesture.current_event_state();
                let mut m = model.borrow_mut();
                let color = resolve_annotation_color(m.annotation_color, mods);
                let Some(from) = m.interaction.right_drag_start else {
                    return;
                };
                let geo = board_geometry(
                    f64::from(area.width()),
                    f64::from(area.height()),
                    m.coords,
                    m.show_eval_bar,
                );
                let next = geo
                    .point_to_square(sx + dx, sy + dy, m.orientation)
                    .filter(|&to| to != from)
                    .map(|to| RightPreview { from, to, color });
                let changed = match (m.right_preview, next) {
                    (None, None) => false,
                    (Some(a), Some(b)) => a.from != b.from || a.to != b.to || a.color != b.color,
                    _ => true,
                };
                if changed {
                    m.right_preview = next;
                    area.queue_draw();
                }
            });
        }
        {
            let area = area.clone();
            let model = Rc::clone(&model);
            let right_origin = Rc::clone(&right_origin);
            let on_ann = Rc::clone(&on_annotations);
            right_drag.connect_drag_end(move |gesture, dx, dy| {
                let (sx, sy) = *right_origin.borrow();
                let mods = gesture.current_event_state();
                let ann_update = {
                    let mut m = model.borrow_mut();
                    m.right_preview = None;
                    let color = resolve_annotation_color(m.annotation_color, mods);
                    let geo = board_geometry(
                        f64::from(area.width()),
                        f64::from(area.height()),
                        m.coords,
                        m.show_eval_bar,
                    );
                    let changed =
                        if let Some(end) = geo.point_to_square(sx + dx, sy + dy, m.orientation) {
                            m.interaction.finish_right_drag(end, color)
                        } else {
                            m.interaction.right_drag_start = None;
                            false
                        };
                    changed.then(|| {
                        (
                            m.interaction.highlights.clone(),
                            m.interaction.arrows.clone(),
                        )
                    })
                };
                area.queue_draw();
                if let Some((hls, arrs)) = ann_update
                    && let Some(cb) = on_ann.borrow().as_ref().cloned()
                {
                    cb(hls, arrs);
                }
            });
        }
        {
            let area = area.clone();
            let model = Rc::clone(&model);
            right_drag.connect_cancel(move |_, _| {
                let mut m = model.borrow_mut();
                let had_preview = m.right_preview.take().is_some();
                let had_drag = m.interaction.cancel_right_drag();
                if had_preview || had_drag {
                    area.queue_draw();
                }
            });
        }
        area.add_controller(right_drag);

        // Focus ring for single-Tab-stop roving keyboard cursor
        let focus_ctrl = gtk::EventControllerFocus::new();
        {
            let area = area.clone();
            let model = Rc::clone(&model);
            focus_ctrl.connect_enter(move |_| {
                model.borrow_mut().interaction.keyboard_focus = true;
                area.queue_draw();
            });
        }
        {
            let area = area.clone();
            let model = Rc::clone(&model);
            focus_ctrl.connect_leave(move |_| {
                model.borrow_mut().interaction.keyboard_focus = false;
                area.queue_draw();
            });
        }
        area.add_controller(focus_ctrl);

        // Keyboard roving focus (arrows + Space/Enter + Escape)
        let key_ctrl = gtk::EventControllerKey::new();
        {
            let area = area.clone();
            let model = Rc::clone(&model);
            let dispatch = Rc::clone(&dispatch_action);
            let promo_popover = promo_popover.clone();
            key_ctrl.connect_key_pressed(move |_, key, _, mods| {
                if mods.intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK) {
                    return glib::Propagation::Proceed;
                }
                let mut m = model.borrow_mut();
                let orient = m.orientation;
                match key {
                    gdk::Key::Left => {
                        m.interaction.move_cursor(-1, 0, orient);
                        area.queue_draw();
                        glib::Propagation::Stop
                    }
                    gdk::Key::Right => {
                        m.interaction.move_cursor(1, 0, orient);
                        area.queue_draw();
                        glib::Propagation::Stop
                    }
                    gdk::Key::Up => {
                        m.interaction.move_cursor(0, -1, orient);
                        area.queue_draw();
                        glib::Propagation::Stop
                    }
                    gdk::Key::Down => {
                        m.interaction.move_cursor(0, 1, orient);
                        area.queue_draw();
                        glib::Propagation::Stop
                    }
                    gdk::Key::space | gdk::Key::Return | gdk::Key::KP_Enter => {
                        if m.input_locked {
                            return glib::Propagation::Stop;
                        }
                        let sq = m.interaction.cursor;
                        let legal = m.legal_moves.clone();
                        let action = m.interaction.select_or_move(sq, &legal);
                        drop(m);
                        dispatch(action);
                        glib::Propagation::Stop
                    }
                    gdk::Key::Escape => {
                        let had_promo = m.interaction.pending_promotion.is_some();
                        m.right_preview = None;
                        let consumed = m.interaction.escape_layer();
                        drop(m);
                        if had_promo || promo_popover.is_visible() {
                            promo_popover.popdown();
                        }
                        area.queue_draw();
                        if consumed {
                            glib::Propagation::Stop
                        } else {
                            glib::Propagation::Proceed
                        }
                    }
                    _ => glib::Propagation::Proceed,
                }
            });
        }
        area.add_controller(key_ctrl);

        Self {
            area,
            model,
            promo_popover,
            cursor_name,
            on_move,
            on_stage_width,
            on_annotations,
            last_stage_width,
        }
    }

    pub fn widget(&self) -> &gtk::DrawingArea {
        &self.area
    }

    pub fn has_focus(&self) -> bool {
        self.area.has_focus()
    }

    pub fn connect_move<F>(&self, callback: F)
    where
        F: Fn(String) + 'static,
    {
        *self.on_move.borrow_mut() = Some(Rc::new(callback));
    }

    pub fn connect_annotations<F>(&self, callback: F)
    where
        F: Fn(Vec<Highlight>, Vec<Arrow>) + 'static,
    {
        *self.on_annotations.borrow_mut() = Some(Rc::new(callback));
    }

    /// Notifies the parent layout of the total pixel width of the centered
    /// `(eval bar + board)` stage so `adw::Clamp` aligns banners and nav bars
    /// flush with the board without EVER inflating the window's minimum width.
    pub fn connect_stage_width<F>(&self, callback: F)
    where
        F: Fn(i32) + 'static,
    {
        *self.on_stage_width.borrow_mut() = Some(Rc::new(callback));
    }

    /// Updates visual/model fields. When `reset_interaction` is `false` (e.g.
    /// background engine/explorer/theme ticks), active drags, selections,
    /// arrows, highlights, roving cursor, and any open promotion popover are
    /// preserved intact.
    pub fn update<F>(&self, reset_interaction: bool, f: F)
    where
        F: FnOnce(&mut BoardRenderModel),
    {
        let has_focus = self.area.has_focus();
        let (coords, show_eval) = {
            let mut m = self.model.borrow_mut();
            f(&mut m);
            m.interaction.keyboard_focus = has_focus;
            if reset_interaction {
                m.right_preview = None;
            }
            (m.coords, m.show_eval_bar)
        };
        let w = self.area.width();
        let h = self.area.height();
        if w > 0 && h > 0 {
            let sw = stage_total_width(f64::from(w), f64::from(h), coords, show_eval);
            if sw > 0 && self.last_stage_width.get() != sw {
                self.last_stage_width.set(sw);
                if let Some(cb) = self.on_stage_width.borrow().as_ref().cloned() {
                    cb(sw);
                }
            }
        }
        if reset_interaction {
            set_cursor_cached(&self.area, &self.cursor_name, None);
            if self.promo_popover.is_visible() {
                self.promo_popover.popdown();
            }
        }
        self.area.queue_draw();
    }

    pub fn escape_layer(&self) -> bool {
        let (consumed, had_promo) = {
            let mut m = self.model.borrow_mut();
            m.right_preview = None;
            let had_promo = m.interaction.pending_promotion.is_some();
            (m.interaction.escape_layer(), had_promo)
        };
        if had_promo || self.promo_popover.is_visible() {
            self.promo_popover.popdown();
        }
        if consumed {
            self.area.queue_draw();
        }
        consumed
    }
}

fn board_stage_layout(
    width: f64,
    height: f64,
    coords: CoordMode,
    show_eval_bar: bool,
) -> (Option<f64>, BoardGeometry) {
    let (pad_top, pad_right, pad_bottom, coord_left) = match coords {
        CoordMode::Outside => (2.0, 2.0, 18.0, 18.0),
        CoordMode::Inside | CoordMode::Off => (1.0, 1.0, 1.0, 0.0),
    };
    let pad_left = 1.0;
    let eval_gutter = if show_eval_bar {
        EVAL_BAR_WIDTH + EVAL_BAR_GAP
    } else {
        0.0
    };
    let left_chrome = eval_gutter + coord_left;
    let usable_w = (width - pad_left - pad_right - left_chrome).max(0.0);
    let usable_h = (height - pad_top - pad_bottom).max(0.0);
    let size = usable_w.min(usable_h).floor();
    let total_w = left_chrome + size;
    let stage_left = ((width - total_w) * 0.5).floor().max(pad_left);
    let origin_x = stage_left + left_chrome;
    let total_h = size + pad_bottom;
    let origin_y = ((height - total_h) * 0.5).floor().max(pad_top);
    let eval_x = show_eval_bar.then_some(stage_left);
    (
        eval_x,
        BoardGeometry {
            origin_x,
            origin_y,
            size,
            square_size: size / 8.0,
        },
    )
}

fn board_geometry(
    width: f64,
    height: f64,
    coords: CoordMode,
    show_eval_bar: bool,
) -> BoardGeometry {
    board_stage_layout(width, height, coords, show_eval_bar).1
}

fn stage_total_width(width: f64, height: f64, coords: CoordMode, show_eval_bar: bool) -> i32 {
    let (eval_x, geo) = board_stage_layout(width, height, coords, show_eval_bar);
    if geo.size < 16.0 {
        return 0;
    }
    let coord_left = if coords == CoordMode::Outside {
        18.0
    } else {
        0.0
    };
    let left = eval_x.unwrap_or(geo.origin_x - coord_left);
    ((geo.origin_x + geo.size) - left).round().max(240.0) as i32
}

fn open_promotion_popover(
    area: &gtk::DrawingArea,
    model: &Rc<RefCell<BoardRenderModel>>,
    assets: &Rc<RefCell<AssetCache>>,
    popover: &gtk::Popover,
    promo_box: &gtk::Box,
    on_move: &MoveCallback,
    target: Square,
) {
    while let Some(child) = promo_box.first_child() {
        promo_box.remove(&child);
    }
    let (rect, color, piece_set) = {
        let m = model.borrow();
        let geo = board_geometry(
            f64::from(area.width()),
            f64::from(area.height()),
            m.coords,
            m.show_eval_bar,
        );
        let (x, y, s) = geo.square_rect(target, m.orientation);
        (
            gdk::Rectangle::new(x as i32, y as i32, s.max(1.0) as i32, s.max(1.0) as i32),
            if m.turn == "black" {
                PieceColor::Black
            } else {
                PieceColor::White
            },
            m.piece_set,
        )
    };
    let choices = [
        (
            PieceRole::Queen,
            if color == PieceColor::White {
                "♕"
            } else {
                "♛"
            },
            "Promote to Queen",
        ),
        (
            PieceRole::Rook,
            if color == PieceColor::White {
                "♖"
            } else {
                "♜"
            },
            "Promote to Rook",
        ),
        (
            PieceRole::Bishop,
            if color == PieceColor::White {
                "♗"
            } else {
                "♝"
            },
            "Promote to Bishop",
        ),
        (
            PieceRole::Knight,
            if color == PieceColor::White {
                "♘"
            } else {
                "♞"
            },
            "Promote to Knight",
        ),
    ];

    let scale = area.scale_factor().max(1) as u32;
    let icon_px = 42 * scale;
    for (role, fallback_glyph, tooltip) in choices {
        let piece = Piece { color, role };
        let tex = assets.borrow_mut().piece_texture(piece_set, piece, icon_px);
        let btn = if let Some(texture) = tex {
            let pic = gtk::Picture::for_paintable(&texture);
            pic.set_size_request(42, 42);
            pic.set_can_shrink(true);
            gtk::Button::builder()
                .child(&pic)
                .tooltip_text(tooltip)
                .css_classes(["flat", "chess-promo-btn"])
                .build()
        } else {
            gtk::Button::builder()
                .label(fallback_glyph)
                .tooltip_text(tooltip)
                .css_classes(["flat", "title-2", "chess-promo-btn"])
                .build()
        };
        let model = Rc::clone(model);
        let popover = popover.clone();
        let on_move = Rc::clone(on_move);
        let area = area.clone();
        btn.connect_clicked(move |_| {
            let chosen = model.borrow_mut().interaction.choose_promotion(role);
            popover.popdown();
            area.queue_draw();
            let cb = on_move.borrow().as_ref().cloned();
            if let (Some(uci), Some(cb)) = (chosen, cb) {
                cb(uci);
            }
        });
        promo_box.append(&btn);
    }

    popover.set_pointing_to(Some(&rect));
    popover.popup();
}

fn draw_board(
    cr: &cairo::Context,
    width: f64,
    height: f64,
    scale: f64,
    m: &BoardRenderModel,
    assets: &mut AssetCache,
) {
    let (eval_x, geo) = board_stage_layout(width, height, m.coords, m.show_eval_bar);
    if geo.size < 16.0 {
        return;
    }
    if let Some(ex) = eval_x {
        eval_bar::draw_eval_bar(
            cr,
            ex,
            geo.origin_y,
            EVAL_BAR_WIDTH,
            geo.size,
            m.eval_score,
            m.orientation,
            &m.palette,
        );
    }
    let colors = m.preset.colors(&m.palette);
    let sq_size = geo.square_size;
    let pieces = parse_fen_pieces(&m.fen);

    // 1. Subtle rounded clip around the board surface
    let radius = 4.0_f64.min(geo.square_size * 0.14);
    let _ = cr.save();
    rounded_board_rect(cr, geo.origin_x, geo.origin_y, geo.size, geo.size, radius);
    cr.clip();

    // Squares
    for idx in 0..64 {
        let sq = Square::from_index(idx).expect("valid index");
        let (x, y, s) = geo.square_rect(sq, m.orientation);
        let base = if sq.is_light() {
            colors.light_square
        } else {
            colors.dark_square
        };
        let (r, g, b) = base.to_floats();
        cr.set_source_rgb(r, g, b);
        cr.rectangle(x, y, s + 0.35, s + 0.35);
        let _ = cr.fill();
    }

    // 2. Optional subtle wood-grain overlay on textured presets
    if m.wood_grain > 0.01
        && let Some(tex) = assets.board_texture(m.preset)
    {
        let tw = f64::from(tex.width()).max(1.0);
        let th = f64::from(tex.height()).max(1.0);
        let _ = cr.save();
        cr.rectangle(geo.origin_x, geo.origin_y, geo.size, geo.size);
        cr.clip();
        cr.translate(geo.origin_x, geo.origin_y);
        cr.scale(geo.size / tw, geo.size / th);
        let _ = cr.set_source_surface(tex, 0.0, 0.0);
        let _ = cr.paint_with_alpha((m.wood_grain * 0.24).clamp(0.0, 0.30));
        let _ = cr.restore();
    }

    // 3. Last move, selection, check, and right-click square highlights
    if let Some((from, to)) = m.interaction.last_move {
        let (r, g, b) = colors.last_move.to_floats();
        cr.set_source_rgba(r, g, b, 0.30);
        for sq in [from, to] {
            let (x, y, s) = geo.square_rect(sq, m.orientation);
            cr.rectangle(x, y, s, s);
            let _ = cr.fill();
        }
    }
    if let Some(sel) = m.interaction.selected {
        let (r, g, b) = colors.selected.to_floats();
        let (x, y, s) = geo.square_rect(sel, m.orientation);
        cr.set_source_rgba(r, g, b, 0.38);
        cr.rectangle(x, y, s, s);
        let _ = cr.fill();
    }
    for &hl in &m.interaction.highlights {
        let (r, g, b) = hl.color.rgb();
        let (x, y, s) = geo.square_rect(hl.square, m.orientation);
        cr.set_source_rgba(r, g, b, 0.44);
        cr.rectangle(x, y, s, s);
        let _ = cr.fill();
    }
    if m.in_check {
        let turn_color = if m.turn == "black" {
            PieceColor::Black
        } else {
            PieceColor::White
        };
        if let Some(ksq) = king_square(&pieces, turn_color) {
            let (x, y, s) = geo.square_rect(ksq, m.orientation);
            let cx = x + s * 0.5;
            let cy = y + s * 0.5;
            let (r, g, b) = colors.check.to_floats();
            let pat = cairo::RadialGradient::new(cx, cy, s * 0.08, cx, cy, s * 0.58);
            pat.add_color_stop_rgba(0.0, r, g, b, 0.80);
            pat.add_color_stop_rgba(0.7, r, g, b, 0.35);
            pat.add_color_stop_rgba(1.0, r, g, b, 0.0);
            let _ = cr.set_source(&pat);
            cr.rectangle(x, y, s, s);
            let _ = cr.fill();
        }
    }

    // 4. Legal move targets for active selection + drag hover ring
    if let Some(sel) = m.interaction.selected {
        let targets = m.interaction.legal_targets_from(sel, &m.legal_moves);
        let drag_hover = m
            .interaction
            .dragging
            .filter(|d| d.moved)
            .and_then(|d| d.hover);
        let (r, g, b) = colors.selected.to_floats();
        for target in targets {
            let (x, y, s) = geo.square_rect(target, m.orientation);
            if drag_hover == Some(target) {
                cr.set_source_rgba(r, g, b, 0.34);
                cr.rectangle(x, y, s, s);
                let _ = cr.fill();
                let inset = (s * 0.04).max(2.0);
                cr.set_source_rgba(r, g, b, 0.85);
                cr.set_line_width(inset * 1.3);
                cr.rectangle(
                    x + inset,
                    y + inset,
                    (s - inset * 2.0).max(1.0),
                    (s - inset * 2.0).max(1.0),
                );
                let _ = cr.stroke();
                continue;
            }
            let cx = x + s * 0.5;
            let cy = y + s * 0.5;
            if pieces[target.index()].is_some() {
                cr.set_source_rgba(r, g, b, 0.55);
                cr.set_line_width((s * 0.085).max(2.5));
                cr.arc(cx, cy, s * 0.44, 0.0, TAU);
                let _ = cr.stroke();
            } else {
                cr.set_source_rgba(r, g, b, 0.48);
                cr.arc(cx, cy, s * 0.16, 0.0, TAU);
                let _ = cr.fill();
            }
        }
    }

    // 5. Inside coordinates (drawn inside board clip)
    if m.coords == CoordMode::Inside {
        draw_coordinates(cr, geo, m.orientation, m.coords, colors, &m.palette);
    }

    // 6. Pieces (render a subtle ghost on the origin square while dragging)
    let dragged_from = m.interaction.dragging.filter(|d| d.moved).map(|d| d.from);
    let phys_px = (sq_size * scale).round().max(16.0) as u32;

    for (idx, slot) in pieces.iter().enumerate() {
        let Some(piece) = *slot else {
            continue;
        };
        let sq = Square::from_index(idx).expect("valid index");
        let (x, y, s) = geo.square_rect(sq, m.orientation);
        let alpha = if dragged_from == Some(sq) { 0.26 } else { 1.0 };
        draw_piece(cr, assets, m.piece_set, piece, x, y, s, phys_px, alpha);
    }

    // 7. Engine best-move hint arrow, user board arrows, and live drag preview
    if let Some((from, to)) = m.engine_arrow {
        draw_arrow_rgb(
            cr,
            geo,
            m.orientation,
            from,
            to,
            colors.arrow_primary.to_floats(),
            0.52,
        );
    }
    for arrow in &m.interaction.arrows {
        draw_arrow_rgb(
            cr,
            geo,
            m.orientation,
            arrow.from,
            arrow.to,
            arrow.color.rgb(),
            0.78,
        );
    }
    if let Some(prev) = m.right_preview {
        draw_arrow_rgb(
            cr,
            geo,
            m.orientation,
            prev.from,
            prev.to,
            prev.color.rgb(),
            0.46,
        );
    }

    // 9. Crisp roving keyboard focus indicator
    if m.interaction.keyboard_focus {
        let (x, y, s) = geo.square_rect(m.interaction.cursor, m.orientation);
        let (r, g, b) = m.palette.accent.to_floats();
        let inset = 2.5;
        cr.set_source_rgba(r, g, b, 0.95);
        cr.set_line_width(3.0);
        cr.rectangle(
            x + inset,
            y + inset,
            (s - inset * 2.0).max(1.0),
            (s - inset * 2.0).max(1.0),
        );
        let _ = cr.stroke();
    }

    // Release rounded board clip before drawing outside coordinates, frame, and lifted dragged piece
    let _ = cr.restore();

    if m.coords == CoordMode::Outside {
        draw_coordinates(cr, geo, m.orientation, m.coords, colors, &m.palette);
    }

    // 10. Subtle hairline outer frame
    let (fr, fg, fb) = m.palette.foreground.to_floats();
    cr.set_source_rgba(fr, fg, fb, 0.22);
    cr.set_line_width(1.0);
    rounded_board_rect(
        cr,
        geo.origin_x + 0.5,
        geo.origin_y + 0.5,
        geo.size - 1.0,
        geo.size - 1.0,
        radius,
    );
    let _ = cr.stroke();

    // 8. Slightly lifted floating dragged piece under cursor (allowed to cross board edge)
    if let Some(drag) = m.interaction.dragging.filter(|d| d.moved) {
        let lift = sq_size * 1.12;
        let lift_px = (lift * scale).round().max(16.0) as u32;
        let x = drag.pointer_x - lift * 0.5;
        let y = drag.pointer_y - lift * 0.5;
        draw_piece(
            cr,
            assets,
            m.piece_set,
            drag.piece,
            x,
            y,
            lift,
            lift_px,
            0.97,
        );
    }
}

fn rounded_board_rect(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let pi = std::f64::consts::PI;
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -pi * 0.5, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, pi * 0.5);
    cr.arc(x + r, y + h - r, r, pi * 0.5, pi);
    cr.arc(x + r, y + r, r, pi, pi * 1.5);
    cr.close_path();
}

#[allow(clippy::too_many_arguments)]
fn draw_piece(
    cr: &cairo::Context,
    assets: &mut AssetCache,
    set: PieceSet,
    piece: Piece,
    x: f64,
    y: f64,
    sq_size: f64,
    phys_px: u32,
    alpha: f64,
) {
    if let Some(surface) = assets.piece_surface(set, piece, phys_px) {
        let sw = f64::from(surface.width()).max(1.0);
        let sh = f64::from(surface.height()).max(1.0);
        let _ = cr.save();
        cr.translate(x, y);
        cr.scale(sq_size / sw, sq_size / sh);
        let _ = cr.set_source_surface(surface, 0.0, 0.0);
        if (alpha - 1.0).abs() < 1e-3 {
            let _ = cr.paint();
        } else {
            let _ = cr.paint_with_alpha(alpha);
        }
        let _ = cr.restore();
        return;
    }

    // Fallback Unicode piece glyph when assets directory is unavailable.
    let glyph = match (piece.color, piece.role) {
        (PieceColor::White, PieceRole::King) => "♔",
        (PieceColor::White, PieceRole::Queen) => "♕",
        (PieceColor::White, PieceRole::Rook) => "♖",
        (PieceColor::White, PieceRole::Bishop) => "♗",
        (PieceColor::White, PieceRole::Knight) => "♘",
        (PieceColor::White, PieceRole::Pawn) => "♙",
        (PieceColor::Black, PieceRole::King) => "♚",
        (PieceColor::Black, PieceRole::Queen) => "♛",
        (PieceColor::Black, PieceRole::Rook) => "♜",
        (PieceColor::Black, PieceRole::Bishop) => "♝",
        (PieceColor::Black, PieceRole::Knight) => "♞",
        (PieceColor::Black, PieceRole::Pawn) => "♟",
    };
    cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
    cr.set_font_size(sq_size * 0.78);
    if let Ok(ext) = cr.text_extents(glyph) {
        let tx = x + (sq_size - ext.width()) * 0.5 - ext.x_bearing();
        let ty = y + (sq_size - ext.height()) * 0.5 - ext.y_bearing();
        if piece.color == PieceColor::White {
            cr.set_source_rgba(0.98, 0.98, 0.98, alpha);
        } else {
            cr.set_source_rgba(0.10, 0.10, 0.12, alpha);
        }
        cr.move_to(tx, ty);
        let _ = cr.show_text(glyph);
    }
}

fn draw_coordinates(
    cr: &cairo::Context,
    geo: BoardGeometry,
    orientation: Orientation,
    mode: CoordMode,
    colors: chess_theme::BoardColors,
    palette: &OmarchyPalette,
) {
    if mode == CoordMode::Off {
        return;
    }
    let font_size = (geo.square_size * 0.19).clamp(9.0, 14.0);
    cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
    cr.set_font_size(font_size);

    match mode {
        CoordMode::Inside => {
            for col in 0..8u8 {
                let Some(sq) = orientation.grid_to_square(col, 7) else {
                    continue;
                };
                let (x, y, s) = geo.square_rect(sq, orientation);
                let col_rgb = if sq.is_light() {
                    colors.coord_on_light
                } else {
                    colors.coord_on_dark
                };
                let (r, g, b) = col_rgb.to_floats();
                cr.set_source_rgba(r, g, b, 0.85);
                let label = sq.file_char().to_string();
                if let Ok(ext) = cr.text_extents(&label) {
                    let descender = (ext.height() + ext.y_bearing()).max(0.0);
                    cr.move_to(
                        x + s - ext.width() - 3.5 - ext.x_bearing(),
                        y + s - 3.0 - descender,
                    );
                    let _ = cr.show_text(&label);
                }
            }
            for row in 0..8u8 {
                let Some(sq) = orientation.grid_to_square(0, row) else {
                    continue;
                };
                let (x, y, _) = geo.square_rect(sq, orientation);
                let col_rgb = if sq.is_light() {
                    colors.coord_on_light
                } else {
                    colors.coord_on_dark
                };
                let (r, g, b) = col_rgb.to_floats();
                cr.set_source_rgba(r, g, b, 0.85);
                let label = sq.rank_char().to_string();
                if let Ok(ext) = cr.text_extents(&label) {
                    cr.move_to(x + 3.5 - ext.x_bearing(), y + 3.0 - ext.y_bearing());
                    let _ = cr.show_text(&label);
                }
            }
        }
        CoordMode::Outside => {
            let (r, g, b) = palette.foreground.to_floats();
            cr.set_source_rgba(r, g, b, 0.65);
            for col in 0..8u8 {
                let Some(sq) = orientation.grid_to_square(col, 7) else {
                    continue;
                };
                let (x, _, s) = geo.square_rect(sq, orientation);
                let label = sq.file_char().to_string();
                if let Ok(ext) = cr.text_extents(&label) {
                    cr.move_to(
                        x + (s - ext.width()) * 0.5 - ext.x_bearing(),
                        geo.origin_y + geo.size + 4.5 - ext.y_bearing(),
                    );
                    let _ = cr.show_text(&label);
                }
            }
            for row in 0..8u8 {
                let Some(sq) = orientation.grid_to_square(0, row) else {
                    continue;
                };
                let (_, y, s) = geo.square_rect(sq, orientation);
                let label = sq.rank_char().to_string();
                if let Ok(ext) = cr.text_extents(&label) {
                    cr.move_to(
                        geo.origin_x - ext.width() - 6.0 - ext.x_bearing(),
                        y + (s - ext.height()) * 0.5 - ext.y_bearing(),
                    );
                    let _ = cr.show_text(&label);
                }
            }
        }
        CoordMode::Off => {}
    }
}

fn draw_arrow_rgb(
    cr: &cairo::Context,
    geo: BoardGeometry,
    orientation: Orientation,
    from: Square,
    to: Square,
    rgb: (f64, f64, f64),
    alpha: f64,
) {
    if from == to {
        return;
    }
    let (fx, fy, s) = geo.square_rect(from, orientation);
    let (tx, ty, _) = geo.square_rect(to, orientation);
    let x1 = fx + s * 0.5;
    let y1 = fy + s * 0.5;
    let x2 = tx + s * 0.5;
    let y2 = ty + s * 0.5;
    let dx = x2 - x1;
    let dy = y2 - y1;
    let len = dx.hypot(dy);
    if len < 1.0 {
        return;
    }
    let ux = dx / len;
    let uy = dy / len;
    let head_len = (s * 0.34).min(len * 0.5);
    let head_w = s * 0.24;
    let shaft_end_x = x2 - ux * head_len * 0.72;
    let shaft_end_y = y2 - uy * head_len * 0.72;

    let (r, g, b) = rgb;
    cr.push_group();
    cr.set_source_rgb(r, g, b);
    cr.set_line_width((s * 0.14).max(4.0));
    cr.set_line_cap(cairo::LineCap::Round);
    cr.move_to(x1 + ux * s * 0.12, y1 + uy * s * 0.12);
    cr.line_to(shaft_end_x, shaft_end_y);
    let _ = cr.stroke();

    let px = -uy;
    let py = ux;
    cr.move_to(x2, y2);
    cr.line_to(
        x2 - ux * head_len + px * head_w,
        y2 - uy * head_len + py * head_w,
    );
    cr.line_to(
        x2 - ux * head_len - px * head_w,
        y2 - uy * head_len - py * head_w,
    );
    cr.close_path();
    let _ = cr.fill();
    let _ = cr.pop_group_to_source();
    let _ = cr.paint_with_alpha(alpha);
}
