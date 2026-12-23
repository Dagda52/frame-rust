//! Fonts that only prepare the glyphs text has used.
//!
//! `fontdue` turns every outline of a font into line segments when it loads it. For a CJK font that
//! is tens of thousands of glyphs and a couple of hundred megabytes, to draw a date. A TrueType
//! font is therefore handed to it with every other outline left empty. Glyph numbers, widths and
//! the character map stay as they were, so the text looks exactly the same.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use fontdue::{Font, FontSettings};

/// Fonts smaller than this are loaded whole: there is little to save.
const WHOLE_BELOW: usize = 512 * 1024;

/// Where a font's bytes are when more glyphs are needed.
pub(crate) enum FontSource {
    Bytes(Arc<[u8]>),
    /// A system font, read again instead of being kept in memory.
    File(PathBuf),
}

impl FontSource {
    fn read(&self) -> Option<Arc<[u8]>> {
        match self {
            Self::Bytes(bytes) => Some(Arc::clone(bytes)),
            Self::File(path) => std::fs::read(path).ok().map(Arc::from),
        }
    }
}

/// A font and the characters its loaded outlines cover.
struct Loaded {
    font: Arc<Font>,
    /// `None` once the whole font is loaded.
    chars: Option<BTreeSet<char>>,
}

pub(crate) struct LazyFont {
    source: FontSource,
    settings: FontSettings,
    loaded: Mutex<Loaded>,
}

impl LazyFont {
    pub(crate) fn new(source: FontSource, settings: FontSettings) -> Result<Self, String> {
        let bytes = source
            .read()
            .ok_or_else(|| "font file unreadable".to_string())?;
        // Digits and Latin text are what clocks and dates change between.
        let mut chars: BTreeSet<char> = (' '..='~').collect();
        chars.insert('…');
        let subset = (bytes.len() >= WHOLE_BELOW)
            .then(|| with_only(&bytes, settings.collection_index, &chars))
            .flatten();
        let (font, chars) = match subset {
            Some(subset) => (parse(subset, settings, 0)?, Some(chars)),
            None => (parse(&*bytes, settings, settings.collection_index)?, None),
        };
        // A system font is read from disk again when needed.
        let source = match source {
            FontSource::Bytes(_) if chars.is_some() => FontSource::Bytes(bytes),
            FontSource::Bytes(_) => FontSource::Bytes(Arc::from([])),
            file => file,
        };
        Ok(Self {
            source,
            settings,
            loaded: Mutex::new(Loaded { font, chars }),
        })
    }

    /// The font, with the outlines of every character of `text` it has.
    pub(crate) fn for_text(&self, text: &str) -> Arc<Font> {
        let mut loaded = self.loaded.lock().unwrap_or_else(PoisonError::into_inner);
        let font = Arc::clone(&loaded.font);
        let Some(chars) = &loaded.chars else {
            return font;
        };
        // The character map is complete in a subset too.
        let new: Vec<char> = text
            .chars()
            .filter(|c| !chars.contains(c) && font.lookup_glyph_index(*c) != 0)
            .collect();
        if new.is_empty() {
            return font;
        }
        let mut wanted = chars.clone();
        wanted.extend(new);
        let rebuilt = self.source.read().and_then(|bytes| {
            let subset = with_only(&bytes, self.settings.collection_index, &wanted)?;
            parse(subset, self.settings, 0).ok()
        });
        match rebuilt {
            Some(rebuilt) => {
                loaded.font = Arc::clone(&rebuilt);
                loaded.chars = Some(wanted);
                rebuilt
            }
            None => font,
        }
    }
}

fn parse<D: std::ops::Deref<Target = [u8]>>(
    data: D,
    settings: FontSettings,
    collection_index: u32,
) -> Result<Arc<Font>, String> {
    let settings = FontSettings {
        collection_index,
        ..settings
    };
    Font::from_bytes(data, settings)
        .map(Arc::new)
        .map_err(|e| format!("fontdue parse failed: {e}"))
}

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(data.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

/// The glyphs a composite glyph is put together from.
fn components(glyph: &[u8]) -> Vec<u16> {
    const WORDS: u16 = 0x0001;
    const SCALE: u16 = 0x0008;
    const MORE: u16 = 0x0020;
    const XY_SCALE: u16 = 0x0040;
    const MATRIX: u16 = 0x0080;
    let mut found = Vec::new();
    // A negative contour count marks a composite glyph.
    if u16_at(glyph, 0).is_none_or(|contours| contours.cast_signed() >= 0) {
        return found;
    }
    let mut at = 10;
    while let (Some(flags), Some(id)) = (u16_at(glyph, at), u16_at(glyph, at + 2)) {
        found.push(id);
        at += 4 + if flags & WORDS != 0 { 4 } else { 2 };
        at += match flags {
            f if f & SCALE != 0 => 2,
            f if f & XY_SCALE != 0 => 4,
            f if f & MATRIX != 0 => 8,
            _ => 0,
        };
        if flags & MORE == 0 {
            break;
        }
    }
    found
}

/// A copy of one TrueType font of `data` in which only the glyphs for `chars` have outlines.
/// `None` for fonts with other kinds of outlines.
fn with_only(data: &[u8], face_index: u32, chars: &BTreeSet<char>) -> Option<Vec<u8>> {
    let directory = if data.get(..4)? == b"ttcf" {
        if face_index >= u32_at(data, 8)? {
            return None;
        }
        u32_at(data, 12 + 4 * face_index as usize)? as usize
    } else {
        0
    };
    let version = data.get(directory..directory + 4)?;
    let table_count = usize::from(u16_at(data, directory + 4)?);
    let mut tables = Vec::with_capacity(table_count);
    for i in 0..table_count {
        let record = directory + 12 + 16 * i;
        let tag: [u8; 4] = data.get(record..record + 4)?.try_into().ok()?;
        let offset = u32_at(data, record + 8)? as usize;
        let length = u32_at(data, record + 12)? as usize;
        tables.push((tag, data.get(offset..offset.checked_add(length)?)?));
    }
    let table = |name: &[u8; 4]| tables.iter().find(|(tag, _)| tag == name).map(|t| t.1);
    let (glyf, loca, head) = (table(b"glyf")?, table(b"loca")?, table(b"head")?);
    let long = u16_at(head, 50)? != 0;
    let glyph_count = usize::from(u16_at(table(b"maxp")?, 4)?);
    let glyph = |id: usize| -> Option<&[u8]> {
        let (start, end) = if long {
            (
                u32_at(loca, 4 * id)? as usize,
                u32_at(loca, 4 * id + 4)? as usize,
            )
        } else {
            (
                2 * usize::from(u16_at(loca, 2 * id)?),
                2 * usize::from(u16_at(loca, 2 * id + 2)?),
            )
        };
        glyf.get(start..end)
    };

    let face = ttf_parser::Face::parse(data, face_index).ok()?;
    let mut keep = vec![false; glyph_count];
    let mut pending = vec![0u16];
    for subtable in face.tables().cmap?.subtables {
        pending.extend(
            chars
                .iter()
                .filter_map(|c| subtable.glyph_index(u32::from(*c)))
                .map(|id| id.0),
        );
    }
    while let Some(id) = pending.pop() {
        let id = usize::from(id);
        if keep.get(id) == Some(&false) {
            keep[id] = true;
            pending.extend(components(glyph(id)?));
        }
    }

    let mut new_glyf = Vec::new();
    let mut new_loca = Vec::with_capacity(4 * (glyph_count + 1));
    for (id, keep) in keep.iter().enumerate() {
        new_loca.extend_from_slice(&u32::try_from(new_glyf.len()).ok()?.to_be_bytes());
        if *keep {
            new_glyf.extend_from_slice(glyph(id)?);
            new_glyf.resize(new_glyf.len().next_multiple_of(4), 0);
        }
    }
    new_loca.extend_from_slice(&u32::try_from(new_glyf.len()).ok()?.to_be_bytes());
    let mut new_head = head.to_vec();
    // The new `loca` has 32-bit offsets.
    new_head
        .get_mut(50..52)?
        .copy_from_slice(&1u16.to_be_bytes());

    let mut out = version.to_vec();
    out.extend_from_slice(&u16::try_from(table_count).ok()?.to_be_bytes());
    // Search hints, which readers that matter here ignore.
    out.extend_from_slice(&[0; 6]);
    let mut offset = 12 + 16 * table_count;
    let mut body = Vec::new();
    for (tag, bytes) in &tables {
        let bytes: &[u8] = match tag {
            b"glyf" => &new_glyf,
            b"loca" => &new_loca,
            b"head" => &new_head,
            _ => bytes,
        };
        out.extend_from_slice(tag);
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&u32::try_from(offset).ok()?.to_be_bytes());
        out.extend_from_slice(&u32::try_from(bytes.len()).ok()?.to_be_bytes());
        body.extend_from_slice(bytes);
        let padded = bytes.len().next_multiple_of(4);
        body.resize(body.len() + padded - bytes.len(), 0);
        offset += padded;
    }
    out.extend_from_slice(&body);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Latin with accents (composite glyphs), symbols and CJK.
    const SAMPLE: &str = "Aa9:%ÀÉÎÕÜåçñ…☾☽★2026年12月22日星期二漢字かなカナ한글";

    #[test]
    fn a_subset_draws_exactly_what_the_whole_font_draws() {
        let fonts = [
            r"C:\Windows\Fonts\msyh.ttc",
            r"C:\Windows\Fonts\segoeui.ttf",
            r"C:\Windows\Fonts\arial.ttf",
            r"C:\Windows\Fonts\malgun.ttf",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        ];
        for path in fonts {
            let Ok(bytes) = std::fs::read(path) else {
                continue;
            };
            let settings = FontSettings {
                scale: 96.0,
                ..FontSettings::default()
            };
            let whole = Font::from_bytes(&bytes[..], settings).expect("whole font");
            let lazy = LazyFont::new(FontSource::File(path.into()), settings).expect("lazy font");
            let font = lazy.for_text(SAMPLE);
            for c in SAMPLE.chars().chain(' '..='~') {
                assert_eq!(
                    font.lookup_glyph_index(c),
                    whole.lookup_glyph_index(c),
                    "{path} {c}"
                );
                assert_eq!(
                    font.rasterize(c, 73.0),
                    whole.rasterize(c, 73.0),
                    "{path} {c}"
                );
            }
        }
    }

    #[test]
    fn broken_fonts_are_refused_without_panicking() {
        let chars = BTreeSet::from(['a']);
        for data in [
            &b""[..],
            b"ttcf",
            b"ttcf\0\x01\0\0\xff\xff\xff\xff",
            b"\0\x01\0\0\xff\xff",
        ] {
            assert!(with_only(data, 0, &chars).is_none());
        }
        assert!(components(&[0xff, 0xff, 0, 0]).is_empty());
    }
}
