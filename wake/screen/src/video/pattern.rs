//! The test pattern: drawn on the graphics card at the main monitor's size, so every
//! part after capture can be tested without showing the desktop. Development build only.
//! It has a made-up pointer too, an arrow going round the middle, so the pointer's path
//! to the page runs without the desktop as well. The arrow isn't drawn into the picture,
//! just as the real pointer isn't part of the desktop's.
//!
//! With the model sink attached, the pattern draws the model too (the targets, the two pretend
//! boxes, the rings, the wheel's band, what is held and typed, and the pretend screen of the desktop
//! commands), and the model's cursor takes the place of the arrow going round.

use std::marker::PhantomData;
use std::time::Instant;

use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_ALIASED, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, D2D1_BITMAP_PROPERTIES,
    D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE, D2D1CreateFactory,
    ID2D1Bitmap, ID2D1Factory, ID2D1RenderTarget, ID2D1SolidColorBrush, ID2D1StrokeStyle,
};
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory, IDWriteFactory,
    IDWriteFontCollection, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::IDXGISurface;
use windows::core::{Interface, w};

use crate::cursor::{ShapeInfo, ShapeKind};
use crate::input::model::{self, Rect, Scene, Shared};
use crate::input::wire::Button;
use crate::video::source::{Captured, FrameSource, Gpu, OneThread, PointerUpdate, SourceError, failed, source_error};

/// The colour bars. The check page (wake/tools/h264-check/check.js) samples them.
pub const BARS: [(&str, [u8; 3]); 11] = [
    ("white", [255, 255, 255]), ("yellow", [255, 255, 0]), ("cyan", [0, 255, 255]), ("green", [0, 255, 0]),
    ("magenta", [255, 0, 255]), ("red", [255, 0, 0]), ("blue", [0, 0, 255]), ("black", [0, 0, 0]),
    ("grey", [128, 128, 128]), ("orange", [200, 100, 50]), ("steel", [50, 100, 200]),
];
/// Everything that isn't drawn over.
pub const BACKGROUND: [u8; 3] = [32, 32, 32];
/// The model's colours: a lit target, the admin box, the helper box, a ring.
pub const LIT: [u8; 3] = [0, 160, 0];
const ADMIN: [u8; 3] = [220, 40, 40];
const HELPER: [u8; 3] = [60, 120, 255];
const RING: [u8; 3] = [255, 200, 0];

/// Where one bar is, and the point the check page samples.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bar {
    pub name: &'static str,
    pub rgb: [u8; 3],
    pub left: u32,
    pub right: u32,
    pub bottom: u32,
    pub x: u32,
    pub y: u32,
}

/// The bars fill the top quarter, left to right, each `width / 11` wide.
pub fn bar_layout(width: u32, height: u32) -> Vec<Bar> {
    let each = width / BARS.len() as u32;
    let bottom = height / 4;
    BARS.iter()
        .enumerate()
        .map(|(i, (name, rgb))| {
            let left = i as u32 * each;
            Bar { name, rgb: *rgb, left, right: left + each, bottom, x: left + each / 2, y: bottom / 2 }
        })
        .collect()
}

/// The top of the moving bar's band, and its height.
pub fn moving_band(height: u32) -> (u32, u32) {
    (height / 4 + 8, height / 16)
}

/// Where the made-up pointer is at frame `index`: going round the middle of the
/// picture once every two seconds, a quarter of the height out.
pub fn pointer_at(index: u64, width: u32, height: u32) -> (i32, i32) {
    let angle = (index % 120) as f64 / 120.0 * std::f64::consts::TAU;
    let radius = f64::from(height) / 4.0;
    let x = (f64::from(width) / 2.0 + radius * angle.cos()).round() as i32;
    let y = (f64::from(height) / 2.0 + radius * angle.sin()).round() as i32;
    (x, y)
}

/// The made-up pointer's size in pixels.
const ARROW_WIDTH: u32 = 12;
const ARROW_HEIGHT: u32 = 16;

/// The made-up pointer's shape: a white arrow with a dark edge, pointing up and left, as
/// a colour shape (B, G, R, alpha). Its tip is its top left pixel and its hot spot.
pub fn arrow() -> (ShapeInfo, Vec<u8>) {
    let pitch = ARROW_WIDTH * 4;
    let mut bytes = Vec::with_capacity((pitch * ARROW_HEIGHT) as usize);
    for y in 0..ARROW_HEIGHT {
        // Row y is filled from the left edge to here.
        let right = y * 3 / 4;
        for x in 0..ARROW_WIDTH {
            let pixel = if x > right {
                [0, 0, 0, 0]
            } else if x == 0 || x == right || y == ARROW_HEIGHT - 1 {
                [0, 0, 0, 255]
            } else {
                [255, 255, 255, 255]
            };
            bytes.extend_from_slice(&pixel);
        }
    }
    let info = ShapeInfo {
        kind: ShapeKind::Color,
        width: ARROW_WIDTH,
        height: ARROW_HEIGHT,
        pitch,
        hot_x: 0,
        hot_y: 0,
    };
    (info, bytes)
}

pub struct PatternOptions {
    /// Adds a patch of fresh noise to every frame, so the encoder has something to spend bits on.
    pub noise: bool,
}

/// The noise patch's bitmap is this many pixels on each side.
const NOISE_SIDE: u32 = 256;
/// The sentence of the fine text, and its three sizes in pixels.
const FINE_TEXT: &str = "The quick brown fox jumps over the lazy dog 0123456789";
const FINE_SIZES: [f32; 3] = [12.0, 10.0, 8.0];

pub struct Pattern {
    texture: ID3D11Texture2D,
    target: ID2D1RenderTarget,
    width: u32,
    height: u32,
    background: D2D1_COLOR_F,
    bars: Vec<(Bar, ID2D1SolidColorBrush)>,
    white: ID2D1SolidColorBrush,
    black: ID2D1SolidColorBrush,
    counter_format: IDWriteTextFormat,
    fine_formats: Vec<IDWriteTextFormat>,
    fine_text: Vec<u16>,
    noise: Option<Noise>,
    /// The model sink's desktop, once attached, with its brushes and its text format.
    model: Option<Shared>,
    lit: ID2D1SolidColorBrush,
    admin: ID2D1SolidColorBrush,
    helper: ID2D1SolidColorBrush,
    ring: ID2D1SolidColorBrush,
    model_format: IDWriteTextFormat,
    /// True once a frame has carried the arrow's shape: it goes out once, with the first.
    shape_given: bool,
    /// Direct2D draws through the `Gpu`'s context, so the pattern stays on its thread.
    _one_thread: OneThread,
}

/// The noise patch: its bitmap on the graphics card, and the BGRA bytes written to it.
struct Noise {
    bitmap: ID2D1Bitmap,
    pixels: Vec<u8>,
}

/// A colour for Direct2D: each channel divided by 255.
fn colour(rgb: [u8; 3]) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: rgb[0] as f32 / 255.0, g: rgb[1] as f32 / 255.0, b: rgb[2] as f32 / 255.0, a: 1.0 }
}

/// A rectangle in pixels (at 96 DPI, Direct2D's units are pixels).
fn rect(left: u32, top: u32, right: u32, bottom: u32) -> D2D_RECT_F {
    D2D_RECT_F { left: left as f32, top: top as f32, right: right as f32, bottom: bottom as f32 }
}

/// The model's text size in pixels: five lines fit under the bottom targets.
fn model_text_size(height: u32) -> f32 {
    (height / 54).max(8) as f32
}

/// The right edge of the dark strip behind `units` characters of the model's text at `left`: cut
/// at the picture's right edge, and never left of `left` (a ring's mark may start past the edge).
fn strip_right(left: u32, units: usize, size: f32, width: u32) -> u32 {
    let long = (units as u32).saturating_mul(size as u32 * 3 / 5 + 1);
    left.saturating_add(long).saturating_add(8).min(width).max(left)
}

/// The frame counter and clock: the index in six digits, then the minutes, seconds and
/// milliseconds of `index / 60` seconds.
fn counter_text(index: u64) -> String {
    let millis = index * 1000 / 60;
    format!("frame {index:06}   {:02}:{:02}.{:03}", millis / 60_000, millis / 1000 % 60, millis % 1000)
}

impl Pattern {
    pub fn new(gpu: &Gpu, options: PatternOptions) -> Result<Pattern, String> {
        let texture = gpu.new_frame_texture()?;
        let surface = texture.cast::<IDXGISurface>().map_err(failed("IDXGISurface"))?;
        // SAFETY: no options; the call only returns a new factory object.
        let factory: ID2D1Factory =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }.map_err(failed("D2D1CreateFactory"))?;
        let properties = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
            dpiX: 96.0,
            dpiY: 96.0,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        // SAFETY: `factory` and `surface` are alive and `properties` lives through the call,
        // which only returns a new render target.
        let target = unsafe { factory.CreateDxgiSurfaceRenderTarget(&surface, &properties) }
            .map_err(failed("CreateDxgiSurfaceRenderTarget"))?;
        // SAFETY: `target` is alive; the call only sets its drawing mode.
        unsafe { target.SetAntialiasMode(D2D1_ANTIALIAS_MODE_ALIASED) };

        let brush = |rgb: [u8; 3]| -> Result<ID2D1SolidColorBrush, String> {
            // SAFETY: `target` is alive and the colour lives through the call, which only
            // returns a new brush.
            unsafe { target.CreateSolidColorBrush(&colour(rgb), None) }.map_err(failed("CreateSolidColorBrush"))
        };
        let mut bars = Vec::new();
        for bar in bar_layout(gpu.width, gpu.height) {
            let paint = brush(bar.rgb)?;
            bars.push((bar, paint));
        }
        let white = brush([255, 255, 255])?;
        let black = brush([0, 0, 0])?;
        let (lit, admin, helper, ring) = (brush(LIT)?, brush(ADMIN)?, brush(HELPER)?, brush(RING)?);

        // SAFETY: the call only returns a new DirectWrite factory.
        let writer: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }.map_err(failed("DWriteCreateFactory"))?;
        let format = |size: f32| -> Result<IDWriteTextFormat, String> {
            // SAFETY: `writer` is alive and both names are constant wide strings; the call
            // only returns a new text format.
            let format = unsafe {
                writer.CreateTextFormat(
                    w!("Consolas"),
                    None::<&IDWriteFontCollection>,
                    DWRITE_FONT_WEIGHT_NORMAL,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("en-us"),
                )
            }
            .map_err(failed("CreateTextFormat"))?;
            // SAFETY: `format` is alive; the call only sets its wrapping.
            unsafe { format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP) }.map_err(failed("SetWordWrapping"))?;
            Ok(format)
        };
        let counter_format = format((gpu.height / 12) as f32)?;
        let fine_formats = FINE_SIZES.iter().map(|&size| format(size)).collect::<Result<Vec<_>, _>>()?;
        let model_format = format(model_text_size(gpu.height))?;

        let noise = if options.noise {
            let bitmap_properties = D2D1_BITMAP_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
                dpiX: 96.0,
                dpiY: 96.0,
            };
            // SAFETY: `target` is alive and `bitmap_properties` lives through the call; with
            // no source data the call only returns a new, empty bitmap.
            let bitmap = unsafe {
                target.CreateBitmap(D2D_SIZE_U { width: NOISE_SIDE, height: NOISE_SIDE }, None, 0, &bitmap_properties)
            }
            .map_err(failed("CreateBitmap"))?;
            Some(Noise { bitmap, pixels: vec![0; (NOISE_SIDE * NOISE_SIDE * 4) as usize] })
        } else {
            None
        };

        Ok(Pattern {
            texture,
            target,
            width: gpu.width,
            height: gpu.height,
            background: colour(BACKGROUND),
            bars,
            white,
            black,
            counter_format,
            fine_formats,
            fine_text: FINE_TEXT.encode_utf16().collect(),
            noise,
            model: None,
            lit,
            admin,
            helper,
            ring,
            model_format,
            shape_given: false,
            _one_thread: PhantomData,
        })
    }

    /// Draws the model from the next frame on, and takes its cursor as the pointer. The model is
    /// made the pattern's size.
    pub fn attach(&mut self, model: Shared) {
        model.resize(self.width, self.height);
        self.model = Some(model);
    }

    /// Outlines `rectangle` with `brush`, `width` pixels wide.
    fn outline(&self, rectangle: D2D_RECT_F, brush: &ID2D1SolidColorBrush, width: f32) {
        // SAFETY: the target and the brush are alive and `rectangle` lives through the call; no
        // stroke style is given.
        unsafe { self.target.DrawRectangle(&rectangle, brush, width, None::<&ID2D1StrokeStyle>) };
    }

    /// The model's text, with a dark strip behind it so it reads over anything. Text that starts
    /// at or past the right edge (a ring's mark there) isn't drawn.
    fn model_text(&self, text: &str, left: u32, top: u32) {
        if left >= self.width {
            return;
        }
        let size = model_text_size(self.height);
        let units: Vec<u16> = text.encode_utf16().collect();
        let right = strip_right(left, units.len(), size, self.width);
        self.fill(rect(left.saturating_sub(4), top, right, top + (size * 1.25) as u32), &self.black);
        self.write(&units, &self.model_format, left, top, size);
    }

    /// Draws the model's scene.
    fn draw_model(&self, scene: &Scene) {
        let size = model_text_size(self.height);
        let edge = |r: Rect| rect(r.left, r.top, r.right, r.bottom);
        for (i, (target, lit)) in scene.targets.iter().enumerate() {
            if *lit {
                self.fill(edge(*target), &self.lit);
            }
            self.outline(edge(*target), &self.white, 2.0);
            let (x, y) = ((target.left + target.right) / 2, (target.top + target.bottom) / 2);
            self.model_text(&(i + 1).to_string(), x.saturating_sub(size as u32 / 3), y.saturating_sub(size as u32 / 2));
        }
        for (r, brush, label) in [(scene.admin, &self.admin, model::ADMIN_LABEL), (scene.helper, &self.helper, model::HELPER_LABEL)] {
            self.outline(edge(r), brush, 4.0);
            self.model_text(label, r.left + 8, r.top + 8);
        }

        // The band: stripes 8 pixels high that move 8 pixels a notch of the wheel down or up, and a
        // mark that moves 8 pixels a notch across.
        let band = scene.band;
        self.fill(edge(band), &self.black);
        let shift = (scene.wheel.1 / 15).rem_euclid(16) as u32;
        let mut top = band.top + shift;
        while top < band.bottom {
            self.fill(rect(band.left, top, band.right, (top + 8).min(band.bottom)), &self.white);
            top += 16;
        }
        let across = (scene.wheel.0 / 15).rem_euclid((band.right - band.left).max(1) as i32) as u32;
        self.fill(rect(band.left + across, band.top, (band.left + across + 4).min(band.right), band.bottom), &self.ring);

        // A pretend screen of the desktop commands: its panel across the top, with its label.
        if let Some((r, label)) = scene.screen {
            self.fill(edge(r), &self.black);
            self.outline(edge(r), &self.ring, 4.0);
            self.model_text(label, r.left + 8, r.top + 8);
        }

        for &(x, y, button) in &scene.rings {
            let r = 24;
            self.outline(rect(x.saturating_sub(r), y.saturating_sub(r), x + r, y + r), &self.ring, 4.0);
            let mark = match button {
                Button::Primary => "L",
                Button::Secondary => "R",
                Button::Middle => "M",
            };
            self.model_text(mark, x + r + 4, y.saturating_sub(r));
        }

        let line = (size * 1.25) as u32;
        let (left, mut top) = (self.width / 32, self.height * 7 / 8);
        let typed = format!("Typed: {}", scene.typed);
        for text in [model::CAPTION, &scene.status, &scene.held, &scene.last, &typed] {
            self.model_text(text, left, top);
            top += line;
        }
    }

    /// Fills `rectangle` with `brush`.
    fn fill(&self, rectangle: D2D_RECT_F, brush: &ID2D1SolidColorBrush) {
        // SAFETY: the target and the brush are alive and `rectangle` lives through the call.
        unsafe { self.target.FillRectangle(&rectangle, brush) };
    }

    /// Writes `text` with its top left corner at `left`, `top`.
    fn write(&self, text: &[u16], format: &IDWriteTextFormat, left: u32, top: u32, size: f32) {
        let layout = D2D_RECT_F {
            left: left as f32,
            top: top as f32,
            right: self.width as f32,
            bottom: top as f32 + size * 2.0,
        };
        // SAFETY: the target, the format and the brush are alive, and `text` and `layout`
        // live through the call.
        unsafe {
            self.target.DrawText(
                text,
                format,
                &layout,
                &self.white,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            )
        };
    }

    /// Writes frame `index`'s noise into the noise bitmap, if there is one.
    fn make_noise(&mut self, index: u64) -> Result<(), SourceError> {
        let Some(noise) = &mut self.noise else { return Ok(()) };
        // xorshift32, seeded with `index + 1` (never 0, where it would stay 0).
        let mut state = (index.wrapping_add(1) as u32).max(1);
        for pixel in noise.pixels.chunks_exact_mut(4) {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let [b, g, r, _] = state.to_le_bytes();
            pixel.copy_from_slice(&[b, g, r, 255]);
        }
        // SAFETY: the bitmap is alive and `pixels` holds exactly NOISE_SIDE rows of
        // NOISE_SIDE * 4 bytes, the pitch given; the call only reads them.
        unsafe { noise.bitmap.CopyFromMemory(None, noise.pixels.as_ptr().cast(), NOISE_SIDE * 4) }
            .map_err(|error| source_error("CopyFromMemory", error))
    }

    /// Draws every part but the background, between `BeginDraw` and `EndDraw`.
    fn draw(&self, index: u64) {
        let (w, h) = (self.width, self.height);

        for (bar, brush) in &self.bars {
            self.fill(rect(bar.left, 0, bar.right, bar.bottom), brush);
        }

        let (band_top, band_height) = moving_band(h);
        let moving_left = (index * 8 % w as u64) as u32;
        self.fill(rect(moving_left, band_top, moving_left + 16, band_top + band_height), &self.white);

        let counter: Vec<u16> = counter_text(index).encode_utf16().collect();
        self.write(&counter, &self.counter_format, w / 32, h * 7 / 16, (h / 12) as f32);

        let (lines_left, lines_top) = (w / 32, h * 5 / 8);
        for i in 0..64 {
            let paint = if i % 2 == 0 { &self.white } else { &self.black };
            self.fill(rect(lines_left + i, lines_top, lines_left + i + 1, lines_top + 64), paint);
        }
        let across_left = lines_left + 64 + 16;
        for i in 0..64 {
            let paint = if i % 2 == 0 { &self.white } else { &self.black };
            self.fill(rect(across_left, lines_top + i, across_left + 128, lines_top + i + 1), paint);
        }

        let mut fine_top = h * 3 / 4;
        for (format, size) in self.fine_formats.iter().zip(FINE_SIZES) {
            self.write(&self.fine_text, format, w / 32, fine_top, size);
            fine_top += (size * 1.5) as u32;
        }

        if let Some(noise) = &self.noise {
            let left = w - w / 32 - w / 4;
            let top = h - h / 32 - h / 4;
            let place = rect(left, top, left + w / 4, top + h / 4);
            // SAFETY: the target and the bitmap are alive and `place` lives through the call.
            unsafe {
                self.target.DrawBitmap(
                    &noise.bitmap,
                    Some(&place),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                    None,
                )
            };
        }

        if let Some(model) = &self.model {
            self.draw_model(&model.scene(Instant::now()));
        }
    }
}

impl FrameSource for Pattern {
    fn texture(&self) -> &ID3D11Texture2D {
        &self.texture
    }

    /// Draws frame `index`. The pattern is always new, and so is the made-up pointer's
    /// place. A lost Direct2D or Direct3D device is `DeviceLost`, whichever call meets it.
    fn frame(&mut self, index: u64) -> Result<Captured, SourceError> {
        self.make_noise(index)?;
        // SAFETY: the target is alive; the call only starts a batch of drawing.
        unsafe { self.target.BeginDraw() };
        // SAFETY: the target is alive and the colour lives through the call.
        unsafe { self.target.Clear(Some(&self.background)) };
        self.draw(index);
        // SAFETY: the target is alive and in a batch; no tags are asked for.
        unsafe { self.target.EndDraw(None, None) }.map_err(|error| source_error("EndDraw", error))?;

        let (x, y) = match &self.model {
            Some(model) => {
                let (x, y) = model.pointer();
                (x as i32, y as i32)
            }
            None => pointer_at(index, self.width, self.height),
        };
        let shape = if self.shape_given { None } else { Some(arrow()) };
        self.shape_given = true;
        Ok(Captured { fresh: true, pointer: PointerUpdate { position: Some((x, y, true)), shape } })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video::source::{FrameSource, Gpu};

    #[test]
    fn the_drawn_bars_have_exactly_their_colours() {
        let gpu = Gpu::for_main_monitor().expect("a graphics device");
        let mut pattern = Pattern::new(&gpu, PatternOptions { noise: false }).expect("the pattern");
        assert!(pattern.frame(0).expect("a frame").fresh);
        for bar in bar_layout(gpu.width, gpu.height) {
            assert_eq!(gpu.read_pixel(pattern.texture(), bar.x, bar.y).unwrap(), bar.rgb, "{}", bar.name);
        }
    }

    #[test]
    fn the_moving_bar_moves() {
        let gpu = Gpu::for_main_monitor().expect("a graphics device");
        let mut pattern = Pattern::new(&gpu, PatternOptions { noise: true }).expect("the pattern");
        let (top, _) = moving_band(gpu.height);
        pattern.frame(0).unwrap();
        assert_eq!(gpu.read_pixel(pattern.texture(), 4, top + 4).unwrap(), [255, 255, 255]);
        pattern.frame(10).unwrap();
        assert_eq!(gpu.read_pixel(pattern.texture(), 4, top + 4).unwrap(), BACKGROUND);
        // Frame 10's bar starts at 80, so it has moved and not just gone.
        assert_eq!(gpu.read_pixel(pattern.texture(), 84, top + 4).unwrap(), [255, 255, 255]);
    }

    #[test]
    fn the_pattern_pointer_moves_and_has_a_shape() {
        // Round the middle once every two seconds, a quarter of the height out.
        assert_eq!(pointer_at(0, 1280, 720), (820, 360));
        assert_eq!(pointer_at(30, 1280, 720), (640, 540));
        assert_eq!(pointer_at(60, 1280, 720), (460, 360));
        assert_eq!(pointer_at(120, 1280, 720), pointer_at(0, 1280, 720));

        // The arrow: colour, its tip at the top left, which is also its hot spot.
        let (info, bytes) = arrow();
        assert_eq!(info.kind, ShapeKind::Color);
        assert_eq!((info.hot_x, info.hot_y), (0, 0));
        assert_eq!(info.pitch, info.width * 4);
        assert_eq!(bytes.len(), (info.pitch * info.height) as usize);
        let pixel = |x: u32, y: u32| {
            let at = (y * info.pitch + x * 4) as usize;
            [bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]
        };
        assert_eq!(pixel(0, 0), [0, 0, 0, 255], "the tip is the dark edge");
        assert_eq!(pixel(2, 6), [255, 255, 255, 255], "inside is white");
        assert_eq!(pixel(info.width - 1, 0), [0, 0, 0, 0], "outside is clear");

        // The pattern itself: the shape once, with its first frame; a position on every frame.
        let gpu = Gpu::for_main_monitor().expect("a graphics device");
        let mut pattern = Pattern::new(&gpu, PatternOptions { noise: false }).expect("the pattern");
        let first = pattern.frame(0).expect("a frame");
        assert_eq!(first.pointer.shape, Some(arrow()));
        let (x, y) = pointer_at(0, gpu.width, gpu.height);
        assert_eq!(first.pointer.position, Some((x, y, true)));
        let later = pattern.frame(30).expect("a frame");
        assert_eq!(later.pointer.shape, None);
        let (x, y) = pointer_at(30, gpu.width, gpu.height);
        assert_eq!(later.pointer.position, Some((x, y, true)));
        assert_ne!(first.pointer.position, later.pointer.position);
    }

    #[test]
    fn the_pattern_draws_the_model_and_its_pointer_is_the_models() {
        use crate::input::model::{ModelSink, Shared, targets};
        use crate::input::scale::absolute;
        use crate::input::sink::InputSink;
        use crate::input::wire::Button;

        let gpu = Gpu::for_main_monitor().expect("a graphics device");
        let (w, h) = (gpu.width, gpu.height);
        let mut pattern = Pattern::new(&gpu, PatternOptions { noise: false }).expect("the pattern");
        let model = Shared::default();
        pattern.attach(model.clone());
        // The model is the pattern's size.
        assert_eq!(model.scene(std::time::Instant::now()).w, w);

        // A click inside target 1 lights it; its inside shows the lit colour.
        let target = targets(w, h)[0];
        let (x, y) = (target.left + 3, target.bottom - 4);
        let mut sink = ModelSink::new(model.clone());
        let (nx, ny) = (absolute(x, w).unwrap(), absolute(y, h).unwrap());
        sink.button(Button::Primary, true, nx, ny).unwrap();
        sink.button(Button::Primary, false, nx, ny).unwrap();
        let frame = pattern.frame(0).expect("a frame");
        assert_eq!(gpu.read_pixel(pattern.texture(), x, y).unwrap(), LIT);
        // The pattern's own pointer no longer goes round: the model's is sent in its place.
        let (px, py) = model.pointer();
        assert_eq!(frame.pointer.position, Some((px as i32, py as i32, true)));
        let later = pattern.frame(30).expect("a frame");
        assert_eq!(later.pointer.position, frame.pointer.position);
        // Target 2 isn't lit.
        let other = targets(w, h)[1];
        assert_ne!(gpu.read_pixel(pattern.texture(), other.left + 3, other.bottom - 4).unwrap(), LIT);
    }

    #[test]
    fn a_text_strip_never_ends_before_it_starts() {
        // Inside the picture: as long as the text, cut at the right edge.
        assert_eq!(strip_right(100, 10, 20.0, 1280), 100 + 10 * (20 * 3 / 5 + 1) + 8);
        assert_eq!(strip_right(1200, 40, 20.0, 1280), 1280);
        // A ring's mark past the right edge: an empty strip, not one drawn backwards.
        assert_eq!(strip_right(1300, 1, 20.0, 1280), 1300);
    }

    #[test]
    fn the_layout_at_1280_by_720() {
        let bars = bar_layout(1280, 720);
        assert_eq!(bars.len(), 11);
        assert_eq!((bars[0].left, bars[0].right, bars[0].bottom, bars[0].x, bars[0].y), (0, 116, 180, 58, 90));
        assert_eq!((bars[10].name, bars[10].left, bars[10].right, bars[10].x), ("steel", 1160, 1276, 1218));
    }

    #[test]
    fn every_sample_block_lies_inside_its_bar() {
        for (width, height) in [(640, 360), (1280, 720), (1920, 1080), (2560, 1440), (3840, 2160)] {
            for bar in bar_layout(width, height) {
                assert!(bar.x - 4 >= bar.left && bar.x + 4 <= bar.right, "{} at {width}", bar.name);
                assert!(bar.y >= 4 && bar.y + 4 <= bar.bottom, "{} at {height}", bar.name);
            }
        }
    }
}
