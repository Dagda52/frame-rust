//! Palette extraction, CPU pre-blur, tileable film-grain generation, and responsive stage
//! layout geometry for [`MusicRenderer`](crate::music::MusicRenderer).

use crate::music::MusicRenderConfig;

pub(crate) const GRAIN_SIZE: u32 = 128;

/// Default deep-slate / copper / cobalt / warm-amber 4-color palette when no artwork is loaded.
pub(crate) const DEFAULT_PALETTE: MusicPalette = MusicPalette {
    base: [0.055, 0.068, 0.115],
    mid: [0.16, 0.25, 0.44],
    accent: [0.84, 0.48, 0.30],
    highlight: [0.96, 0.78, 0.58],
    avg_luminance: 0.18,
};

/// 4-color track palette extracted once per track change from a tiny `32x32` downsample.
#[derive(Debug, Clone, Copy)]
pub(crate) struct MusicPalette {
    /// Deep base anchor tone.
    pub base: [f32; 3],
    /// Rich midtone backing the liquid mesh.
    pub mid: [f32; 3],
    /// Vibrant accent driving halo, progress fill, status dot, and visualizer gradient.
    pub accent: [f32; 3],
    /// Warm highlight tint for wave crests and peak accents.
    pub highlight: [f32; 3],
    /// Average perceived luminance of the source cover (`> 0.55` triggers adaptive dark scrim).
    pub avg_luminance: f32,
}

impl Default for MusicPalette {
    fn default() -> Self {
        DEFAULT_PALETTE
    }
}

impl MusicPalette {
    pub(crate) fn lerp(self, other: Self, t: f32) -> Self {
        let mix3 = |a: [f32; 3], b: [f32; 3]| -> [f32; 3] {
            [
                a[0] + (b[0] - a[0]) * t,
                a[1] + (b[1] - a[1]) * t,
                a[2] + (b[2] - a[2]) * t,
            ]
        };
        Self {
            base: mix3(self.base, other.base),
            mid: mix3(self.mid, other.mid),
            accent: mix3(self.accent, other.accent),
            highlight: mix3(self.highlight, other.highlight),
            avg_luminance: self.avg_luminance + (other.avg_luminance - self.avg_luminance) * t,
        }
    }
}

/// Interactive desktop transport control button regions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MusicControlButton {
    /// Skip to previous track.
    Previous,
    /// Toggle play / pause.
    PlayPause,
    /// Skip to next track.
    Next,
}

/// Computed stage geometry in physical pixels for the current viewport size.
#[derive(Debug, Clone, Copy)]
pub(crate) struct StageLayout {
    pub art: [f32; 4],      // x, y, size, radius
    pub info: [f32; 4],     // x, y, w, h
    pub progress: [f32; 4], // x, y, w, h
    pub time: [f32; 4],     // x, y, w, h
    pub controls: [f32; 4], // center_x, center_y, button_radius, spacing
    pub viz: [f32; 4],      // x, y, w, h
    pub centered_text: bool,
}

impl StageLayout {
    /// Returns the hovered/clicked transport control button for physical pixel `(px, py)`.
    pub(crate) fn hit_test_control(
        &self,
        px: f32,
        py: f32,
        enabled: bool,
    ) -> Option<MusicControlButton> {
        if !enabled || self.controls[2] <= 4.0 {
            return None;
        }
        let cx = self.controls[0];
        let cy = self.controls[1];
        let r_side = self.controls[2] * 1.15;
        let r_play = self.controls[2] * 1.32;
        let gap = self.controls[3];
        let dist2 = |bx: f32, by: f32| (px - bx) * (px - bx) + (py - by) * (py - by);
        if dist2(cx, cy) <= r_play * r_play {
            Some(MusicControlButton::PlayPause)
        } else if dist2(cx - gap, cy) <= r_side * r_side {
            Some(MusicControlButton::Previous)
        } else if dist2(cx + gap, cy) <= r_side * r_side {
            Some(MusicControlButton::Next)
        } else {
            None
        }
    }
}

/// Computes balanced landscape or portrait stage geometry with generous outer margins so desktop
/// icons on the edges remain unobstructed and legible.
pub(crate) fn compute_stage_layout(
    width: u32,
    height: u32,
    cfg: &MusicRenderConfig,
) -> StageLayout {
    let w = width as f32;
    let h = height as f32;
    let aspect = w / h.max(1.0);
    let show_center =
        cfg.show_album_art || cfg.show_track_info || cfg.show_progress || cfg.show_controls;

    if aspect < 1.15 {
        let stage_w = (w * 0.78).clamp(0.0, 640.0);
        let stage_x = (w - stage_w) * 0.5;
        let art_size = if cfg.show_album_art {
            (w.min(h) * 0.40).clamp(160.0, 420.0)
        } else {
            0.0
        };
        let art_x = (w - art_size) * 0.5;
        let info_h = if cfg.show_track_info {
            (h * 0.12).clamp(88.0, 158.0)
        } else {
            0.0
        };
        let prog_h = if cfg.show_progress { 36.0 } else { 0.0 };
        let ctrl_r = if cfg.show_controls {
            (h * 0.022).clamp(15.0, 22.0)
        } else {
            0.0
        };
        let ctrl_h = if cfg.show_controls { ctrl_r * 2.4 } else { 0.0 };
        let viz_h = if cfg.visualizer_enabled {
            (h * 0.13).clamp(64.0, 150.0)
        } else {
            0.0
        };
        let total_h = art_size
            + gap_if(art_size > 0.0 && info_h > 0.0, 26.0)
            + info_h
            + gap_if(info_h > 0.0 && prog_h > 0.0, 14.0)
            + prog_h
            + gap_if((info_h > 0.0 || prog_h > 0.0) && ctrl_h > 0.0, 14.0)
            + ctrl_h
            + gap_if(show_center && viz_h > 0.0, 30.0)
            + viz_h;

        let mut cy = (h - total_h) * 0.5;
        let art = [art_x, cy, art_size, art_size * 0.07];
        if art_size > 0.0 {
            cy += art_size + gap_if(info_h > 0.0, 26.0);
        }
        let info = [stage_x, cy, stage_w, info_h];
        if info_h > 0.0 {
            cy += info_h + gap_if(prog_h > 0.0, 14.0);
        }
        let progress = [stage_x, cy, stage_w, 5.0];
        let time = [stage_x, cy + 12.0, stage_w, 28.0];
        if prog_h > 0.0 {
            cy += prog_h + gap_if(ctrl_h > 0.0, 14.0);
        }
        let controls = [w * 0.5, cy + ctrl_r * 1.15, ctrl_r, ctrl_r * 3.1];
        if ctrl_h > 0.0 {
            cy += ctrl_h + gap_if(viz_h > 0.0, 30.0);
        }
        let viz = [stage_x, cy, stage_w, viz_h];
        return StageLayout {
            art,
            info,
            progress,
            time,
            controls,
            viz,
            centered_text: true,
        };
    }

    // Landscape / ultrawide: clean center-weighted hero with generous desktop-icon margins.
    let stage_w = (w * 0.66)
        .min(h * 1.38)
        .max(w * 0.46)
        .min((w - 112.0).max(0.0));
    let stage_x = (w - stage_w) * 0.52;
    let art_size = if cfg.show_album_art {
        (h * 0.34).clamp(160.0, 410.0).min(stage_w * 0.37)
    } else {
        0.0
    };
    let viz_h = if cfg.visualizer_enabled {
        (h * 0.165).clamp(76.0, 186.0)
    } else {
        0.0
    };
    let gap_viz = gap_if(show_center && viz_h > 0.0, (h * 0.052).clamp(26.0, 62.0));

    let ctrl_r = if cfg.show_controls {
        (h * 0.019).clamp(14.0, 21.0)
    } else {
        0.0
    };
    let ctrl_h = if cfg.show_controls {
        ctrl_r * 2.25
    } else {
        0.0
    };

    let top_h = if cfg.show_album_art {
        art_size
    } else if cfg.show_track_info || cfg.show_progress || cfg.show_controls {
        (h * 0.25).clamp(140.0, 270.0)
    } else {
        0.0
    };

    let total_h = top_h + gap_viz + viz_h;
    let top_y = (h - total_h) * 0.5;
    let art = [stage_x, top_y, art_size, art_size * 0.068];

    let (info_x, info_w, centered_text) = if cfg.show_album_art {
        let gap = (art_size * 0.145).clamp(28.0, 58.0);
        let x = stage_x + art_size + gap;
        (x, (stage_w - art_size - gap).max(160.0), false)
    } else {
        (stage_x, stage_w, true)
    };

    let info_h = if cfg.show_track_info {
        (top_h * 0.56).clamp(92.0, 200.0)
    } else {
        0.0
    };
    let prog_block_h = if cfg.show_progress { 40.0 } else { 0.0 };
    let stack_h = info_h
        + gap_if(info_h > 0.0 && prog_block_h > 0.0, 14.0)
        + prog_block_h
        + gap_if((info_h > 0.0 || prog_block_h > 0.0) && ctrl_h > 0.0, 14.0)
        + ctrl_h;
    let stack_y = top_y + (top_h - stack_h) * 0.5;
    let info = [info_x, stack_y, info_w, info_h];
    let prog_y = stack_y + info_h + gap_if(info_h > 0.0, 14.0);
    let progress = [info_x, prog_y, info_w, 5.0];
    let time = [info_x, prog_y + 12.0, info_w, 28.0];
    let ctrl_y = prog_y + prog_block_h + gap_if(info_h > 0.0 || prog_block_h > 0.0, 14.0);
    let ctrl_cx = if centered_text {
        info_x + info_w * 0.5
    } else {
        info_x + ctrl_r * 4.35
    };
    let controls = [ctrl_cx, ctrl_y + ctrl_r * 1.12, ctrl_r, ctrl_r * 3.05];

    let viz_y = if show_center {
        top_y + top_h + gap_viz
    } else {
        (h - viz_h) * 0.5
    };
    let viz = [stage_x, viz_y, stage_w, viz_h];

    StageLayout {
        art,
        info,
        progress,
        time,
        controls,
        viz,
        centered_text,
    }
}

const fn gap_if(cond: bool, val: f32) -> f32 {
    if cond { val } else { 0.0 }
}

/// Generates a deterministic, tileable `128x128` monochrome film-grain RGBA texture once at init
/// to eliminate 8-bit gradient banding on dark OLED-friendly backdrops.
pub(crate) fn generate_film_grain_rgba() -> Vec<u8> {
    let count = (GRAIN_SIZE as usize) * (GRAIN_SIZE as usize);
    let mut out = Vec::with_capacity(count * 4);
    let mut seed: u32 = 0x9E37_79B9;
    for _ in 0..count {
        // Fast xorshift32 PRNG (deterministic, zero external crates).
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        let v = (seed & 0xFF) as u8;
        out.extend_from_slice(&[v, v, v, 255]);
    }
    out
}

/// Fast separable multi-pass box blur approximating a wide Gaussian kernel on a small RGBA image.
pub(crate) fn box_blur_rgba_inplace(
    buf: &mut [u8],
    w: usize,
    h: usize,
    radius: usize,
    passes: usize,
) {
    let mut tmp = vec![0u8; buf.len()];
    let win = (radius * 2 + 1) as f32;
    for _ in 0..passes {
        for y in 0..h {
            let row = y * w;
            for x in 0..w {
                let mut sum = [0.0f32; 3];
                for dx in -(radius as isize)..=(radius as isize) {
                    let sx = (x as isize + dx).clamp(0, w as isize - 1) as usize;
                    let i = (row + sx) * 4;
                    sum[0] += f32::from(buf[i]);
                    sum[1] += f32::from(buf[i + 1]);
                    sum[2] += f32::from(buf[i + 2]);
                }
                let o = (row + x) * 4;
                tmp[o] = (sum[0] / win).round().clamp(0.0, 255.0) as u8;
                tmp[o + 1] = (sum[1] / win).round().clamp(0.0, 255.0) as u8;
                tmp[o + 2] = (sum[2] / win).round().clamp(0.0, 255.0) as u8;
                tmp[o + 3] = 255;
            }
        }
        for y in 0..h {
            for x in 0..w {
                let mut sum = [0.0f32; 3];
                for dy in -(radius as isize)..=(radius as isize) {
                    let sy = (y as isize + dy).clamp(0, h as isize - 1) as usize;
                    let i = (sy * w + x) * 4;
                    sum[0] += f32::from(tmp[i]);
                    sum[1] += f32::from(tmp[i + 1]);
                    sum[2] += f32::from(tmp[i + 2]);
                }
                let o = (y * w + x) * 4;
                buf[o] = (sum[0] / win).round().clamp(0.0, 255.0) as u8;
                buf[o + 1] = (sum[1] / win).round().clamp(0.0, 255.0) as u8;
                buf[o + 2] = (sum[2] / win).round().clamp(0.0, 255.0) as u8;
                buf[o + 3] = 255;
            }
        }
    }
}

/// Extracts a 4-color harmonious palette (`base`, `mid`, `accent`, `highlight`) plus average
/// perceived luminance from a tiny `32x32` RGBA downsample.
pub(crate) fn extract_palette(rgba: &[u8]) -> MusicPalette {
    let mut sum_all = [0.0f32; 3];
    let mut sum_dark = [0.0f32; 3];
    let mut dark_count = 0.0f32;
    let mut count = 0.0f32;
    let mut best_accent = (-1.0f32, DEFAULT_PALETTE.accent);
    let mut best_mid = (-1.0f32, DEFAULT_PALETTE.mid);
    let mut best_hi = (-1.0f32, DEFAULT_PALETTE.highlight);

    for px in rgba.as_chunks::<4>().0 {
        let r = f32::from(px[0]) / 255.0;
        let g = f32::from(px[1]) / 255.0;
        let b = f32::from(px[2]) / 255.0;
        let lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        sum_all[0] += r;
        sum_all[1] += g;
        sum_all[2] += b;
        count += 1.0;

        if lum < 0.35 {
            sum_dark[0] += r;
            sum_dark[1] += g;
            sum_dark[2] += b;
            dark_count += 1.0;
        }

        let max_c = r.max(g).max(b);
        let min_c = r.min(g).min(b);
        let sat = if max_c > 0.05 {
            (max_c - min_c) / max_c
        } else {
            0.0
        };

        // Vibrant accent prefers saturated mid-bright colors.
        let accent_score = sat * (1.0 - (lum - 0.54).abs() * 1.35).max(0.12);
        if accent_score > best_accent.0 {
            if color_dist([r, g, b], best_accent.1) > 0.22 {
                best_mid = best_accent;
            }
            best_accent = (accent_score, [r, g, b]);
        } else if accent_score > best_mid.0 && color_dist([r, g, b], best_accent.1) > 0.22 {
            best_mid = (accent_score, [r, g, b]);
        }

        // Warm highlight prefers bright, lightly tinted pixels.
        let hi_score = lum * (0.55 + sat * 0.65);
        if hi_score > best_hi.0 {
            best_hi = (hi_score, [r, g, b]);
        }
    }

    if count <= 0.0 {
        return DEFAULT_PALETTE;
    }

    let avg = [sum_all[0] / count, sum_all[1] / count, sum_all[2] / count];
    let avg_lum = 0.2126 * avg[0] + 0.7152 * avg[1] + 0.0722 * avg[2];

    let raw_dark = if dark_count >= 6.0 {
        [
            sum_dark[0] / dark_count,
            sum_dark[1] / dark_count,
            sum_dark[2] / dark_count,
        ]
    } else {
        [avg[0] * 0.22, avg[1] * 0.22, avg[2] * 0.25]
    };
    let base = clamp_luminance(raw_dark, 0.025, 0.085);
    let accent = clamp_luminance(
        if best_accent.0 > 0.06 {
            best_accent.1
        } else {
            avg
        },
        0.30,
        0.62,
    );
    let mid_src = if best_mid.0 > 0.05 && color_dist(best_mid.1, accent) > 0.18 {
        best_mid.1
    } else {
        [
            (accent[0] * 0.45 + avg[2] * 0.55).clamp(0.08, 0.50),
            (accent[1] * 0.45 + avg[0] * 0.55).clamp(0.08, 0.50),
            (accent[2] * 0.55 + avg[1] * 0.45).clamp(0.10, 0.56),
        ]
    };
    let mid = clamp_luminance(mid_src, 0.10, 0.28);
    let hi_src = if best_hi.0 > 0.2 {
        [
            best_hi.1[0] * 0.65 + accent[0] * 0.35,
            best_hi.1[1] * 0.65 + accent[1] * 0.35,
            best_hi.1[2] * 0.65 + accent[2] * 0.35,
        ]
    } else {
        [
            (accent[0] + 0.25).min(1.0),
            (accent[1] + 0.22).min(1.0),
            (accent[2] + 0.18).min(1.0),
        ]
    };
    let highlight = clamp_luminance(hi_src, 0.52, 0.84);

    MusicPalette {
        base,
        mid,
        accent,
        highlight,
        avg_luminance: avg_lum.clamp(0.0, 1.0),
    }
}

fn color_dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    let dr = a[0] - b[0];
    let dg = a[1] - b[1];
    let db = a[2] - b[2];
    (dr * dr + dg * dg + db * db).sqrt()
}

fn clamp_luminance(rgb: [f32; 3], min_lum: f32, max_lum: f32) -> [f32; 3] {
    let lum = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
    let scaled = if lum > max_lum && lum > 1e-4 {
        let k = max_lum / lum;
        [rgb[0] * k, rgb[1] * k, rgb[2] * k]
    } else if lum < min_lum {
        let lift = min_lum - lum;
        [rgb[0] + lift, rgb[1] + lift, rgb[2] + lift]
    } else {
        rgb
    };
    [
        scaled[0].clamp(0.02, 0.98),
        scaled[1].clamp(0.02, 0.98),
        scaled[2].clamp(0.02, 0.98),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_deterministic_film_grain_texture() {
        let a = generate_film_grain_rgba();
        let b = generate_film_grain_rgba();
        assert_eq!(a.len(), (GRAIN_SIZE * GRAIN_SIZE * 4) as usize);
        assert_eq!(a, b);
        assert!(a.iter().step_by(4).any(|&v| v < 80));
        assert!(a.iter().step_by(4).any(|&v| v > 180));
    }

    #[test]
    fn extract_palette_reports_high_luminance_for_white_cover() {
        let white = vec![248u8; 32 * 32 * 4];
        let pal = extract_palette(&white);
        assert!(pal.avg_luminance > 0.55);
        let base_lum = 0.2126 * pal.base[0] + 0.7152 * pal.base[1] + 0.0722 * pal.base[2];
        assert!(base_lum <= 0.16);
    }

    #[test]
    fn control_hit_test_identifies_prev_play_next_buttons() {
        let cfg = MusicRenderConfig::default();
        let layout = compute_stage_layout(1920, 1080, &cfg);
        let (cx, cy, gap) = (layout.controls[0], layout.controls[1], layout.controls[3]);
        assert_eq!(
            layout.hit_test_control(cx, cy, true),
            Some(MusicControlButton::PlayPause)
        );
        assert_eq!(
            layout.hit_test_control(cx - gap, cy, true),
            Some(MusicControlButton::Previous)
        );
        assert_eq!(
            layout.hit_test_control(cx + gap, cy, true),
            Some(MusicControlButton::Next)
        );
        assert_eq!(layout.hit_test_control(10.0, 10.0, true), None);
        assert_eq!(layout.hit_test_control(cx, cy, false), None);
    }
}
