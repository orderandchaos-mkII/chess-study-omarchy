//! HiDPI `resvg` SVG piece rasterizer and JPEG wood-grain texture cache backed
//! by `cairo::ImageSurface` (`ARgb32`, premultiplied).

use chess_state::{PieceSet, board::Piece, config::AppPaths};
use chess_theme::BoardPreset;
use gtk4::{cairo, gdk, glib};
use std::collections::HashMap;

const MAX_PIECE_CACHE: usize = 128;

pub struct AssetCache {
    paths: AppPaths,
    svg_trees: HashMap<(PieceSet, &'static str), Option<resvg::usvg::Tree>>,
    piece_surfaces: HashMap<(PieceSet, &'static str, u32), cairo::ImageSurface>,
    textures: HashMap<&'static str, Option<cairo::ImageSurface>>,
}

impl AssetCache {
    pub fn new(paths: AppPaths) -> Self {
        Self {
            paths,
            svg_trees: HashMap::new(),
            piece_surfaces: HashMap::new(),
            textures: HashMap::new(),
        }
    }

    fn load_tree(&mut self, set: PieceSet, code: &'static str) -> Option<&resvg::usvg::Tree> {
        if !self.svg_trees.contains_key(&(set, code)) {
            let loaded = self.paths.piece_svg(set, code).and_then(|svg_path| {
                let bytes = std::fs::read(svg_path).ok()?;
                let opts = resvg::usvg::Options::default();
                resvg::usvg::Tree::from_data(&bytes, &opts).ok()
            });
            self.svg_trees.insert((set, code), loaded);
        }
        self.svg_trees.get(&(set, code)).and_then(Option::as_ref)
    }

    /// Returns a rasterized premultiplied `ARgb32` Cairo surface for `piece` at
    /// `pixel_size x pixel_size` physical pixels (already scaled by HiDPI factor).
    pub fn piece_surface(
        &mut self,
        set: PieceSet,
        piece: Piece,
        pixel_size: u32,
    ) -> Option<&cairo::ImageSurface> {
        let clamped = pixel_size.clamp(16, 512);
        let code = piece.asset_code();
        let key = (set, code, clamped);
        if self.piece_surfaces.contains_key(&key) {
            return self.piece_surfaces.get(&key);
        }

        let tree = self.load_tree(set, code)?;
        let surface = rasterize_svg(tree, clamped)?;

        if self.piece_surfaces.len() >= MAX_PIECE_CACHE {
            self.piece_surfaces.clear();
        }
        self.piece_surfaces.insert(key, surface);
        self.piece_surfaces.get(&key)
    }

    /// Rasterizes a crisp HiDPI `gdk::MemoryTexture` for UI icons (e.g. promotion chooser).
    pub fn piece_texture(
        &mut self,
        set: PieceSet,
        piece: Piece,
        pixel_size: u32,
    ) -> Option<gdk::MemoryTexture> {
        let clamped = pixel_size.clamp(16, 256);
        let tree = self.load_tree(set, piece.asset_code())?;
        let pixmap = render_pixmap(tree, clamped)?;
        let stride = (clamped as usize) * 4;
        let bytes = glib::Bytes::from_owned(pixmap.take());
        Some(gdk::MemoryTexture::new(
            clamped as i32,
            clamped as i32,
            gdk::MemoryFormat::R8g8b8a8Premultiplied,
            &bytes,
            stride,
        ))
    }

    /// Returns an optional decoded wood-grain texture for textured board presets.
    pub fn board_texture(&mut self, preset: BoardPreset) -> Option<&cairo::ImageSurface> {
        let filename = match preset {
            BoardPreset::Oak | BoardPreset::Walnut => "wood-oak.jpg",
            BoardPreset::Table => "wood-table.jpg",
            _ => return None,
        };
        if !self.textures.contains_key(filename) {
            let loaded = self
                .paths
                .texture_jpg(filename)
                .and_then(|path| load_jpeg_surface(&path));
            self.textures.insert(filename, loaded);
        }
        self.textures.get(filename).and_then(Option::as_ref)
    }
}

fn render_pixmap(tree: &resvg::usvg::Tree, px: u32) -> Option<resvg::tiny_skia::Pixmap> {
    let size = tree.size();
    if size.width() <= 0.0 || size.height() <= 0.0 {
        return None;
    }
    let mut pixmap = resvg::tiny_skia::Pixmap::new(px, px)?;
    let pad = (px as f32) * 0.04;
    let avail = (px as f32 - pad * 2.0).max(1.0);
    let scale = (avail / size.width()).min(avail / size.height());
    let tx = (px as f32 - size.width() * scale) * 0.5;
    let ty = (px as f32 - size.height() * scale) * 0.5;
    let transform = resvg::tiny_skia::Transform::from_scale(scale, scale).post_translate(tx, ty);
    resvg::render(tree, transform, &mut pixmap.as_mut());
    Some(pixmap)
}

fn rasterize_svg(tree: &resvg::usvg::Tree, px: u32) -> Option<cairo::ImageSurface> {
    let pixmap = render_pixmap(tree, px)?;
    // tiny-skia outputs premultiplied RGBA; Cairo ARgb32 expects native-endian 0xAARRGGBB.
    let mut buf = pixmap.take();
    rgba_to_cairo_argb32(&mut buf);
    let stride = cairo::Format::ARgb32.stride_for_width(px).ok()?;
    cairo::ImageSurface::create_for_data(buf, cairo::Format::ARgb32, px as i32, px as i32, stride)
        .ok()
}

fn load_jpeg_surface(path: &std::path::Path) -> Option<cairo::ImageSurface> {
    let img = image::open(path).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return None;
    }
    let mut buf = img.into_raw();
    rgba_to_cairo_argb32(&mut buf);
    let stride = cairo::Format::ARgb32.stride_for_width(w).ok()?;
    cairo::ImageSurface::create_for_data(buf, cairo::Format::ARgb32, w as i32, h as i32, stride)
        .ok()
}

fn rgba_to_cairo_argb32(bytes: &mut [u8]) {
    let (pixels, _) = bytes.as_chunks_mut::<4>();
    for px in pixels {
        let [r, g, b, a] = *px;
        let word = (u32::from(a) << 24) | (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b);
        *px = word.to_ne_bytes();
    }
}
