//! The pointer, for the page to draw: its shapes as RGBA, and its moves as `fast`
//! packets. Pure: the sources read Windows' pointer, this unit only converts what they read.

/// What kind of picture a pointer shape is. Windows has three: DXGI's types 1, 2 and 4.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShapeKind {
    /// One bit a pixel, in two masks: the AND mask on top, the XOR mask below it.
    Monochrome,
    /// Four bytes a pixel, B, G, R and alpha.
    Color,
    /// Four bytes a pixel, B, G, R and a mask: 0 puts the colour on the screen, 0xFF
    /// XORs it with what is there.
    MaskedColor,
}

/// A pointer shape as Windows describes it. The bytes that go with it are kept apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShapeInfo {
    pub kind: ShapeKind,
    /// In pixels.
    pub width: u32,
    /// In rows. A monochrome shape's rows are both masks, so its picture is half as tall.
    pub height: u32,
    /// Bytes from the start of one row to the start of the next.
    pub pitch: u32,
    /// The pixel of the shape that points: its place from the top left corner.
    pub hot_x: i32,
    pub hot_y: i32,
}

/// A picture as the page wants it: four bytes a pixel (R, G, B, alpha), rows end to end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rgba {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// What a pixel that inverts the screen is drawn as, and the edge drawn round it, so the
/// page can show it on any colour. White and black are also a monochrome shape's colours.
const WHITE: [u8; 4] = [255, 255, 255, 255];
const BLACK: [u8; 4] = [0, 0, 0, 255];
const DARK: [u8; 4] = BLACK;
const CLEAR: [u8; 4] = [0, 0, 0, 0];

/// One pixel of a shape before the edge is drawn.
#[derive(Clone, Copy, PartialEq)]
enum Pixel {
    /// The screen shows through.
    Clear,
    /// This colour, R G B alpha.
    Paint([u8; 4]),
    /// The screen under it is inverted.
    Invert,
}

/// Turns a pointer shape into RGBA. A pixel that inverts the screen becomes white, and
/// every clear pixel next to one (also corner to corner) becomes dark: its edge. None for
/// a shape with no pixels, rows shorter than its width, two monochrome masks of unequal
/// height, or fewer bytes than its rows need.
pub fn to_rgba(info: &ShapeInfo, bytes: &[u8]) -> Option<Rgba> {
    let monochrome = info.kind == ShapeKind::Monochrome;
    if monochrome && info.height % 2 != 0 {
        return None;
    }
    let width = info.width as usize;
    // A monochrome shape's rows hold both masks, one above the other.
    let height = if monochrome { info.height / 2 } else { info.height } as usize;
    if width == 0 || height == 0 {
        return None;
    }
    let pitch = info.pitch as usize;
    let row_bytes = if monochrome { width.div_ceil(8) } else { width * 4 };
    // The last row needs only its own bytes, not the whole pitch.
    let needed = pitch * (info.height as usize - 1) + row_bytes;
    if pitch < row_bytes || bytes.len() < needed {
        return None;
    }

    let read = |x: usize, y: usize| -> Pixel {
        if monochrome {
            let bit = |row: usize| bytes[row * pitch + x / 8] & (0x80 >> (x % 8)) != 0;
            match (bit(y), bit(y + height)) {
                (false, false) => Pixel::Paint(BLACK),
                (false, true) => Pixel::Paint(WHITE),
                (true, false) => Pixel::Clear,
                (true, true) => Pixel::Invert,
            }
        } else {
            let at = y * pitch + x * 4;
            let [b, g, r, fourth] = [bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]];
            match info.kind {
                // The fourth byte is a mask: 0xFF XORs the colour with the screen, which
                // changes nothing where the colour is black.
                ShapeKind::MaskedColor if fourth == 0xFF && [r, g, b] == [0, 0, 0] => Pixel::Clear,
                ShapeKind::MaskedColor if fourth == 0xFF => Pixel::Invert,
                ShapeKind::MaskedColor => Pixel::Paint([r, g, b, 255]),
                _ => Pixel::Paint([r, g, b, fourth]),
            }
        }
    };
    let mut shape = Vec::with_capacity(width * height);
    for y in 0..height {
        for x in 0..width {
            shape.push(read(x, y));
        }
    }

    // True when pixel x, y or one of the eight round it inverts.
    let inverts_near = |x: usize, y: usize| {
        let columns = x.saturating_sub(1)..=(x + 1).min(width - 1);
        (y.saturating_sub(1)..=(y + 1).min(height - 1))
            .any(|near_y| columns.clone().any(|near_x| shape[near_y * width + near_x] == Pixel::Invert))
    };
    let mut pixels = Vec::with_capacity(width * height * 4);
    for y in 0..height {
        for x in 0..width {
            let colour = match shape[y * width + x] {
                Pixel::Paint(colour) => colour,
                Pixel::Invert => WHITE,
                Pixel::Clear if inverts_near(x, y) => DARK,
                Pixel::Clear => CLEAR,
            };
            pixels.extend_from_slice(&colour);
        }
    }
    Some(Rgba { width: width as u32, height: height as u32, pixels })
}

/// The most a `shape` message's text may hold. str0m sends at most 64 KB in one message
/// to a far end that doesn't say how much it takes, and buffers at most 128 KB across the
/// channels; 48 KB leaves room for everything else on `ctl`.
pub const MAX_TEXT: usize = 48 * 1024;

/// Room in the shape message for all but its pixels: the names, the numbers, the quotes.
/// The longest numbers a shape can have make about 100 characters.
const TEXT_ROOM: usize = 128;

/// True when a `width` x `height` picture, in standard base64, fits a shape message.
fn text_fits(width: u32, height: u32) -> bool {
    let bytes = width as usize * height as usize * 4;
    bytes.div_ceil(3) * 4 + TEXT_ROOM <= MAX_TEXT
}

/// A pointer shape ready to send: its number, its picture and its hot spot. A large
/// shape's picture is smaller than the pointer on the PC (see `shape`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shape {
    pub id: u16,
    pub rgba: Rgba,
    /// The hot spot in `rgba`'s pixels, from its top left corner: the page draws the
    /// picture with this pixel where the `fast` packet's x, y say.
    pub hot_x: i32,
    pub hot_y: i32,
}

/// The shape as RGBA, made smaller by whole steps (a half, a third …) until its message
/// fits `MAX_TEXT`; the hot spot shrinks with it, to the smaller pixel that holds it. None
/// when `to_rgba` refuses it.
pub fn shape(id: u16, info: &ShapeInfo, bytes: &[u8]) -> Option<Shape> {
    let full = to_rgba(info, bytes)?;
    let mut step = 1;
    while !text_fits(full.width.div_ceil(step), full.height.div_ceil(step)) {
        step += 1;
    }
    let rgba = if step == 1 { full } else { scaled_down(&full, step) };
    let step = step as i32;
    Some(Shape { id, rgba, hot_x: info.hot_x / step, hot_y: info.hot_y / step })
}

/// Each block of `step` x `step` pixels becomes one, the mean of its pixels. Colours are
/// weighted by their alpha, so a clear pixel dims the block but doesn't darken it.
fn scaled_down(full: &Rgba, step: u32) -> Rgba {
    let (width, height) = (full.width.div_ceil(step), full.height.div_ceil(step));
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for block_y in 0..height {
        for block_x in 0..width {
            // R, G and B times alpha, then alpha; and how many pixels the block has.
            let mut sums = [0u64; 4];
            let mut count = 0u64;
            for y in block_y * step..((block_y + 1) * step).min(full.height) {
                for x in block_x * step..((block_x + 1) * step).min(full.width) {
                    let at = ((y * full.width + x) * 4) as usize;
                    let alpha = u64::from(full.pixels[at + 3]);
                    for channel in 0..3 {
                        sums[channel] += u64::from(full.pixels[at + channel]) * alpha;
                    }
                    sums[3] += alpha;
                    count += 1;
                }
            }
            // Rounded to the nearest; never past 255, as each sum is at most 255 times its divisor.
            let mean = |sum: u64, of: u64| if of == 0 { 0 } else { ((sum + of / 2) / of) as u8 };
            let alpha = sums[3];
            let [r, g, b] = [mean(sums[0], alpha), mean(sums[1], alpha), mean(sums[2], alpha)];
            pixels.extend_from_slice(&[r, g, b, mean(alpha, count)]);
        }
    }
    Rgba { width, height, pixels }
}

/// The `fast` packet's type for a pointer position.
const POINTER_PACKET: u8 = 1;

/// The `fast` packet for the pointer: type 1, visible, the shape's id, x and y; 8 bytes,
/// little-endian. x, y are the hot spot's place on the screen, in desktop pixels: where the
/// pointer points, not where its picture's corner is. The page puts the shape's `hx`, `hy`
/// there.
pub fn pointer_packet(visible: bool, shape_id: u16, x: i16, y: i16) -> [u8; 8] {
    let mut packet = [POINTER_PACKET, u8::from(visible), 0, 0, 0, 0, 0, 0];
    packet[2..4].copy_from_slice(&shape_id.to_le_bytes());
    packet[4..6].copy_from_slice(&x.to_le_bytes());
    packet[6..8].copy_from_slice(&y.to_le_bytes());
    packet
}

/// Decides when the pointer's place is worth a `fast` packet: when it moved, was shown or
/// hidden, or has a new shape since the last packet.
#[derive(Debug, Default)]
pub struct Tracker {
    /// The newest place: visible, x, y.
    last: Option<(bool, i16, i16)>,
    /// The newest shape's id.
    shape_id: u16,
    /// The shape id the last packet carried.
    sent_id: u16,
}

impl Tracker {
    /// The packet for the hot spot's place, or None when it says nothing new. A place past
    /// what 16 bits hold is kept at their ends.
    pub fn moved(&mut self, x: i32, y: i32, visible: bool) -> Option<[u8; 8]> {
        let clamp = |n: i32| n.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
        let place = (visible, clamp(x), clamp(y));
        if self.last == Some(place) && self.sent_id == self.shape_id {
            return None;
        }
        self.last = Some(place);
        self.again()
    }

    /// The pointer has a new shape: the next packet carries its id.
    pub fn set_shape(&mut self, id: u16) {
        self.shape_id = id;
    }

    /// The packet for the newest place and shape, whatever was sent before. `fast` never
    /// resends, so a pointer that stays still needs this now and then. None until a
    /// place is known.
    pub fn again(&mut self) -> Option<[u8; 8]> {
        let (visible, x, y) = self.last?;
        self.sent_id = self.shape_id;
        Some(pointer_packet(visible, self.shape_id, x, y))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLEAR: [u8; 4] = [0, 0, 0, 0];
    const BLACK: [u8; 4] = [0, 0, 0, 255];
    const WHITE: [u8; 4] = [255, 255, 255, 255];

    fn info(kind: ShapeKind, width: u32, height: u32, pitch: u32) -> ShapeInfo {
        ShapeInfo { kind, width, height, pitch, hot_x: 0, hot_y: 0 }
    }

    /// Pixel x, y of an RGBA picture.
    fn pixel(rgba: &Rgba, x: u32, y: u32) -> [u8; 4] {
        let at = ((y * rgba.width + x) * 4) as usize;
        rgba.pixels[at..at + 4].try_into().unwrap()
    }

    /// A monochrome shape of `rows` rows, one byte wide, from its two masks.
    fn monochrome(and: &[u8], xor: &[u8]) -> (ShapeInfo, Vec<u8>) {
        let bytes = [and, xor].concat();
        (info(ShapeKind::Monochrome, 8, bytes.len() as u32, 1), bytes)
    }

    #[test]
    fn monochrome_to_rgba() {
        // 8 x 2, two masks of two rows each, rows padded to 2 bytes with junk.
        // Row 0: AND 0000 1111, XOR 0101 0000: black, white, black, white, then clear.
        // Row 1: AND 1111 1111, XOR 0000 0000: all clear.
        let bytes = [0b0000_1111, 0xAA, 0xFF, 0xAA, 0b0101_0000, 0xAA, 0x00, 0xAA];
        let rgba = to_rgba(&info(ShapeKind::Monochrome, 8, 4, 2), &bytes).expect("a picture");
        assert_eq!((rgba.width, rgba.height, rgba.pixels.len()), (8, 2, 8 * 2 * 4));
        let row0: Vec<[u8; 4]> = (0..8).map(|x| pixel(&rgba, x, 0)).collect();
        assert_eq!(row0, [BLACK, WHITE, BLACK, WHITE, CLEAR, CLEAR, CLEAR, CLEAR]);
        assert!((0..8).all(|x| pixel(&rgba, x, 1) == CLEAR));
        // A width that isn't a whole byte reads only its own bits.
        let (mut shape, bytes) = monochrome(&[0x00], &[0xFF]);
        shape.width = 3;
        let rgba = to_rgba(&shape, &bytes).expect("a picture");
        assert_eq!((rgba.width, rgba.height), (3, 1));
        assert!((0..3).all(|x| pixel(&rgba, x, 0) == WHITE));
    }

    #[test]
    fn inverting_pixels_are_white_with_a_dark_edge() {
        // 8 x 4: AND 1 and XOR 1 at (2, 1) and at (7, 3), the corner; clear elsewhere.
        let (shape, bytes) =
            monochrome(&[0xFF, 0xFF, 0xFF, 0xFF], &[0b0000_0000, 0b0010_0000, 0b0000_0000, 0b0000_0001]);
        let rgba = to_rgba(&shape, &bytes).expect("a picture");
        assert_eq!(pixel(&rgba, 2, 1), WHITE);
        for (x, y) in [(1, 0), (2, 0), (3, 0), (1, 1), (3, 1), (1, 2), (2, 2), (3, 2)] {
            assert_eq!(pixel(&rgba, x, y), BLACK, "({x}, {y})");
        }
        for (x, y) in [(0, 0), (4, 1), (0, 3), (4, 3), (2, 3)] {
            assert_eq!(pixel(&rgba, x, y), CLEAR, "({x}, {y})");
        }
        // At the corner the edge stops at the picture's own edge.
        assert_eq!(pixel(&rgba, 7, 3), WHITE);
        for (x, y) in [(6, 2), (7, 2), (6, 3)] {
            assert_eq!(pixel(&rgba, x, y), BLACK, "({x}, {y})");
        }
    }

    #[test]
    fn color_keeps_alpha() {
        // 2 x 2, B G R A, rows padded to 12 bytes.
        let bytes = [
            10, 20, 30, 40, 1, 2, 3, 255, 9, 9, 9, 9, //
            0, 0, 0, 0, 200, 100, 50, 128, 9, 9, 9, 9,
        ];
        let rgba = to_rgba(&info(ShapeKind::Color, 2, 2, 12), &bytes).expect("a picture");
        assert_eq!(rgba.pixels, [30, 20, 10, 40, 3, 2, 1, 255, 0, 0, 0, 0, 50, 100, 200, 128]);
    }

    #[test]
    fn masked_color_inverts_where_the_mask_says() {
        // 4 x 3, B G R and a mask. Mask 0: the colour. Mask 0xFF: XOR, which inverts where
        // the colour isn't black and leaves the screen alone where it is.
        let replace = [10, 20, 30, 0x00];
        let invert = [0xFF, 0xFF, 0xFF, 0xFF];
        let keep = [0, 0, 0, 0xFF];
        let rows = [[replace, keep, keep, keep], [keep, invert, keep, keep], [keep, keep, keep, keep]];
        let bytes: Vec<u8> = rows.iter().flatten().flatten().copied().collect();
        let rgba = to_rgba(&info(ShapeKind::MaskedColor, 4, 3, 16), &bytes).expect("a picture");
        assert_eq!(pixel(&rgba, 1, 1), WHITE);
        // A painted pixel next to an inverting one keeps its colour; clear ones get the edge.
        assert_eq!(pixel(&rgba, 0, 0), [30, 20, 10, 255]);
        for (x, y) in [(1, 0), (2, 0), (0, 1), (2, 1), (0, 2), (1, 2), (2, 2)] {
            assert_eq!(pixel(&rgba, x, y), BLACK, "({x}, {y})");
        }
        for y in 0..3 {
            assert_eq!(pixel(&rgba, 3, y), CLEAR, "(3, {y})");
        }
    }

    #[test]
    fn a_short_buffer_is_refused() {
        // 4 x 4 colour with rows of 20 bytes: the last row needs only its 16.
        let shape = info(ShapeKind::Color, 4, 4, 20);
        assert!(to_rgba(&shape, &[0; 20 * 3 + 16]).is_some());
        assert!(to_rgba(&shape, &[0; 20 * 3 + 15]).is_none());
        assert!(shape_of(&shape, &[0; 20 * 3 + 15]).is_none());
        // Monochrome: both masks must be there.
        let shape = info(ShapeKind::Monochrome, 8, 4, 1);
        assert!(to_rgba(&shape, &[0; 4]).is_some());
        assert!(to_rgba(&shape, &[0; 3]).is_none());
        // Rows shorter than the width, no pixels, and two masks of unequal height.
        assert!(to_rgba(&info(ShapeKind::Color, 4, 1, 15), &[0; 64]).is_none());
        assert!(to_rgba(&info(ShapeKind::Monochrome, 9, 2, 1), &[0; 64]).is_none());
        assert!(to_rgba(&info(ShapeKind::Color, 0, 4, 16), &[0; 64]).is_none());
        assert!(to_rgba(&info(ShapeKind::Color, 4, 0, 16), &[0; 64]).is_none());
        assert!(to_rgba(&info(ShapeKind::Monochrome, 8, 1, 1), &[0; 64]).is_none());
        assert!(to_rgba(&info(ShapeKind::Monochrome, 8, 3, 1), &[0; 64]).is_none());
    }

    /// `shape` with id 1.
    fn shape_of(info: &ShapeInfo, bytes: &[u8]) -> Option<Shape> {
        shape(1, info, bytes)
    }

    #[test]
    fn a_large_shape_is_scaled_to_fit() {
        // 64 x 64 fits as it is.
        let small = info(ShapeKind::Color, 64, 64, 256);
        let kept = shape_of(&small, &vec![255; 256 * 64]).expect("a shape");
        assert_eq!((kept.id, kept.rgba.width, kept.rgba.height), (1, 64, 64));

        // 128 x 128 doesn't: its text would be about 87 KB. Halved, it is 64 x 64.
        // Column 0 opaque red, column 1 clear, so each pair of pixels mixes the two;
        // the colour stays red and only the alpha drops.
        let mut bytes = Vec::new();
        for _ in 0..128 {
            for x in 0..128 {
                bytes.extend_from_slice(if x % 2 == 0 { &[0, 0, 255, 255] } else { &[0, 0, 0, 0] });
            }
        }
        let large = ShapeInfo { hot_x: 31, hot_y: 17, ..info(ShapeKind::Color, 128, 128, 512) };
        let scaled = shape(7, &large, &bytes).expect("a shape");
        assert_eq!((scaled.id, scaled.rgba.width, scaled.rgba.height), (7, 64, 64));
        assert_eq!(scaled.rgba.pixels.len(), 64 * 64 * 4);
        assert_eq!((scaled.hot_x, scaled.hot_y), (15, 8));
        assert_eq!(pixel(&scaled.rgba, 0, 0), [255, 0, 0, 128]);
        assert_eq!(pixel(&scaled.rgba, 63, 63), [255, 0, 0, 128]);
        assert!(text_fits(64, 64));
        assert!(!text_fits(128, 128));

        // 256 x 256 needs a third: 86 x 86, the last block holding one column and row.
        let huge = ShapeInfo { hot_x: 30, hot_y: 30, ..info(ShapeKind::Color, 256, 256, 1024) };
        let scaled = shape_of(&huge, &vec![200; 1024 * 256]).expect("a shape");
        assert_eq!((scaled.rgba.width, scaled.rgba.height), (86, 86));
        assert_eq!((scaled.hot_x, scaled.hot_y), (10, 10));
        assert_eq!(pixel(&scaled.rgba, 85, 85), [200, 200, 200, 200]);
        assert!(text_fits(86, 86));
        assert!(!text_fits(128, 128));
    }

    #[test]
    fn the_tracker_sends_only_on_a_move() {
        let mut tracker = Tracker::default();
        assert_eq!(tracker.again(), None, "no place known yet");
        assert_eq!(tracker.moved(10, 20, true), Some(pointer_packet(true, 0, 10, 20)));
        assert_eq!(tracker.moved(10, 20, true), None);
        assert_eq!(tracker.moved(11, 20, true), Some(pointer_packet(true, 0, 11, 20)));
        // Hidden is news too.
        assert_eq!(tracker.moved(11, 20, false), Some(pointer_packet(false, 0, 11, 20)));
        assert_eq!(tracker.moved(11, 20, false), None);
        // A new shape where the pointer is: the next report says so even without a move.
        tracker.set_shape(3);
        assert_eq!(tracker.moved(11, 20, false), Some(pointer_packet(false, 3, 11, 20)));
        tracker.set_shape(3);
        assert_eq!(tracker.moved(11, 20, false), None);
        // A place past what 16 bits hold is kept at their ends.
        assert_eq!(tracker.moved(40_000, -40_000, true), Some(pointer_packet(true, 3, i16::MAX, i16::MIN)));
        // The newest packet again, for a pointer that stays still: `fast` never resends.
        assert_eq!(tracker.again(), Some(pointer_packet(true, 3, i16::MAX, i16::MIN)));
        tracker.set_shape(4);
        assert_eq!(tracker.again(), Some(pointer_packet(true, 4, i16::MAX, i16::MIN)));
        assert_eq!(tracker.moved(40_000, -40_000, true), None, "`again` sent it");
    }

    #[test]
    fn the_fast_packet_layout() {
        // Type 1, visible, shape id, x, y; little-endian.
        assert_eq!(pointer_packet(true, 0, 820, 360), [1, 1, 0, 0, 0x34, 0x03, 0x68, 0x01]);
        assert_eq!(pointer_packet(true, 0, 640, 540), [1, 1, 0, 0, 0x80, 0x02, 0x1c, 0x02]);
        assert_eq!(pointer_packet(false, 0x0102, -1, -2), [1, 0, 0x02, 0x01, 0xff, 0xff, 0xfe, 0xff]);
    }
}
