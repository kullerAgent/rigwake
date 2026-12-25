//! A QR code maker for the pairing program (full access, build step 2, Part K): byte mode, error
//! correction level M, versions 1 to 12, by the rules of ISO/IEC 18004. Written from the
//! standard's rules. Pure: it makes the squares, and the pairing window (`local/qrwin.rs`) draws
//! them.
//!
//! The steps, each as the standard sets it out: the text's bits (the mode, the count, the bytes,
//! the end and the pad words); the words cut into blocks and each block's error words
//! (Reed-Solomon over GF(256) with the polynomial 0x11D); the blocks woven together; the fixed
//! patterns; the bits laid in from the bottom right, two columns at a time; then each of the eight
//! masks tried with the format bits that name it, and the one with the lowest penalty kept.
//!
//! A code holds the pairing's key in its squares, so its bytes are wiped when it is dropped, and so
//! are the words it was made from.

use crate::crypto;

/// The largest version made: 65 squares a side, 287 bytes at level M.
pub const MOST_VERSION: u8 = 12;
/// The light border round the code, in squares, as the standard asks.
pub const QUIET: usize = 4;

/// How the words of one version are cut at level M: each block's error words, and the two groups
/// as (blocks, data words in each).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Blocks {
    pub ec: usize,
    pub groups: [(usize, usize); 2],
}

impl Blocks {
    /// The data words of all blocks.
    fn data_words(&self) -> usize {
        self.groups.iter().map(|&(count, data)| count * data).sum()
    }

    /// Every word: the data words and each block's error words.
    fn all_words(&self) -> usize {
        self.groups.iter().map(|&(count, data)| count * (data + self.ec)).sum()
    }
}

const fn blocks_of(ec: usize, first: (usize, usize), second: (usize, usize)) -> Blocks {
    Blocks { ec, groups: [first, second] }
}

/// The standard's table for level M, versions 1 to 12.
pub const LEVEL_M: [Blocks; 12] = [
    blocks_of(10, (1, 16), (0, 0)),
    blocks_of(16, (1, 28), (0, 0)),
    blocks_of(26, (1, 44), (0, 0)),
    blocks_of(18, (2, 32), (0, 0)),
    blocks_of(24, (2, 43), (0, 0)),
    blocks_of(16, (4, 27), (0, 0)),
    blocks_of(18, (4, 31), (0, 0)),
    blocks_of(22, (2, 38), (2, 39)),
    blocks_of(22, (3, 36), (2, 37)),
    blocks_of(26, (4, 43), (1, 44)),
    blocks_of(30, (1, 50), (4, 51)),
    blocks_of(22, (6, 36), (2, 37)),
];

/// The rows and columns of the alignment patterns' centres, the standard's table.
const CENTRES: [&[usize]; 12] = [
    &[],
    &[6, 18],
    &[6, 22],
    &[6, 26],
    &[6, 30],
    &[6, 34],
    &[6, 22, 38],
    &[6, 24, 42],
    &[6, 26, 46],
    &[6, 28, 50],
    &[6, 30, 54],
    &[6, 32, 58],
];

/// Level M's two bits in the format bits.
const LEVEL_M_BITS: u16 = 0b00;
/// The format bits' code: its generator, and the pattern laid over all 15 bits.
const FORMAT_GENERATOR: u16 = 0x537;
const FORMAT_PATTERN: u16 = 0x5412;
/// The version bits' generator.
const VERSION_GENERATOR: u32 = 0x1f25;
/// GF(256)'s polynomial: x^8 + x^4 + x^3 + x^2 + 1.
const FIELD_POLYNOMIAL: u16 = 0x11d;
/// Byte mode's four bits.
const BYTE_MODE: u32 = 0b0100;
/// The pad words, in turn.
const PADS: [u8; 2] = [0xec, 0x11];
/// The finder's look in a line: dark, light, three dark, light, dark, then four light.
const LOOK: [bool; 11] = [true, false, true, true, true, false, true, false, false, false, false];

/// A made code: its squares, without the quiet border.
pub struct Code {
    grid: Grid,
    version: u8,
    mask: u8,
}

impl Code {
    /// The squares on a side.
    pub fn size(&self) -> usize {
        self.grid.size
    }

    pub fn version(&self) -> u8 {
        self.version
    }

    pub fn mask(&self) -> u8 {
        self.mask
    }

    /// Whether the square at column `x`, row `y` is dark. Outside the code (the quiet border) is light.
    pub fn dark(&self, x: usize, y: usize) -> bool {
        x < self.grid.size && y < self.grid.size && self.grid.at(x, y)
    }
}

/// The squares on a side of a version.
pub fn side(version: u8) -> usize {
    17 + 4 * usize::from(version)
}

fn blocks(version: u8) -> Blocks {
    LEVEL_M[usize::from(version) - 1]
}

/// The count's bits in byte mode: 8 up to version 9, 16 from version 10.
fn count_bits(version: u8) -> usize {
    if version <= 9 { 8 } else { 16 }
}

/// The most bytes a version holds at level M.
pub fn capacity(version: u8) -> usize {
    (blocks(version).data_words() * 8 - 4 - count_bits(version)) / 8
}

/// The smallest version that holds `length` bytes at level M, or None past version 12.
pub fn version_for(length: usize) -> Option<u8> {
    (1..=MOST_VERSION).find(|&version| length <= capacity(version))
}

/// The 15 format bits for level M and a mask: the five bits, their ten check bits, and the pattern
/// laid over them.
pub fn format_bits(mask: u8) -> u16 {
    let data = (LEVEL_M_BITS << 3) | u16::from(mask & 7);
    let mut rest = data << 10;
    for bit in (10..15).rev() {
        if rest >> bit & 1 == 1 {
            rest ^= FORMAT_GENERATOR << (bit - 10);
        }
    }
    ((data << 10) | rest) ^ FORMAT_PATTERN
}

/// The 18 version bits: the version's six bits and their twelve check bits.
pub fn version_bits(version: u8) -> u32 {
    let data = u32::from(version);
    let mut rest = data << 12;
    for bit in (12..18).rev() {
        if rest >> bit & 1 == 1 {
            rest ^= VERSION_GENERATOR << (bit - 12);
        }
    }
    (data << 12) | rest
}

/// GF(256): the powers of its root 2, and the power each number is.
struct Field {
    power: [u8; 255],
    log: [u8; 256],
}

const fn field() -> Field {
    let mut power = [0u8; 255];
    let mut log = [0u8; 256];
    let mut value: u16 = 1;
    let mut at = 0;
    while at < 255 {
        power[at] = value as u8;
        log[value as usize] = at as u8;
        value <<= 1;
        if value & 0x100 != 0 {
            value ^= FIELD_POLYNOMIAL;
        }
        at += 1;
    }
    Field { power, log }
}

static GF: Field = field();

/// Two numbers multiplied in GF(256).
fn times(a: u8, b: u8) -> u8 {
    if a == 0 || b == 0 {
        return 0;
    }
    GF.power[(usize::from(GF.log[usize::from(a)]) + usize::from(GF.log[usize::from(b)])) % 255]
}

/// The generator for `n` error words, highest power first: (x - 1)(x - 2)(x - 4)... to n factors.
pub fn generator(n: usize) -> Vec<u8> {
    let mut product = vec![1u8];
    for at in 0..n {
        let root = GF.power[at % 255];
        let mut next = vec![0u8; product.len() + 1];
        for (place, &coefficient) in product.iter().enumerate() {
            next[place] ^= coefficient;
            next[place + 1] ^= times(coefficient, root);
        }
        product = next;
    }
    product
}

/// A block's `n` error words: what is left when the data, moved up by n places, is divided by the
/// generator.
pub fn error_words(data: &[u8], n: usize) -> Vec<u8> {
    let generator = generator(n);
    let mut left = vec![0u8; n];
    for &word in data {
        let factor = word ^ left.first().copied().unwrap_or(0);
        left.rotate_left(1.min(n));
        if let Some(last) = left.last_mut() {
            *last = 0;
        }
        for (place, slot) in left.iter_mut().enumerate() {
            *slot ^= times(generator[place + 1], factor);
        }
    }
    left
}

/// Bits written from the top, into bytes.
struct Bits {
    bytes: Vec<u8>,
    length: usize,
}

impl Bits {
    fn push(&mut self, value: u32, count: usize) {
        for at in (0..count).rev() {
            if self.length % 8 == 0 {
                self.bytes.push(0);
            }
            if value >> at & 1 == 1 {
                if let Some(last) = self.bytes.last_mut() {
                    *last |= 0x80 >> (self.length % 8);
                }
            }
            self.length += 1;
        }
    }
}

/// The text's data words at `version`: byte mode, the count, the bytes, the end (up to four 0 bits),
/// 0 bits to the next whole byte, then the pad words in turn. The text must fit the version.
pub fn data_words(text: &[u8], version: u8) -> Vec<u8> {
    let room = blocks(version).data_words();
    let mut bits = Bits { bytes: Vec::with_capacity(room), length: 0 };
    bits.push(BYTE_MODE, 4);
    bits.push(text.len() as u32, count_bits(version));
    for &byte in text {
        bits.push(u32::from(byte), 8);
    }
    let end = (room * 8).saturating_sub(bits.length).min(4);
    bits.push(0, end);
    let mut words = bits.bytes;
    for pad in PADS.iter().cycle() {
        if words.len() >= room {
            break;
        }
        words.push(*pad);
    }
    words
}

/// Every word in the order it is laid in: the data words cut into blocks, woven a word of each
/// block at a time, then the blocks' error words woven the same way.
fn woven(data: &[u8], version: u8) -> Vec<u8> {
    let blocks = blocks(version);
    let mut pieces: Vec<(&[u8], Vec<u8>)> = Vec::new();
    let mut at = 0;
    for (count, length) in blocks.groups {
        for _ in 0..count {
            let piece = &data[at..at + length];
            at += length;
            pieces.push((piece, error_words(piece, blocks.ec)));
        }
    }
    let longest = blocks.groups.iter().map(|&(_, length)| length).max().unwrap_or(0);
    let mut words = Vec::with_capacity(blocks.all_words());
    for place in 0..longest {
        for (piece, _) in &pieces {
            if let Some(&word) = piece.get(place) {
                words.push(word);
            }
        }
    }
    for place in 0..blocks.ec {
        for (_, error) in &pieces {
            words.push(error[place]);
        }
    }
    for (_, error) in &mut pieces {
        crypto::wipe(error);
    }
    words
}

/// The squares while they are made: dark or light, and whether a fixed pattern holds the square.
/// Its squares are wiped when it is dropped.
#[derive(Clone)]
struct Grid {
    size: usize,
    dark: Vec<u8>,
    fixed: Vec<bool>,
}

impl Drop for Grid {
    fn drop(&mut self) {
        crypto::wipe(&mut self.dark);
    }
}

impl Grid {
    fn new(version: u8) -> Grid {
        let size = side(version);
        Grid { size, dark: vec![0; size * size], fixed: vec![false; size * size] }
    }

    /// A square of a fixed pattern.
    fn set(&mut self, x: usize, y: usize, dark: bool) {
        let at = y * self.size + x;
        self.dark[at] = u8::from(dark);
        self.fixed[at] = true;
    }

    fn at(&self, x: usize, y: usize) -> bool {
        self.dark[y * self.size + x] != 0
    }
}

/// A version's fixed patterns: the three finders with their light edges, the timing lines, the
/// alignment patterns, the format bits' squares with the one dark square, and the version bits.
fn fixed(version: u8) -> Grid {
    let mut grid = Grid::new(version);
    let n = grid.size;
    for (left, top) in [(0, 0), (n - 7, 0), (0, n - 7)] {
        for dy in -1i64..=7 {
            for dx in -1i64..=7 {
                let (x, y) = (left as i64 + dx, top as i64 + dy);
                if x < 0 || y < 0 || x >= n as i64 || y >= n as i64 {
                    continue;
                }
                // How far from the middle: 0 and 1 the dark middle, 2 the light ring, 3 the dark
                // ring, 4 the light edge.
                let ring = (dx - 3).abs().max((dy - 3).abs());
                grid.set(x as usize, y as usize, ring != 2 && ring != 4);
            }
        }
    }
    for k in 8..n - 8 {
        grid.set(k, 6, k % 2 == 0);
        grid.set(6, k, k % 2 == 0);
    }
    let centres = CENTRES[usize::from(version) - 1];
    let last = centres.last().copied().unwrap_or(0);
    for &cx in centres {
        for &cy in centres {
            if (cx == 6 && cy == 6) || (cx == 6 && cy == last) || (cx == last && cy == 6) {
                continue;
            }
            for dy in 0..5usize {
                for dx in 0..5usize {
                    let ring = dx.abs_diff(2).max(dy.abs_diff(2));
                    grid.set(cx + dx - 2, cy + dy - 2, ring != 1);
                }
            }
        }
    }
    draw_format(&mut grid, 0);
    draw_version(&mut grid, version);
    grid
}

/// Both copies of the format bits, and the dark square beside the lower one.
fn draw_format(grid: &mut Grid, bits: u16) {
    let n = grid.size;
    let bit = |at: usize| bits >> at & 1 == 1;
    for at in 0..=5 {
        grid.set(8, at, bit(at));
    }
    grid.set(8, 7, bit(6));
    grid.set(8, 8, bit(7));
    grid.set(7, 8, bit(8));
    for at in 9..15 {
        grid.set(14 - at, 8, bit(at));
    }
    for at in 0..8 {
        grid.set(n - 1 - at, 8, bit(at));
    }
    for at in 8..15 {
        grid.set(8, n - 15 + at, bit(at));
    }
    grid.set(8, n - 8, true);
}

/// Both copies of the version bits, from version 7.
fn draw_version(grid: &mut Grid, version: u8) {
    if version < 7 {
        return;
    }
    let n = grid.size;
    let bits = version_bits(version);
    for at in 0..18 {
        let dark = bits >> at & 1 == 1;
        let (a, b) = (n - 11 + at % 3, at / 3);
        grid.set(a, b, dark);
        grid.set(b, a, dark);
    }
}

/// The words' bits laid into every square no fixed pattern holds: from the bottom right, two
/// columns at a time, up the first pair, down the next and so on, the timing column passed over.
/// The squares left over (the remainder bits) stay light.
fn place(grid: &mut Grid, words: &[u8]) {
    let n = grid.size;
    let bits = words.len() * 8;
    let mut next = 0;
    let mut upward = true;
    let mut right = n - 1;
    loop {
        for step in 0..n {
            let y = if upward { n - 1 - step } else { step };
            for x in [right, right - 1] {
                let at = y * n + x;
                if grid.fixed[at] {
                    continue;
                }
                let dark = next < bits && words[next / 8] >> (7 - next % 8) & 1 == 1;
                grid.dark[at] = u8::from(dark);
                next += 1;
            }
        }
        if right == 1 {
            break;
        }
        upward = !upward;
        right -= 2;
        if right == 6 {
            right = 5;
        }
    }
}

/// Whether a mask turns the square at row `i`, column `j` over: the standard's eight rules.
fn turns(mask: u8, i: usize, j: usize) -> bool {
    match mask {
        0 => (i + j) % 2 == 0,
        1 => i % 2 == 0,
        2 => j % 3 == 0,
        3 => (i + j) % 3 == 0,
        4 => (i / 2 + j / 3) % 2 == 0,
        5 => (i * j) % 2 + (i * j) % 3 == 0,
        6 => ((i * j) % 2 + (i * j) % 3) % 2 == 0,
        _ => ((i + j) % 2 + (i * j) % 3) % 2 == 0,
    }
}

/// The squares with a mask laid over every square no fixed pattern holds, and the format bits that
/// name it.
fn masked(base: &Grid, mask: u8) -> Grid {
    let mut grid = base.clone();
    let n = grid.size;
    for y in 0..n {
        for x in 0..n {
            let at = y * n + x;
            if !grid.fixed[at] && turns(mask, y, x) {
                grid.dark[at] ^= 1;
            }
        }
    }
    draw_format(&mut grid, format_bits(mask));
    grid
}

/// A line's penalty for its runs: 3 for five of one colour in a row, and 1 more for each one past.
fn run_score(run: usize) -> u32 {
    if run >= 5 { (run - 2) as u32 } else { 0 }
}

/// The standard's penalty for a code of `size` squares a side, its squares read through `dark`:
/// runs of five or more in a row or a column, 2 by 2 blocks of one colour, the finder's look in a
/// row or a column with four light squares before or after it (inside the code), and how far the
/// dark squares are from half.
pub fn penalty(size: usize, dark: &dyn Fn(usize, usize) -> bool) -> u32 {
    let mut score = 0u32;
    for line in 0..size {
        for across in [true, false] {
            let at = |k: usize| if across { dark(k, line) } else { dark(line, k) };
            let mut run = 1;
            for k in 1..size {
                if at(k) == at(k - 1) {
                    run += 1;
                } else {
                    score += run_score(run);
                    run = 1;
                }
            }
            score += run_score(run);
            if size >= LOOK.len() {
                for k in 0..=size - LOOK.len() {
                    let forward = (0..LOOK.len()).all(|m| at(k + m) == LOOK[m]);
                    let backward = (0..LOOK.len()).all(|m| at(k + m) == LOOK[LOOK.len() - 1 - m]);
                    score += 40 * (u32::from(forward) + u32::from(backward));
                }
            }
        }
    }
    for y in 0..size.saturating_sub(1) {
        for x in 0..size - 1 {
            let colour = dark(x, y);
            if dark(x + 1, y) == colour && dark(x, y + 1) == colour && dark(x + 1, y + 1) == colour {
                score += 3;
            }
        }
    }
    let total = (size * size) as u64;
    if total > 0 {
        let darks = (0..size).map(|y| (0..size).filter(|&x| dark(x, y)).count() as u64).sum::<u64>();
        score += 10 * ((20 * darks).abs_diff(10 * total) / total) as u32;
    }
    score
}

/// The code for `text`: byte mode, level M, the smallest version that holds it, and the mask with
/// the lowest penalty (the first such, in the masks' order). None past 287 bytes.
pub fn make(text: &[u8]) -> Option<Code> {
    made(text, None)
}

/// The same code with the mask given, 0 to 7.
pub fn make_with_mask(text: &[u8], mask: u8) -> Option<Code> {
    if mask > 7 {
        return None;
    }
    made(text, Some(mask))
}

fn made(text: &[u8], mask: Option<u8>) -> Option<Code> {
    let version = version_for(text.len())?;
    let mut data = data_words(text, version);
    let mut words = woven(&data, version);
    crypto::wipe(&mut data);
    let mut base = fixed(version);
    place(&mut base, &words);
    crypto::wipe(&mut words);
    let mask = mask.unwrap_or_else(|| lowest(&base));
    Some(Code { grid: masked(&base, mask), version, mask })
}

/// The first mask with the lowest penalty.
fn lowest(base: &Grid) -> u8 {
    let mut best = (u32::MAX, 0);
    for mask in 0..8 {
        let tried = masked(base, mask);
        let score = penalty(tried.size, &|x, y| tried.at(x, y));
        if score < best.0 {
            best = (score, mask);
        }
    }
    best.1
}

/// The squares a version's fixed patterns leave free.
pub fn free_squares(version: u8) -> usize {
    fixed(version).fixed.iter().filter(|&&held| !held).count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    /// A text of `length` bytes, the same for the same seed.
    fn text_of(length: usize, seed: u32) -> Vec<u8> {
        const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_:";
        let mut state = seed.wrapping_mul(2_654_435_761).wrapping_add(1);
        (0..length)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                ALPHABET[state as usize % ALPHABET.len()]
            })
            .collect()
    }

    /// The format and version bits as they sit in the code, read back by the standard's places.
    fn format_at_top_left(code: &Code) -> u16 {
        let mut bits = 0u16;
        // Bits 14 to 9 along row 8 from column 0, bit 8 at column 7, bit 7 at column 8; bit 6 at
        // row 7 of column 8, bits 5 to 0 up column 8 from row 5 to row 0.
        let places = [(0, 8), (1, 8), (2, 8), (3, 8), (4, 8), (5, 8), (7, 8), (8, 8), (8, 7), (8, 5), (8, 4), (8, 3), (8, 2), (8, 1), (8, 0)];
        for (x, y) in places {
            bits = bits << 1 | u16::from(code.dark(x, y));
        }
        bits
    }

    fn format_at_the_other_two(code: &Code) -> u16 {
        let n = code.size();
        let mut bits = 0u16;
        // Bits 14 to 8 up column 8 from the bottom row, then bits 7 to 0 along row 8 to the right edge.
        let mut places: Vec<(usize, usize)> = (0..7).map(|k| (8, n - 1 - k)).collect();
        places.extend((0..8).map(|k| (n - 8 + k, 8)));
        for (x, y) in places {
            bits = bits << 1 | u16::from(code.dark(x, y));
        }
        bits
    }

    /// Bit i of the version at row i / 3, column size - 11 + i % 3 in the top right block, and at the
    /// mirror place in the bottom left one.
    fn version_at(code: &Code, top_right: bool) -> u32 {
        let n = code.size();
        (0..18).fold(0, |bits, i| {
            let (a, b) = (n - 11 + i % 3, i / 3);
            let (x, y) = if top_right { (a, b) } else { (b, a) };
            bits | u32::from(code.dark(x, y)) << i
        })
    }

    #[test]
    fn the_error_words_match_a_case_worked_by_hand() {
        // Two error words: g(x) = (x - 1)(x - 2) = x^2 + 3x + 2 in GF(256).
        assert_eq!(generator(2), [1, 3, 2]);
        // x^2 divided by g leaves 3x + 2.
        assert_eq!(error_words(&[1], 2), [3, 2]);
        // 0x40 0x16, worked by hand: 0x40 * 3 = 0xc0, 0x16 ^ 0xc0 = 0xd6, 0x40 * 2 = 0x80; then
        // 0xd6 * 2 = 0x1ac ^ 0x11d = 0xb1, 0xd6 * 3 = 0xb1 ^ 0xd6 = 0x67, 0x80 ^ 0x67 = 0xe7.
        assert_eq!(error_words(&[0x40, 0x16], 2), [0xe7, 0xb1]);
        // The standard's generator for 10 error words, as powers of its root:
        // x^10 + a^251 x^9 + a^67 x^8 + a^46 x^7 + a^61 x^6 + a^118 x^5 + a^70 x^4 + a^64 x^3 +
        // a^94 x^2 + a^32 x + a^45.
        let powers = [0u32, 251, 67, 46, 61, 118, 70, 64, 94, 32, 45];
        let mut root = [1u8; 256];
        for at in 1..256 {
            let doubled = u16::from(root[at - 1]) << 1;
            root[at] = (if doubled & 0x100 != 0 { doubled ^ 0x11d } else { doubled }) as u8;
        }
        let expected: Vec<u8> = powers.iter().map(|&p| root[p as usize]).collect();
        assert_eq!(generator(10), expected);
        // The standard's worked example of a 1-M code: its 16 data words and its 10 error words.
        let data = [0x10, 0x20, 0x0c, 0x56, 0x61, 0x80, 0xec, 0x11, 0xec, 0x11, 0xec, 0x11, 0xec, 0x11, 0xec, 0x11];
        assert_eq!(error_words(&data, 10), [0xa5, 0x24, 0xd4, 0xc1, 0xed, 0x36, 0xc7, 0x87, 0x2c, 0x55]);
        // One byte, "a", in byte mode at 1-M, worked by hand: 0100, the count 00000001, the byte
        // 01100001, the end 0000; then 0x40 0x16 0x10 and the pad words 0xec 0x11 in turn to 16.
        assert_eq!(data_words(b"a", 1), [0x40, 0x16, 0x10, 0xec, 0x11, 0xec, 0x11, 0xec, 0x11, 0xec, 0x11, 0xec, 0x11, 0xec, 0x11, 0xec]);
        // From version 10 the count has 16 bits.
        let long = data_words(&[0x61; 200], 10);
        assert_eq!(&long[..4], [0x40, 0x0c, 0x86, 0x16]);
        assert_eq!(long.len(), 216);
    }

    #[test]
    fn the_format_and_version_bits_match_the_standards_tables() {
        // Level M, masks 0 to 7.
        let format = [0x5412, 0x5125, 0x5e7c, 0x5b4b, 0x45f9, 0x40ce, 0x4f97, 0x4aa0];
        for (mask, bits) in format.iter().enumerate() {
            assert_eq!(format_bits(mask as u8), *bits, "mask {mask}");
        }
        // Versions 7 to 12.
        let version = [0x07c94, 0x085bc, 0x09a99, 0x0a4d3, 0x0bbf6, 0x0c762];
        for (at, bits) in version.iter().enumerate() {
            assert_eq!(version_bits(at as u8 + 7), *bits, "version {}", at + 7);
        }
        // The blocks at level M: each version's words in all, and the bytes it holds.
        let totals = [26, 44, 70, 100, 134, 172, 196, 242, 292, 346, 404, 466];
        let capacities = [14, 26, 42, 62, 84, 106, 122, 152, 180, 213, 251, 287];
        for version in 1..=MOST_VERSION {
            let blocks = LEVEL_M[usize::from(version) - 1];
            let words: usize = blocks.groups.iter().map(|&(count, data)| count * (data + blocks.ec)).sum();
            assert_eq!(words, totals[usize::from(version) - 1], "version {version}");
            assert_eq!(capacity(version), capacities[usize::from(version) - 1], "version {version}");
            // The squares the fixed patterns leave free hold every word, and the remainder bits:
            // 7 for versions 2 to 6, none for the others here.
            let remainder = if (2..=6).contains(&version) { 7 } else { 0 };
            assert_eq!(free_squares(version), words * 8 + remainder, "version {version}");
            // A group's blocks differ by one data word at most, the longer ones last.
            let [(_, first), (second_count, second)] = blocks.groups;
            assert!(second_count == 0 || second == first + 1, "version {version}");
        }
    }

    #[test]
    fn a_text_of_179_characters_fits_version_9_at_level_m() {
        let vectors: Value = serde_json::from_str(include_str!("../../screen-vectors.json")).unwrap();
        // The first two are in exactly the form the pairing program writes (the third has its fields
        // in another order, with spaces).
        for entry in &vectors["pairing"].as_array().unwrap()[..2] {
            let text = entry["code"].as_str().unwrap();
            assert_eq!(text.len(), 179);
            let code = make(text.as_bytes()).expect("a code");
            assert_eq!((code.version(), code.size()), (9, 53));
        }
        assert_eq!(version_for(179), Some(9));
        assert_eq!(version_for(180), Some(9));
        assert_eq!(version_for(181), Some(10));
        assert_eq!(version_for(0), Some(1));
        assert_eq!(version_for(14), Some(1));
        assert_eq!(version_for(15), Some(2));
        assert_eq!(version_for(287), Some(12));
        assert_eq!(version_for(288), None);
        assert!(make(&[0x61; 288]).is_none());
        assert_eq!(make(&[0x61; 287]).map(|code| code.size()), Some(65));
    }

    #[test]
    fn every_fixed_pattern_sits_where_the_standard_puts_it() {
        for (version, length) in [(1u8, 10usize), (2, 20), (6, 100), (7, 120), (9, 179), (10, 200), (12, 280)] {
            let code = make(&text_of(length, u32::from(version))).expect("a code");
            assert_eq!(code.version(), version);
            let n = code.size();
            assert_eq!(n, side(version));
            // The three finders: a dark ring, a light ring and a dark 3 by 3 middle, each with a
            // light edge on its inner sides.
            for (left, top) in [(0, 0), (n - 7, 0), (0, n - 7)] {
                for dy in 0..7 {
                    for dx in 0..7 {
                        let ring = dx.min(dy).min(6 - dx).min(6 - dy);
                        assert_eq!(code.dark(left + dx, top + dy), ring != 1, "version {version} finder at {left},{top}: {dx},{dy}");
                    }
                }
            }
            for k in 0..8 {
                for (x, y) in [(7, k), (k, 7), (n - 8, k), (n - 1 - k, 7), (7, n - 1 - k), (k, n - 8)] {
                    assert!(!code.dark(x, y), "version {version}: the finders' light edge at {x},{y}");
                }
            }
            // The timing lines on row 6 and column 6: dark at even places.
            for k in 8..n - 8 {
                assert_eq!(code.dark(k, 6), k % 2 == 0, "version {version} timing row at {k}");
                assert_eq!(code.dark(6, k), k % 2 == 0, "version {version} timing column at {k}");
            }
            // The alignment patterns: a dark ring, a light ring and a dark middle, at the standard's
            // centres, but not where a finder is.
            let centres: &[usize] = match version {
                1 => &[],
                2 => &[6, 18],
                6 => &[6, 34],
                7 => &[6, 22, 38],
                9 => &[6, 26, 46],
                10 => &[6, 28, 50],
                _ => &[6, 32, 58],
            };
            let last = centres.last().copied().unwrap_or(0);
            for &cx in centres {
                for &cy in centres {
                    if (cx == 6 && cy == 6) || (cx == 6 && cy == last) || (cx == last && cy == 6) {
                        continue;
                    }
                    for dy in 0..5 {
                        for dx in 0..5 {
                            let ring = dx.min(dy).min(4 - dx).min(4 - dy);
                            assert_eq!(code.dark(cx + dx - 2, cy + dy - 2), ring != 1, "version {version} alignment at {cx},{cy}: {dx},{dy}");
                        }
                    }
                }
            }
            // The one dark square beside the lower format bits.
            assert!(code.dark(8, 4 * usize::from(version) + 9), "version {version}: the dark square");
            // Both copies of the format bits, for the mask the code took.
            assert_eq!(format_at_top_left(&code), format_bits(code.mask()), "version {version}");
            assert_eq!(format_at_the_other_two(&code), format_bits(code.mask()), "version {version}");
            // Both copies of the version bits from version 7.
            if version >= 7 {
                assert_eq!(version_at(&code, true), version_bits(version), "version {version}");
                assert_eq!(version_at(&code, false), version_bits(version), "version {version}");
            }
            // The quiet border is light.
            assert!(!code.dark(n, 0) && !code.dark(0, n) && !code.dark(n + QUIET, n + QUIET));
        }
    }

    #[test]
    fn the_mask_with_the_lowest_penalty_is_taken() {
        // The penalty, worked by hand. 5 by 5, all light: 10 lines of 5 (3 each), 16 blocks of 2 by 2
        // (3 each), no room for the finder's look, and no dark square (10 for each 5 % from half).
        assert_eq!(penalty(5, &|_, _| false), 30 + 48 + 100);
        // 11 by 11, light but for row 0, which is the finder's look 1:1:3:1:1 with 4 light after it.
        let row: [bool; 11] = [true, false, true, true, true, false, true, false, false, false, false];
        let dark = move |x: usize, y: usize| y == 0 && row[x];
        // Lines: rows 1 to 10 at 9 each; the 5 columns dark at the top at 8, the other 6 at 9.
        // Blocks: 9 pairs of light rows at 10 each, and 3 at the top right, at 3 each. One finder's
        // look at 40. 5 dark of 121: 9 steps of 5 % from half, at 10 each.
        assert_eq!(penalty(11, &dark), (90 + 40 + 54) + (90 + 3) * 3 + 40 + 90);
        // The same look turned the other way, down a column, counts too.
        let turned = move |x: usize, y: usize| x == 0 && row[10 - y];
        assert_eq!(penalty(11, &turned), (90 + 40 + 54) + (90 + 3) * 3 + 40 + 90);
        // A made code takes the first of the masks with the lowest penalty.
        for (length, seed) in [(5usize, 1u32), (40, 2), (100, 3), (179, 4), (179, 5), (250, 6)] {
            let text = text_of(length, seed);
            let code = make(&text).expect("a code");
            let scores: Vec<u32> = (0..8)
                .map(|mask| {
                    let tried = make_with_mask(&text, mask).expect("a code");
                    assert_eq!(tried.mask(), mask);
                    penalty(tried.size(), &|x, y| tried.dark(x, y))
                })
                .collect();
            let lowest = *scores.iter().min().unwrap();
            let first = scores.iter().position(|&score| score == lowest).unwrap() as u8;
            assert_eq!(code.mask(), first, "{length} bytes: {scores:?}");
            // And it is that mask's code, square for square.
            let same = make_with_mask(&text, first).unwrap();
            assert!((0..code.size()).all(|y| (0..code.size()).all(|x| code.dark(x, y) == same.dark(x, y))));
        }
        assert!(make_with_mask(b"a", 8).is_none());
    }

    /// The squares across the two programs (Part K's cross check). Only `wake\tools\screen.ps1 test`
    /// sets RIGWAKE_SCREEN_CROSS_DIR, after a test in RigWake Setup's test project wrote throwaway
    /// texts and the squares its QR library makes for each, quiet border included, to qr-cross.json.
    /// Without the variable this does nothing.
    #[test]
    fn the_squares_match_setups_qr_library() {
        let Some(folder) = std::env::var_os("RIGWAKE_SCREEN_CROSS_DIR") else {
            return;
        };
        let path = std::path::PathBuf::from(folder).join("qr-cross.json");
        let samples: Value = serde_json::from_str(&std::fs::read_to_string(path).expect("Setup's qr-cross.json")).unwrap();
        let samples = samples.as_array().expect("a list");
        assert!(samples.len() >= 10, "too few samples");
        let mut versions = std::collections::BTreeSet::new();
        for (at, sample) in samples.iter().enumerate() {
            let text = sample["text"].as_str().unwrap();
            let rows: Vec<&str> = sample["rows"].as_array().unwrap().iter().map(|row| row.as_str().unwrap()).collect();
            let code = make(text.as_bytes()).expect("a code");
            versions.insert(code.version());
            let side = code.size() + 2 * QUIET;
            assert_eq!(rows.len(), side, "sample {at}: the sides differ");
            for (y, row) in rows.iter().enumerate() {
                assert_eq!(row.len(), side, "sample {at}: row {y}'s length");
                for (x, square) in row.bytes().enumerate() {
                    // Compared without printing the text, though it is throwaway.
                    let ours = code.dark(x.wrapping_sub(QUIET), y.wrapping_sub(QUIET));
                    assert!(ours == (square == b'1'), "sample {at} (version {}, mask {}): the squares differ at {x},{y}", code.version(), code.mask());
                }
            }
        }
        assert!(versions.len() >= 6, "too few versions: {versions:?}");
    }
}
