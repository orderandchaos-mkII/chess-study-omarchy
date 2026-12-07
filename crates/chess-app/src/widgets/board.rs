//! Custom HiDPI chessboard widget rendered onto a `gtk::DrawingArea` with
//! `resvg`-cached SVG pieces, optional JPEG wood grain, click-to-move, pointer
//! drag-and-drop, right-click arrows/highlights, single-Tab-stop roving
//! keyboard focus, and a `gtk::Popover` promotion picker.

use crate::assets::AssetCache;
use adw::prelude::*;
use chess_core::chess::LegalMove;
use chess_state::{
    CoordMode, PieceSet,
    board::{
        BoardAction, BoardGeometry, BoardInteraction, DragState, Orientation, Piece, PieceColor,
        PieceRole, Square, king_square, parse_fen_pieces,
    },
};
use chess_theme::{BoardPreset, OmarchyPalette};
use gtk4::{self as gtk, cairo, gdk, glib};
use libadwaita as adw;
use std::{cell::RefCell, f64::consts::TAU, rc::Rc};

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
}

pub struct BoardWidget {
    area: gtk::DrawingArea,
    model: Rc<RefCell<BoardRenderModel>>,
    promo_popover: gtk::Popover,
    promo_box: gtk::Box,
    on_move: Rc<RefCell<Option<Rc<dyn Fn(String)>>>>,
}

impl BoardWidget {
    pub fn new(initial: BoardRenderModel, assets: Rc<RefCell<AssetCache>>) -> Self {
        let area = gtk::DrawingArea::builder()
            .hexpand(true)
            .vexpand(true)
            .focusable(true)
            .content_width(240)
            .content_height(240)
            .build();

        let model = Rc::new(RefCell::new(initial));
        let on_move: Rc<RefCell<Option<Rc<dyn Fn(String)>>>> = Rc::new(RefCell::new(None));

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
            let promo_popover = promo_popover.clone();
            let promo_box = promo_box.clone();
            let on_move = Rc::clone(&on_move);
            Rc::new(move |action: BoardAction| match action {
                BoardAction::None => {
                    area.queue_draw();
                }
                BoardAction::PlayMove(uci) => {
                    area.queue_draw();
                    if let Some(cb) = on_move.borrow().as_ref().cloned() {
                        cb(uci);
                    }
                }
                BoardAction::PromptPromotion { to, .. } => {
                    area.queue_draw();
                    open_promotion_popover(&area, &model, &promo_popover, &promo_box, &on_move, to);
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
            let promo_popover = promo_popover.clone();
            left_drag.connect_drag_begin(move |_, x, y| {
                promo_popover.popdown();
                *drag_origin.borrow_mut() = (x, y);
                let mut m = model.borrow_mut();
                let geo =
                    board_geometry(f64::from(area.width()), f64::from(area.height()), m.coords);
                let Some(sq) = geo.point_to_square(x, y, m.orientation) else {
                    m.interaction.selected = None;
                    m.interaction.dragging = None;
                    area.queue_draw();
                    return;
                };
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
                    area.set_cursor_from_name(Some("grabbing"));
                    area.queue_draw();
                }
            });
        }
        {
            let area = area.clone();
            let model = Rc::clone(&model);
            let drag_origin = Rc::clone(&drag_origin);
            left_drag.connect_drag_update(move |_, dx, dy| {
                let (sx, sy) = *drag_origin.borrow();
                let px = sx + dx;
                let py = sy + dy;
                let mut m = model.borrow_mut();
                let geo =
                    board_geometry(f64::from(area.width()), f64::from(area.height()), m.coords);
                let hover = geo.point_to_square(px, py, m.orientation);
                if let Some(ref mut drag) = m.interaction.dragging {
                    if dx.hypot(dy) > 4.0 {
                        drag.moved = true;
                        m.interaction.selected = Some(drag.from);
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
            let dispatch = Rc::clone(&dispatch_action);
            left_drag.connect_drag_end(move |_, dx, dy| {
                let (sx, sy) = *drag_origin.borrow();
                let end_x = sx + dx;
                let end_y = sy + dy;
                let action = {
                    let mut m = model.borrow_mut();
                    let geo =
                        board_geometry(f64::from(area.width()), f64::from(area.height()), m.coords);
                    let target = geo.point_to_square(end_x, end_y, m.orientation);
                    let legal = m.legal_moves.clone();
                    if m.interaction.dragging.is_some() {
                        m.interaction.finish_drag(target, &legal)
                    } else if let Some(sq) = target {
                        m.interaction.select_or_move(sq, &legal)
                    } else {
                        m.interaction.selected = None;
                        BoardAction::None
                    }
                };
                area.set_cursor_from_name(None);
                dispatch(action);
            });
        }
        {
            let area = area.clone();
            let model = Rc::clone(&model);
            left_drag.connect_cancel(move |_, _| {
                area.set_cursor_from_name(None);
                if model.borrow_mut().interaction.cancel_drag() {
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
            motion_ctrl.connect_motion(move |_, x, y| {
                let m = model.borrow();
                if m.interaction.dragging.is_some() {
                    area.set_cursor_from_name(Some("grabbing"));
                    return;
                }
                let geo =
                    board_geometry(f64::from(area.width()), f64::from(area.height()), m.coords);
                let movable = geo.point_to_square(x, y, m.orientation).is_some_and(|sq| {
                    !m.interaction
                        .legal_targets_from(sq, &m.legal_moves)
                        .is_empty()
                });
                area.set_cursor_from_name(if movable { Some("grab") } else { None });
            });
        }
        {
            let area = area.clone();
            motion_ctrl.connect_leave(move |_| {
                area.set_cursor_from_name(None);
            });
        }
        area.add_controller(motion_ctrl);

        // Right-button square highlight & arrow drawing
        let right_drag = gtk::GestureDrag::builder().button(3).build();
        let right_origin = Rc::new(RefCell::new((0.0f64, 0.0f64)));
        {
            let area = area.clone();
            let model = Rc::clone(&model);
            let right_origin = Rc::clone(&right_origin);
            right_drag.connect_drag_begin(move |_, x, y| {
                *right_origin.borrow_mut() = (x, y);
                let mut m = model.borrow_mut();
                let geo =
                    board_geometry(f64::from(area.width()), f64::from(area.height()), m.coords);
                m.interaction.right_drag_start = geo.point_to_square(x, y, m.orientation);
            });
        }
        {
            let area = area.clone();
            let model = Rc::clone(&model);
            let right_origin = Rc::clone(&right_origin);
            right_drag.connect_drag_end(move |gesture, dx, dy| {
                let (sx, sy) = *right_origin.borrow();
                let secondary = gesture
                    .current_event_state()
                    .contains(gdk::ModifierType::SHIFT_MASK);
                let mut m = model.borrow_mut();
                let geo =
                    board_geometry(f64::from(area.width()), f64::from(area.height()), m.coords);
                if let Some(end) = geo.point_to_square(sx + dx, sy + dy, m.orientation) {
                    m.interaction.finish_right_drag(end, secondary);
                } else {
                    m.interaction.right_drag_start = None;
                }
                area.queue_draw();
            });
        }
        {
            let area = area.clone();
            let model = Rc::clone(&model);
            right_drag.connect_cancel(move |_, _| {
                if model
                    .borrow_mut()
                    .interaction
                    .right_drag_start
                    .take()
                    .is_some()
                {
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
                        let sq = m.interaction.cursor;
                        let legal = m.legal_moves.clone();
                        let action = m.interaction.select_or_move(sq, &legal);
                        drop(m);
                        dispatch(action);
                        glib::Propagation::Stop
                    }
                    gdk::Key::Escape => {
                        promo_popover.popdown();
                        let consumed = m.interaction.escape_layer();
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
            promo_box,
            on_move,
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

    pub fn update<F>(&self, f: F)
    where
        F: FnOnce(&mut BoardRenderModel),
    {
        {
            let mut m = self.model.borrow_mut();
            f(&mut m);
        }
        self.promo_popover.popdown();
        self.area.queue_draw();
    }

    pub fn escape_layer(&self) -> bool {
        self.promo_popover.popdown();
        let consumed = self.model.borrow_mut().interaction.escape_layer();
        if consumed {
            self.area.queue_draw();
        }
        consumed
    }

    #[allow(dead_code)]
    pub fn promo_box(&self) -> &gtk::Box {
        &self.promo_box
    }
}

fn board_geometry(width: f64, height: f64, coords: CoordMode) -> BoardGeometry {
    let margin = match coords {
        CoordMode::Outside => 18.0,
        CoordMode::Inside | CoordMode::Off => 2.0,
    };
    BoardGeometry::fit(width, height, margin)
}

fn open_promotion_popover(
    area: &gtk::DrawingArea,
    model: &Rc<RefCell<BoardRenderModel>>,
    popover: &gtk::Popover,
    promo_box: &gtk::Box,
    on_move: &Rc<RefCell<Option<Rc<dyn Fn(String)>>>>,
    target: Square,
) {
    while let Some(child) = promo_box.first_child() {
        promo_box.remove(&child);
    }
    let (rect, is_white) = {
        let m = model.borrow();
        let geo = board_geometry(f64::from(area.width()), f64::from(area.height()), m.coords);
        let (x, y, s) = geo.square_rect(target, m.orientation);
        (
            gdk::Rectangle::new(x as i32, y as i32, s.max(1.0) as i32, s.max(1.0) as i32),
            m.turn != "black",
        )
    };
    let glyphs = if is_white {
        [
            (PieceRole::Queen, "♕", "Queen"),
            (PieceRole::Rook, "♖", "Rook"),
            (PieceRole::Bishop, "♗", "Bishop"),
            (PieceRole::Knight, "♘", "Knight"),
        ]
    } else {
        [
            (PieceRole::Queen, "♛", "Queen"),
            (PieceRole::Rook, "♜", "Rook"),
            (PieceRole::Bishop, "♝", "Bishop"),
            (PieceRole::Knight, "♞", "Knight"),
        ]
    };

    for (role, glyph, tooltip) in glyphs {
        let btn = gtk::Button::builder()
            .label(glyph)
            .tooltip_text(tooltip)
            .css_classes(["flat", "title-2"])
            .build();
        let model = Rc::clone(model);
        let popover = popover.clone();
        let on_move = Rc::clone(on_move);
        let area = area.clone();
        btn.connect_clicked(move |_| {
            popover.popdown();
            let chosen = model.borrow_mut().interaction.choose_promotion(role);
            area.queue_draw();
            if let Some(uci) = chosen
                && let Some(cb) = on_move.borrow().as_ref().cloned()
            {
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
    let geo = board_geometry(width, height, m.coords);
    if geo.size < 16.0 {
        return;
    }
    let colors = m.preset.colors(&m.palette);
    let sq_size = geo.square_size;
    let pieces = parse_fen_pieces(&m.fen);

    // 1. Squares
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
        let (r, g, b) = colors.check.to_floats();
        let (x, y, s) = geo.square_rect(hl, m.orientation);
        cr.set_source_rgba(r, g, b, 0.42);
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

    // 5. Coordinates
    draw_coordinates(cr, geo, m.orientation, m.coords, colors, &m.palette);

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
        draw_piece(
            cr,
            assets,
            m.piece_set,
            piece,
            x,
            y,
            s,
            phys_px,
            scale,
            alpha,
        );
    }

    // 7. Engine best-move hint arrow & user right-click arrows
    if let Some((from, to)) = m.engine_arrow {
        draw_arrow(cr, geo, m.orientation, from, to, colors.arrow_primary, 0.52);
    }
    for arrow in &m.interaction.arrows {
        let col = if arrow.secondary {
            colors.arrow_secondary
        } else {
            colors.arrow_primary
        };
        draw_arrow(cr, geo, m.orientation, arrow.from, arrow.to, col, 0.72);
    }

    // 8. Slightly lifted floating dragged piece under cursor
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
            scale,
            0.96,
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

    // 10. Subtle hairline outer frame
    let (fr, fg, fb) = m.palette.foreground.to_floats();
    cr.set_source_rgba(fr, fg, fb, 0.18);
    cr.set_line_width(1.0);
    cr.rectangle(
        geo.origin_x + 0.5,
        geo.origin_y + 0.5,
        geo.size - 1.0,
        geo.size - 1.0,
    );
    let _ = cr.stroke();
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
    scale: f64,
    alpha: f64,
) {
    if let Some(surface) = assets.piece_surface(set, piece, phys_px) {
        let _ = cr.save();
        cr.translate(x, y);
        cr.scale(1.0 / scale, 1.0 / scale);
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
                    cr.move_to(x + s - ext.width() - 3.0 - ext.x_bearing(), y + s - 3.0);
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
                    cr.move_to(x + 3.0, y + 3.0 + ext.height());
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
                        geo.origin_y + geo.size + 13.0,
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
                        y + (s + ext.height()) * 0.5,
                    );
                    let _ = cr.show_text(&label);
                }
            }
        }
        CoordMode::Off => {}
    }
}

fn draw_arrow(
    cr: &cairo::Context,
    geo: BoardGeometry,
    orientation: Orientation,
    from: Square,
    to: Square,
    color: chess_theme::Rgb,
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

    let (r, g, b) = color.to_floats();
    cr.set_source_rgba(r, g, b, alpha);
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
}
