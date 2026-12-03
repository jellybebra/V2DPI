use eframe::egui::{self, *};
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

fn atlas() -> &'static IconData {
    static DATA: OnceLock<IconData> = OnceLock::new();
    DATA.get_or_init(|| {
        eframe::icon_data::from_png_bytes(include_bytes!("../../flags.png"))
            .expect("bundled flag atlas")
    })
}

impl Flag {
    fn origin(self) -> (usize, usize) {
        (self.0 % COLUMNS * TILE_W, self.0 / COLUMNS * TILE_H)
    }

    fn uv(self) -> Rect {
        let atlas = atlas();
        let uv = |x, y| pos2(x / atlas.width as f32, y / atlas.height as f32);
        let (x, y) = self.origin();
        // Keep linear filtering inside the tile at fractional display scales.
        Rect::from_min_max(
            uv(x as f32 + 0.5, y as f32 + 0.5),
            uv((x + TILE_W) as f32 - 0.5, (y + TILE_H) as f32 - 0.5),
        )
    }

    pub(super) fn pixel(self, x: usize, y: usize, width: usize, height: usize) -> [u8; 4] {
        let data = atlas();
        let (left, top) = self.origin();
        let offset =
            4 * ((top + y * TILE_H / height) * data.width as usize + left + x * TILE_W / width);
        data.rgba[offset..offset + 4].try_into().unwrap()
    }
}

fn texture(ctx: &Context) -> TextureHandle {
    let id = Id::new("country-flag-atlas");
    if let Some(texture) = ctx.data(|d| d.get_temp::<TextureHandle>(id)) {
        return texture;
    }
    let data = atlas();
    let image =
        ColorImage::from_rgba_unmultiplied([data.width as usize, data.height as usize], &data.rgba);
    let texture = ctx.load_texture("country flags", image, TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, texture.clone()));
    texture
}

// Lay flags out as spaces of the correct advance. Anchoring images to the
// resulting glyphs preserves inline placement, wrapping and ellipses.
struct FlagLayout {
    galley: std::sync::Arc<Galley>,
    images: Vec<(usize, Flag)>,
    flag_width: f32,
}

fn layout(
    ui: &Ui,
    name: &str,
    max_width: f32,
    font: FontId,
    color: Color32,
    max_rows: usize,
) -> FlagLayout {
    let format = TextFormat::simple(font.clone(), color);
    let width = font.size * 1.35;
    let mut job = egui::text::LayoutJob {
        break_on_newline: false,
        ..Default::default()
    };
    let mut glyph_index = 0;
    let mut images = Vec::new();
    let mut start = 0;
    for (range, flag) in in_text(name) {
        let before = &name[start..range.start];
        job.append(before, 0., format.clone());
        glyph_index += before.chars().count();
        images.push((glyph_index, flag));
        let space = ui.fonts_mut(|f| f.glyph_width(&font, ' '));
        job.append(" ", width - space, format.clone());
        glyph_index += 1;
        start = range.end;
    }
    job.append(&name[start..], 0., format);
    job.wrap = egui::text::TextWrapping {
        max_width: max_width.max(1.),
        max_rows,
        ..Default::default()
    };
    FlagLayout {
        galley: ui.painter().layout_job(job),
        images,
        flag_width: width,
    }
}

pub(super) fn paint_name(ui: &Ui, name: &str, rect: Rect, font: FontId, max_rows: usize) {
    let color = ui.visuals().text_color();
    let label = layout(ui, name, rect.width(), font, color, max_rows);
    paint(ui, rect, label, color);
}

pub(super) fn status_label(ui: &mut Ui, text: &str, style: TextStyle) {
    let color = ui.visuals().weak_text_color();
    let label = layout(
        ui,
        text,
        ui.available_width(),
        style.resolve(ui.style()),
        color,
        usize::MAX,
    );
    let (rect, response) = ui.allocate_exact_size(label.galley.size(), Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Label, ui.is_enabled(), text));
    paint(ui, rect, label, color);
}

fn paint(ui: &Ui, rect: Rect, label: FlagLayout, color: Color32) {
    let FlagLayout {
        galley,
        images,
        flag_width: width,
    } = label;
    let painter = ui.painter().with_clip_rect(rect);
    let origin = pos2(rect.left(), rect.center().y - galley.size().y / 2.);
    if !images.is_empty() {
        let texture = texture(ui.ctx());
        let mut images = images.into_iter().peekable();
        let mut index = 0;
        for row in &galley.rows {
            for glyph in &row.glyphs {
                if let Some((_, flag)) = images.next_if(|(at, _)| *at == index) {
                    if glyph.chr == ' ' {
                        let corner = origin
                            + row.pos.to_vec2()
                            + vec2(glyph.max_x() - width, (row.size.y - width * 0.75) / 2.);
                        let tile = Rect::from_min_size(corner, vec2(width, width * 0.75));
                        painter.image(texture.id(), tile, flag.uv(), Color32::WHITE);
                    }
                }
                index += 1;
            }
        }
    }
    painter.galley(origin, galley, color);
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
            atlas().height as usize,
            (CODES.len() / 3).div_ceil(COLUMNS) * TILE_H
        );
    }
}
