use std::io::Cursor;
use std::ops::Range;
use std::sync::OnceLock;

// The 4:3 tiles in flags.png follow flag-codes.txt in row-major order.
const CODES: &[u8] = include_bytes!("../../flag-codes.txt");
const TILE_W: usize = 40;
const TILE_H: usize = 30;
const COLUMNS: usize = 16;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) struct Flag(usize);

pub(super) fn in_text(text: &str) -> impl Iterator<Item = (Range<usize>, Flag)> + '_ {
    let mut chars = text.char_indices().peekable();
    std::iter::from_fn(move || {
        while let Some((start, first)) = chars.next() {
            let letter = |c: char| {
                ('🇦'..='🇿')
                    .contains(&c)
                    .then(|| b'A' + (c as u32 - '🇦' as u32) as u8)
            };
            let Some(a) = letter(first) else { continue };
            let Some((end, b)) = chars
                .peek()
                .and_then(|&(i, c)| letter(c).map(|b| (i + c.len_utf8(), b)))
            else {
                continue;
            };
            chars.next();
            if let Some(index) = CODES.chunks_exact(3).position(|code| code[..2] == [a, b]) {
                return Some((start..end, Flag(index)));
            }
        }
        None
    })
}

fn atlas() -> &'static [u8] {
    static DATA: OnceLock<Vec<u8>> = OnceLock::new();
    DATA.get_or_init(|| {
        let png = png::Decoder::new(Cursor::new(include_bytes!("../../flags.png")));
        let mut reader = png.read_info().expect("bundled flag atlas");
        let mut pixels = vec![0; reader.output_buffer_size().expect("atlas size")];
        let info = reader.next_frame(&mut pixels).expect("decode flag atlas");
        assert_eq!(info.color_type, png::ColorType::Rgba);
        assert_eq!(info.bit_depth, png::BitDepth::Eight);
        assert_eq!(info.width as usize, COLUMNS * TILE_W);
        pixels
    })
}

impl Flag {
    fn origin(self) -> (usize, usize) {
        (self.0 % COLUMNS * TILE_W, self.0 / COLUMNS * TILE_H)
    }

    pub(super) fn pixel(self, x: usize, y: usize, width: usize, height: usize) -> [u8; 4] {
        let data = atlas();
        let (left, top) = self.origin();
        let offset =
            4 * ((top + y * TILE_H / height) * (COLUMNS * TILE_W) + left + x * TILE_W / width);
        data[offset..offset + 4].try_into().unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn regional_pairs_resolve_to_distinct_flag_tiles() {
        let name = "🇩🇪 Германия → 🇫🇮 Финляндия DE 🇿🇿";
        let icons: Vec<_> = in_text(name).collect();
        assert_eq!(icons.len(), 2);
        assert_eq!(&name[icons[0].0.clone()], "🇩🇪");
        assert_eq!(&name[icons[1].0.clone()], "🇫🇮");
        assert_ne!(icons[0].1, icons[1].1);
        let de = icons[0].1;
        let fi = icons[1].1;
        assert!(de.pixel(5, 2, 40, 30)[0] < 10);
        assert!(de.pixel(5, 27, 40, 30)[0] > 230);
        assert!(fi.pixel(5, 2, 40, 30)[0] > 235);
        assert!(fi.pixel(5, 15, 40, 30)[0] < 35);
        assert_eq!(
            atlas().len() / (COLUMNS * TILE_W * 4),
            (CODES.len() / 3).div_ceil(COLUMNS) * TILE_H
        );
    }
}
