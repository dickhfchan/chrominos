//! QR codes (ISO/IEC 18004) for "Create QR code" (ADR-0054): text in
//! byte mode at error correction level M, the smallest version from 5 up
//! that holds it (Chrome starts at 5 too, so short URLs get a code of
//! one size), masked with the pattern of least penalty.

/// A QR code's modules: `size` × `size`, `true` dark.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QrCode {
    /// Modules per side (21 + 4 per version above 1).
    pub size: usize,
    modules: Vec<bool>,
}

/// A version's blocks: EC codewords per block, then (count, data
/// codewords) for the two groups.
type Blocks = (usize, (usize, usize), (usize, usize));

/// Level M's blocks per version (1-based).
const BLOCKS_M: [Blocks; 40] = [
    (10, (1, 16), (0, 0)),
    (16, (1, 28), (0, 0)),
    (26, (1, 44), (0, 0)),
    (18, (2, 32), (0, 0)),
    (24, (2, 43), (0, 0)),
    (16, (4, 27), (0, 0)),
    (18, (4, 31), (0, 0)),
    (22, (2, 38), (2, 39)),
    (22, (3, 36), (2, 37)),
    (26, (4, 43), (1, 44)),
    (30, (1, 50), (4, 51)),
    (22, (6, 36), (2, 37)),
    (22, (8, 37), (1, 38)),
    (24, (4, 40), (5, 41)),
    (24, (5, 41), (5, 42)),
    (28, (7, 45), (3, 46)),
    (28, (10, 46), (1, 47)),
    (26, (9, 43), (4, 44)),
    (26, (3, 44), (11, 45)),
    (26, (3, 41), (13, 42)),
    (26, (17, 42), (0, 0)),
    (28, (17, 46), (0, 0)),
    (28, (4, 47), (14, 48)),
    (28, (6, 45), (14, 46)),
    (28, (8, 47), (13, 48)),
    (28, (19, 46), (4, 47)),
    (28, (22, 45), (3, 46)),
    (28, (3, 45), (23, 46)),
    (28, (21, 45), (7, 46)),
    (28, (19, 47), (10, 48)),
    (28, (2, 46), (29, 47)),
    (28, (10, 46), (23, 47)),
    (28, (14, 46), (21, 47)),
    (28, (14, 46), (23, 47)),
    (28, (12, 47), (26, 48)),
    (28, (6, 47), (34, 48)),
    (28, (29, 46), (14, 47)),
    (28, (13, 46), (32, 47)),
    (28, (40, 47), (7, 48)),
    (28, (18, 47), (31, 48)),
];

/// The smallest version used.
const MIN_VERSION: usize = 5;

/// Data codewords of version `v` at level M.
fn data_codewords(v: usize) -> usize {
    let (_, (n1, d1), (n2, d2)) = BLOCKS_M[v - 1];
    n1 * d1 + n2 * d2
}

/// GF(256) multiplication with the QR polynomial 0x11D.
fn gf_mul(x: u8, y: u8) -> u8 {
    let mut z: u16 = 0;
    for i in (0..8).rev() {
        z = (z << 1) ^ ((z >> 7) * 0x11d);
        z ^= u16::from((y >> i) & 1) * u16::from(x);
    }
    u8::try_from(z & 0xff).unwrap_or(0)
}

/// The Reed-Solomon generator of `degree`, without its leading 1.
fn rs_divisor(degree: usize) -> Vec<u8> {
    let mut result = vec![0u8; degree];
    result[degree - 1] = 1;
    let mut root: u8 = 1;
    for _ in 0..degree {
        for j in 0..degree {
            result[j] = gf_mul(result[j], root);
            if j + 1 < degree {
                result[j] ^= result[j + 1];
            }
        }
        root = gf_mul(root, 0x02);
    }
    result
}

/// The EC codewords of `data`.
fn rs_remainder(data: &[u8], divisor: &[u8]) -> Vec<u8> {
    let mut result = vec![0u8; divisor.len()];
    for &b in data {
        let factor = b ^ result[0];
        result.remove(0);
        result.push(0);
        for (r, &d) in result.iter_mut().zip(divisor) {
            *r ^= gf_mul(d, factor);
        }
    }
    result
}

/// Alignment pattern centres of version `v`.
fn alignment_positions(v: usize) -> Vec<usize> {
    if v == 1 {
        return Vec::new();
    }
    let n = v / 7 + 2;
    let step = if v == 32 { 26 } else { (v * 4 + n * 2 + 1) / (n * 2 - 2) * 2 };
    let size = v * 4 + 17;
    let mut out: Vec<usize> = (0..n - 1).map(|i| size - 7 - i * step).collect();
    out.push(6);
    out.reverse();
    out
}

impl QrCode {
    /// Encodes `text`; `None` when it is too long for a QR code.
    #[must_use]
    pub fn encode(text: &str) -> Option<Self> {
        let bytes = text.as_bytes();
        let version = (MIN_VERSION..=40).find(|&v| {
            let count_bits = if v <= 9 { 8 } else { 16 };
            4 + count_bits + bytes.len() * 8 <= data_codewords(v) * 8
        })?;
        // The bit stream: byte mode, the count, the bytes.
        let mut bits: Vec<bool> = Vec::new();
        let mut push = |value: usize, n: usize| {
            for i in (0..n).rev() {
                bits.push((value >> i) & 1 == 1);
            }
        };
        push(0b0100, 4);
        push(bytes.len(), if version <= 9 { 8 } else { 16 });
        for &b in bytes {
            push(usize::from(b), 8);
        }
        let capacity = data_codewords(version) * 8;
        let terminator = (capacity - bits.len()).min(4);
        bits.extend(std::iter::repeat_n(false, terminator));
        while !bits.len().is_multiple_of(8) {
            bits.push(false);
        }
        let mut data: Vec<u8> = bits.chunks(8).map(|c| c.iter().fold(0u8, |acc, &b| (acc << 1) | u8::from(b))).collect();
        for pad in [0xec, 0x11].into_iter().cycle() {
            if data.len() >= data_codewords(version) {
                break;
            }
            data.push(pad);
        }
        let codewords = interleave(version, &data);
        let mut qr = Self::blank(version);
        let function = qr.draw_function_patterns(version);
        qr.place(&codewords, &function);
        // The mask with the least penalty.
        let mut best: Option<(u32, Self)> = None;
        for mask in 0..8 {
            let mut q = qr.clone();
            q.apply_mask(mask, &function);
            q.draw_format_bits(mask);
            let p = q.penalty();
            if best.as_ref().is_none_or(|(b, _)| p < *b) {
                best = Some((p, q));
            }
        }
        best.map(|(_, q)| q)
    }

    fn blank(version: usize) -> Self {
        let size = version * 4 + 17;
        Self { size, modules: vec![false; size * size] }
    }

    /// Whether module `(x, y)` is dark.
    #[must_use]
    pub fn get(&self, x: usize, y: usize) -> bool {
        x < self.size && y < self.size && self.modules[y * self.size + x]
    }

    fn set(&mut self, x: usize, y: usize, dark: bool) {
        self.modules[y * self.size + x] = dark;
    }

    /// Draws the finder, timing and alignment patterns, the version
    /// information and the format area (as placeholders); which modules
    /// they take.
    fn draw_function_patterns(&mut self, version: usize) -> Vec<bool> {
        let size = self.size;
        let mut function = vec![false; size * size];
        let mut put = |q: &mut Self, x: usize, y: usize, dark: bool| {
            q.set(x, y, dark);
            function[y * size + x] = true;
        };
        // Timing.
        for i in 0..size {
            put(self, 6, i, i % 2 == 0);
            put(self, i, 6, i % 2 == 0);
        }
        // Finders with their separators.
        for (cx, cy) in [(3, 3), (size - 4, 3), (3, size - 4)] {
            for dy in -4i32..=4 {
                for dx in -4i32..=4 {
                    let (x, y) = (cx as i32 + dx, cy as i32 + dy);
                    if x < 0 || y < 0 || x >= size as i32 || y >= size as i32 {
                        continue;
                    }
                    let d = dx.abs().max(dy.abs());
                    put(self, x as usize, y as usize, d != 2 && d != 4);
                }
            }
        }
        // Alignment patterns, except over the finders.
        let pos = alignment_positions(version);
        let n = pos.len();
        for (i, &ax) in pos.iter().enumerate() {
            for (j, &ay) in pos.iter().enumerate() {
                if (i == 0 && j == 0) || (i == 0 && j == n - 1) || (i == n - 1 && j == 0) {
                    continue;
                }
                for dy in -2i32..=2 {
                    for dx in -2i32..=2 {
                        let d = dx.abs().max(dy.abs());
                        put(self, (ax as i32 + dx) as usize, (ay as i32 + dy) as usize, d != 1);
                    }
                }
            }
        }
        // Format areas (written per mask) and the dark module.
        for i in 0..9 {
            if i != 6 {
                put(self, 8, i, false);
                put(self, i, 8, false);
            }
        }
        for i in 0..8 {
            put(self, size - 1 - i, 8, false);
            put(self, 8, size - 1 - i, false);
        }
        put(self, 8, size - 8, true);
        // Version information (7 and up).
        if version >= 7 {
            let mut rem = version as u32;
            for _ in 0..12 {
                rem = (rem << 1) ^ ((rem >> 11) * 0x1f25);
            }
            let bits = (version as u32) << 12 | rem;
            for i in 0..18 {
                let dark = (bits >> i) & 1 == 1;
                let (a, b) = (size - 11 + i % 3, i / 3);
                put(self, a, b, dark);
                put(self, b, a, dark);
            }
        }
        function
    }

    /// Writes the codewords in the zig-zag order, around the function
    /// patterns.
    fn place(&mut self, codewords: &[u8], function: &[bool]) {
        let size = self.size;
        let mut i = 0;
        let mut right = size - 1;
        while right >= 1 {
            if right == 6 {
                right = 5;
            }
            for vert in 0..size {
                for j in 0..2 {
                    let x = right - j;
                    let upward = (right + 1) & 2 == 0;
                    let y = if upward { size - 1 - vert } else { vert };
                    if !function[y * size + x] && i < codewords.len() * 8 {
                        let dark = (codewords[i >> 3] >> (7 - (i & 7))) & 1 == 1;
                        self.set(x, y, dark);
                        i += 1;
                    }
                }
            }
            if right < 2 {
                break;
            }
            right -= 2;
        }
    }

    fn apply_mask(&mut self, mask: u8, function: &[bool]) {
        for y in 0..self.size {
            for x in 0..self.size {
                if function[y * self.size + x] {
                    continue;
                }
                let flip = match mask {
                    0 => (x + y) % 2 == 0,
                    1 => y % 2 == 0,
                    2 => x % 3 == 0,
                    3 => (x + y) % 3 == 0,
                    4 => (x / 3 + y / 2) % 2 == 0,
                    5 => x * y % 2 + x * y % 3 == 0,
                    6 => (x * y % 2 + x * y % 3) % 2 == 0,
                    _ => ((x + y) % 2 + x * y % 3) % 2 == 0,
                };
                if flip {
                    let m = &mut self.modules[y * self.size + x];
                    *m = !*m;
                }
            }
        }
    }

    /// The format information: level M (00) and the mask, BCH-coded.
    fn draw_format_bits(&mut self, mask: u8) {
        let data = u32::from(mask);
        let mut rem = data;
        for _ in 0..10 {
            rem = (rem << 1) ^ ((rem >> 9) * 0x537);
        }
        let bits = (data << 10 | rem) ^ 0x5412;
        let bit = |i: usize| (bits >> i) & 1 == 1;
        let size = self.size;
        for i in 0..6 {
            self.set(8, i, bit(i));
        }
        self.set(8, 7, bit(6));
        self.set(8, 8, bit(7));
        self.set(7, 8, bit(8));
        for i in 9..15 {
            self.set(14 - i, 8, bit(i));
        }
        for i in 0..8 {
            self.set(size - 1 - i, 8, bit(i));
        }
        for i in 8..15 {
            self.set(8, size - 15 + i, bit(i));
        }
        self.set(8, size - 8, true);
    }

    /// The standard's penalty score (lower is better).
    fn penalty(&self) -> u32 {
        let n = self.size;
        let mut score = 0u32;
        // Runs of five or more of a colour, in rows and columns.
        for horizontal in [true, false] {
            for a in 0..n {
                let mut run = 0;
                let mut prev = None;
                for b in 0..n {
                    let m = if horizontal { self.get(b, a) } else { self.get(a, b) };
                    if Some(m) == prev {
                        run += 1;
                    } else {
                        if run >= 5 {
                            score += 3 + (run - 5);
                        }
                        run = 1;
                        prev = Some(m);
                    }
                }
                if run >= 5 {
                    score += 3 + (run - 5);
                }
            }
        }
        // 2×2 blocks of a colour.
        for y in 0..n - 1 {
            for x in 0..n - 1 {
                let c = self.get(x, y);
                if c == self.get(x + 1, y) && c == self.get(x, y + 1) && c == self.get(x + 1, y + 1) {
                    score += 3;
                }
            }
        }
        // Finder-like 1:1:3:1:1 runs with four light modules on a side.
        let pattern = [true, false, true, true, true, false, true];
        for horizontal in [true, false] {
            for a in 0..n {
                for b in 0..n.saturating_sub(6) {
                    let at = |k: usize| if horizontal { self.get(b + k, a) } else { self.get(a, b + k) };
                    if (0..7).all(|k| at(k) == pattern[k]) {
                        let light = |from: isize| (0..4).all(|k| {
                            let p = from + k;
                            p < 0 || p >= n as isize || !(if horizontal { self.get(p as usize, a) } else { self.get(a, p as usize) })
                        });
                        if light(b as isize - 4) || light(b as isize + 7) {
                            score += 40;
                        }
                    }
                }
            }
        }
        // Balance of dark and light.
        let dark = self.modules.iter().filter(|&&m| m).count();
        let total = n * n;
        let k = ((dark * 20).abs_diff(total * 10)).div_ceil(total).saturating_sub(1);
        score + u32::try_from(k).unwrap_or(0) * 10
    }
}

/// Splits `data` into version `v`'s blocks, adds each block's EC
/// codewords, and interleaves them.
fn interleave(v: usize, data: &[u8]) -> Vec<u8> {
    let (ec, (n1, d1), (n2, d2)) = BLOCKS_M[v - 1];
    let divisor = rs_divisor(ec);
    let mut blocks: Vec<(&[u8], Vec<u8>)> = Vec::new();
    let mut at = 0;
    for (count, len) in [(n1, d1), (n2, d2)] {
        for _ in 0..count {
            let block = &data[at..at + len];
            blocks.push((block, rs_remainder(block, &divisor)));
            at += len;
        }
    }
    let mut out = Vec::new();
    for i in 0..d1.max(d2) {
        for (b, _) in &blocks {
            if let Some(&c) = b.get(i) {
                out.push(c);
            }
        }
    }
    for i in 0..ec {
        for (_, e) in &blocks {
            out.push(e[i]);
        }
    }
    out
}

/// Paints `code` into `rect` (its quiet zone included) as Chrome draws
/// its QR codes: round dots for data, rounded squares for the three
/// finder patterns.
pub fn paint(dl: &mut chrominos_gfx::DisplayList, code: &QrCode, rect: chrominos_gfx::RectF) {
    use chrominos_gfx::{Color, DisplayItem, RectF};
    const QUIET: usize = 4;
    let n = code.size;
    #[allow(clippy::cast_precision_loss)]
    let m = rect.w.min(rect.h) / (n + 2 * QUIET) as f32;
    let dark = Color::rgba(0, 0, 0, 0xff);
    dl.push(DisplayItem::FillRect { rect, color: Color::WHITE });
    #[allow(clippy::cast_precision_loss)]
    let at = |x: usize, y: usize| (rect.x + (x + QUIET) as f32 * m, rect.y + (y + QUIET) as f32 * m);
    let in_finder = |x: usize, y: usize| (x < 7 && y < 7) || (x >= n - 7 && y < 7) || (x < 7 && y >= n - 7);
    for y in 0..n {
        for x in 0..n {
            if code.get(x, y) && !in_finder(x, y) {
                let (px, py) = at(x, y);
                dl.push(DisplayItem::FillRoundedRect { rect: RectF::new(px + m * 0.05, py + m * 0.05, m * 0.9, m * 0.9), radius: m * 0.45, color: dark });
            }
        }
    }
    for (fx, fy) in [(0, 0), (n - 7, 0), (0, n - 7)] {
        let (px, py) = at(fx, fy);
        dl.push(DisplayItem::StrokeRoundedRect { rect: RectF::new(px + m / 2.0, py + m / 2.0, m * 6.0, m * 6.0), radius: m * 1.5, width: m, color: dark });
        dl.push(DisplayItem::FillRoundedRect { rect: RectF::new(px + m * 2.0, py + m * 2.0, m * 3.0, m * 3.0), radius: m * 0.75, color: dark });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The block table adds up to each version's codewords.
    #[test]
    fn block_table_matches_the_symbol_sizes() {
        for v in 1..=40usize {
            let mut raw = (16 * v + 128) * v + 64;
            if v >= 2 {
                let n = v / 7 + 2;
                raw -= (25 * n - 10) * n - 55;
                if v >= 7 {
                    raw -= 36;
                }
            }
            let (ec, (n1, d1), (n2, d2)) = BLOCKS_M[v - 1];
            assert_eq!(n1 * (d1 + ec) + n2 * (d2 + ec), raw / 8, "version {v}");
        }
    }

    /// The Reed-Solomon code is the standard's (its worked example:
    /// "01234567" at 1-M).
    #[test]
    fn reed_solomon_matches_the_standard() {
        let data = [0x10, 0x20, 0x0c, 0x56, 0x61, 0x80, 0xec, 0x11, 0xec, 0x11, 0xec, 0x11, 0xec, 0x11, 0xec, 0x11];
        assert_eq!(rs_remainder(&data, &rs_divisor(10)), [0xa5, 0x24, 0xd4, 0xc1, 0xed, 0x36, 0xc7, 0x87, 0x2c, 0x55]);
    }

    #[test]
    fn sizes_grow_with_the_text() {
        assert_eq!(QrCode::encode("https://a.test/").unwrap().size, 37); // version 5
        assert_eq!(QrCode::encode(&"x".repeat(300)).unwrap().size, 4 * 13 + 17);
        assert!(QrCode::encode(&"x".repeat(2400)).is_none());
    }
}
