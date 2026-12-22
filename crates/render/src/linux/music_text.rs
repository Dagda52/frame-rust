//! The Music wallpaper's track block laid out with Pango and drawn with Cairo.
//!
//! Titles come in any script. Pango picks fonts per character, shapes them (Bengali, Arabic,
//! Devanagari) and orders right-to-left text, which the one-font `fontdue` path used for
//! Windows does not.

use pangocairo::cairo::{Context, Format, ImageSurface};
use pangocairo::pango;

/// One single-line, ellipsized row of text.
struct Row<'a> {
    text: &'a str,
    px: f32,
    weight: pango::Weight,
    color: [f64; 4],
    x: f64,
    y: f64,
    width: f64,
    centered: bool,
    /// Extra space between letters, in pixels.
    tracking: f32,
}

fn layout_of(cr: &Context, row: &Row<'_>) -> pango::Layout {
    let layout = pangocairo::functions::create_layout(cr);
    let mut font = pango::FontDescription::new();
    font.set_family("Sans");
    font.set_weight(row.weight);
    font.set_absolute_size(f64::from(row.px) * f64::from(pango::SCALE));
    layout.set_font_description(Some(&font));
    layout.set_single_paragraph_mode(true);
    layout.set_auto_dir(false);
    layout.set_ellipsize(pango::EllipsizeMode::End);
    layout.set_width((row.width * f64::from(pango::SCALE)) as i32);
    if row.centered {
        layout.set_alignment(pango::Alignment::Center);
    }
    if row.tracking > 0.0 {
        let attrs = pango::AttrList::new();
        attrs.insert(pango::AttrInt::new_letter_spacing(
            (row.tracking * pango::SCALE as f32) as i32,
        ));
        layout.set_attributes(Some(&attrs));
    }
    layout.set_text(row.text);
    layout
}

/// Draws `row` with its first baseline where a line starting at `row.y` would have it, so that
/// tall scripts from a fallback font do not push the line down.
fn draw(cr: &Context, row: &Row<'_>) {
    let layout = layout_of(cr, row);
    let [r, g, b, a] = row.color;
    cr.set_source_rgba(r, g, b, a);
    let baseline = f64::from(layout.baseline()) / f64::from(pango::SCALE);
    cr.move_to(row.x, row.y + f64::from(row.px) * 0.93 - baseline);
    pangocairo::functions::show_layout(cr, &layout);
}

/// Sizes and placement of the three rows.
pub(crate) struct InfoBlock<'a> {
    pub title: &'a str,
    pub artist: &'a str,
    pub badge: &'a str,
    pub centered: bool,
}

/// Draws the badge, title and artist into the premultiplied RGBA buffer `out` of
/// `width` x `height` pixels. The badge is indented by `badge_indent` for the status dot and the
/// returned value is where the dot goes: `(centre x, centre y, radius)`.
pub(crate) fn rasterize_info_block(
    block: &InfoBlock<'_>,
    width: u32,
    height: u32,
    out: &mut [u8],
) -> Result<(f32, f32, f32), String> {
    let error = |e: &dyn std::fmt::Display| e.to_string();
    let mut surface =
        ImageSurface::create(Format::ARgb32, width as i32, height as i32).map_err(|e| error(&e))?;
    let h = height as f32;
    let badge_px = (h * 0.12).clamp(11.5, 16.5);
    let title_px = (h * 0.34).clamp(24.0, 62.0);
    let artist_px = (h * 0.19).clamp(15.0, 34.0);
    let dot_r = (badge_px * 0.28).max(3.2);
    let dot_gap = dot_r * 3.1;
    let badge_y = (h * 0.05).round();
    let title_y = (h * 0.23).round();
    let full = f64::from(width);
    let dot_x;
    {
        let cr = Context::new(&surface).map_err(|e| error(&e))?;
        let mut badge = Row {
            text: block.badge,
            px: badge_px,
            weight: pango::Weight::Normal,
            color: [0.957, 0.965, 0.988, 0.82],
            x: f64::from(dot_gap),
            y: f64::from(badge_y),
            width: (full - f64::from(dot_gap)).max(8.0),
            centered: false,
            tracking: badge_px * 0.12,
        };
        dot_x = if block.centered {
            let text = f64::from(layout_of(&cr, &badge).pixel_size().0);
            let left = ((full - f64::from(dot_gap) - text) * 0.5).max(0.0);
            badge.x += left;
            left as f32
        } else {
            0.0
        };
        draw(&cr, &badge);
        let title = Row {
            text: block.title,
            px: title_px,
            weight: pango::Weight::Bold,
            color: [1.0, 1.0, 1.0, 1.0],
            x: 0.0,
            y: f64::from(title_y),
            width: full,
            centered: block.centered,
            tracking: 0.0,
        };
        draw(&cr, &title);
        if !block.artist.is_empty() {
            draw(
                &cr,
                &Row {
                    text: block.artist,
                    px: artist_px,
                    weight: pango::Weight::Normal,
                    color: [0.941, 0.953, 0.98, 0.9],
                    y: f64::from((title_y + title_px * 1.24).round()),
                    ..title
                },
            );
        }
    }
    surface.flush();
    let stride = surface.stride() as usize;
    let data = surface.data().map_err(|e| error(&e))?;
    let row_bytes = width as usize * 4;
    for (line, target) in data.chunks(stride).zip(out.chunks_mut(row_bytes)) {
        // Cairo's ARGB32 is premultiplied BGRA on little-endian machines.
        for (src, dst) in line
            .as_chunks::<4>()
            .0
            .iter()
            .zip(target.as_chunks_mut::<4>().0)
        {
            *dst = [src[2], src[1], src[0], src[3]];
        }
    }
    Ok((dot_x + dot_r + 1.0, badge_y + badge_px * 0.58, dot_r))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lit pixels of the rows below the badge.
    fn ink(title: &str, artist: &str) -> usize {
        let (w, h) = (600u32, 160u32);
        let mut out = vec![0u8; (w * h * 4) as usize];
        let block = InfoBlock {
            title,
            artist,
            badge: "NOW PLAYING",
            centered: true,
        };
        let dot = rasterize_info_block(&block, w, h, &mut out).unwrap();
        assert!(dot.0 > 0.0 && dot.0 < 300.0);
        out.as_chunks::<4>()
            .0
            .iter()
            .skip((w * 34) as usize)
            .filter(|p| p[3] > 0)
            .count()
    }

    #[test]
    fn any_script_and_very_long_titles_are_drawn() {
        for title in ["বাংলা গান", "اغنية عربية", "夜に駆ける", "Привет 🎵"]
        {
            assert!(ink(title, "") > 100, "{title}");
        }
        assert!(ink(&"long ".repeat(200), &"x".repeat(512)) > 100);
        assert_eq!(ink("", ""), 0);
    }
}
