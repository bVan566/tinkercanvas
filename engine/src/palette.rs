//! Derives interface colours from a picture. Pure arithmetic on a reduced copy; finding and decoding the wallpaper is [`crate::native::wallpaper`]'s.
//!
//! Hue and strength come from the picture. Lightness is where that hue is most
//! vivid, within bounds that stay readable on the dark widget surface.

/// Colours taken from the wallpaper, in the place of the configured accent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub accent: (u8, u8, u8),
    /// For a second series beside the accent, such as uploads.
    pub secondary: (u8, u8, u8),
}

/// For accents too faint for the lightness to matter.
const ACCENT_LIGHTNESS: f32 = 0.81;
/// Darker is hard to see on the surface; lighter competes with the text.
const VIVID_LIGHTNESS: (f32, f32) = (0.63, 0.88);
/// The floor keeps a muted picture's accent a colour; the ceiling is past what
/// most hues can show.
const ACCENT_CHROMA: (f32, f32) = (0.10, 0.25);
const BRIGHT_PICTURE_LIFT: f32 = 0.08;
/// Averaged over a picture, its colours are duller than they look.
const CHROMA_BOOST: f32 = 1.7;
const SECONDARY_LIGHTNESS: f32 = 0.84;
/// Less chroma than this reads as grey.
const MIN_CHROMA: f32 = 0.04;
/// Pictures with a smaller share of coloured pixels have no hue of their own.
const MIN_COLOURED: f32 = 0.02;
/// Hue of `Theme.warning` (#ffb454), and how near to it an accent may come: a
/// normal meter must never look like a warning.
const WARNING_HUE: f32 = 72.0;
const WARNING_MARGIN: f32 = 32.0;
const YELLOW_FROM: f32 = 88.0;
/// Gold duller than this is khaki, which is nearer to yellow.
const KHAKI: f32 = 0.06;
/// Hues closer than this do not read as two colours.
const DISTINCT: f32 = 45.0;
/// The share of the picture a highlight needs, and how vivid it must be on
/// average: a jacket counts, a few stray pixels or a dull shadow do not.
const MIN_HIGHLIGHT: f32 = 0.006;
const HIGHLIGHT_CHROMA: f32 = 0.08;
/// A highlight is there to stand out, so its accent is never faint.
const HIGHLIGHT_FLOOR: f32 = 0.22;
/// How far a highlight's hue may be moved to keep clear of the warning colour.
const MAX_SHIFT: f32 = 12.0;

const BINS: usize = 36;
const BIN: f32 = 360.0 / BINS as f32;

#[derive(Clone, Copy, Default)]
struct Bin {
    pixels: f32,
    chroma: f32,
    /// Chroma squared, so that vivid pixels outweigh many dull ones.
    vivid: f32,
    /// The chroma as a direction on the colour wheel.
    x: f32,
    y: f32,
}

impl Bin {
    /// The average hue, finer than the bins.
    fn hue(&self) -> f32 {
        self.y.atan2(self.x).to_degrees().rem_euclid(360.0)
    }

    /// Average chroma, led by the vivid pixels.
    fn strength(&self) -> f32 {
        self.vivid / self.chroma
    }
}

/// The picture's highlight: not the hue that fills it, which the glass already
/// takes on, but the one that stands out against that. A picture of a single
/// hue gives that hue. `None` for greyscale pictures.
pub fn extract(pixels: &[(u8, u8, u8)]) -> Option<Palette> {
    let mut bins = [Bin::default(); BINS];
    let (mut coloured, mut light) = (0usize, 0.0);
    for &rgb in pixels {
        let (l, c, h) = to_lch(rgb);
        light += l;
        // Near black and near white, hue is mostly compression noise.
        if c < MIN_CHROMA || !(0.15..=0.97).contains(&l) {
            continue;
        }
        coloured += 1;
        let b = &mut bins[(h / BIN) as usize % BINS];
        b.pixels += 1.0;
        b.chroma += c;
        b.vivid += c * c;
        b.x += c * h.to_radians().cos();
        b.y += c * h.to_radians().sin();
    }
    let total = pixels.len() as f32;
    if coloured == 0 || (coloured as f32) < total * MIN_COLOURED {
        return None;
    }
    // Neighbouring bins count half, so a hue on a boundary is not split.
    let hues: Vec<(f32, Bin)> = (0..BINS)
        .map(|i| {
            let (a, b, c) = (bins[(i + BINS - 1) % BINS], bins[i], bins[(i + 1) % BINS]);
            let sum = |f: fn(&Bin) -> f32| f(&b) + (f(&a) + f(&c)) / 2.0;
            let bin = Bin {
                pixels: sum(|b| b.pixels),
                chroma: sum(|b| b.chroma),
                vivid: sum(|b| b.vivid),
                x: sum(|b| b.x),
                y: sum(|b| b.y),
            };
            (bin.hue(), bin)
        })
        .filter(|(_, b)| b.pixels > 0.0)
        .collect();
    let &(main, main_bin) = hues.iter().max_by(|a, b| a.1.chroma.total_cmp(&b.1.chroma))?;

    let main_clear = match main_bin.strength() {
        s if s < KHAKI && hue_distance(main, WARNING_HUE) < WARNING_MARGIN => WARNING_HUE + WARNING_MARGIN,
        _ => clear_of_warning(main),
    };

    // The most vivid and the furthest from all the hues given.
    let highlight = |from: &[f32]| {
        let apart = |h: f32| from.iter().map(|f| hue_distance(h, *f)).fold(180.0, f32::min);
        hues.iter()
            .filter(|(_, b)| b.pixels >= total * MIN_HIGHLIGHT && b.strength() >= HIGHLIGHT_CHROMA)
            // One that has to move far is no longer a colour of the picture.
            .filter(|(h, _)| hue_distance(*h, clear_of_warning(*h)) <= MAX_SHIFT)
            .filter(|(h, _)| apart(*h) >= DISTINCT && apart(clear_of_warning(*h)) >= DISTINCT)
            .max_by(|a, b| {
                let score = |(h, b): &(f32, Bin)| b.vivid * apart(*h).powi(2);
                score(a).total_cmp(&score(b))
            })
            .copied()
    };
    let (hue, bin) = highlight(&[main]).unwrap_or((main, main_bin));
    let accent = if hue == main { main_clear } else { clear_of_warning(hue) };
    let second = if hue == main {
        None
    } else {
        highlight(&[main, accent])
            .map(|(h, _)| clear_of_warning(h))
            .or(Some(main_clear).filter(|h| hue_distance(*h, accent) >= DISTINCT))
    };
    let floor = if hue == main { ACCENT_CHROMA.0 } else { HIGHLIGHT_FLOOR };
    let chroma = (bin.strength() * CHROMA_BOOST).clamp(floor, ACCENT_CHROMA.1);
    Some(Palette {
        accent: vivid(chroma, accent, light / total),
        secondary: match second {
            Some(h) => from_lch(SECONDARY_LIGHTNESS, 0.12, h),
            // A pale tint of the accent stays tellable from it.
            None => from_lch(0.88, 0.03, accent),
        },
    })
}

fn hue_distance(a: f32, b: f32) -> f32 {
    let d = (a - b).rem_euclid(360.0);
    d.min(360.0 - d)
}

/// Moves a hue too close to the warning colour to one side of it: yellows to
/// yellow, but gold and amber to orange, which is nearer to the eye.
fn clear_of_warning(h: f32) -> f32 {
    match h - WARNING_HUE {
        d if d.abs() >= WARNING_MARGIN => h,
        d if d < YELLOW_FROM - WARNING_HUE => WARNING_HUE - WARNING_MARGIN,
        _ => WARNING_HUE + WARNING_MARGIN,
    }
}

// --- OKLCH: lightness, chroma and hue as the eye sees them -------------------

fn to_linear(v: u8) -> f32 {
    let v = v as f32 / 255.0;
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

fn to_lch((r, g, b): (u8, u8, u8)) -> (f32, f32, f32) {
    let (r, g, b) = (to_linear(r), to_linear(g), to_linear(b));
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    let a = 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s;
    let b = 0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s;
    let light = 0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s;
    (light, a.hypot(b), b.atan2(a).to_degrees().rem_euclid(360.0))
}

/// The hue near the lightness where it is most vivid, as light red is pink but
/// light green still green; the weaker the chroma, the less that matters and the
/// lighter it stays. Behind glass, a bright picture makes bright tiles, which a
/// dark accent sinks into.
fn vivid(chroma: f32, hue: f32, picture_lightness: f32) -> (u8, u8, u8) {
    let (low, high) = VIVID_LIGHTNESS;
    let low = low + ((picture_lightness - 0.5) / 0.35).clamp(0.0, 1.0) * BRIGHT_PICTURE_LIFT;
    let most = |l: &f32| to_lch(from_lch(*l, 0.4, hue)).1;
    let peak = (0..=16)
        .map(|i| high - (high - low) * i as f32 / 16.0)
        .max_by(|a, b| most(a).total_cmp(&most(b)))
        .unwrap_or(ACCENT_LIGHTNESS);
    let pull = ((chroma - ACCENT_CHROMA.0) / 0.08).clamp(0.0, 1.0);
    from_lch(ACCENT_LIGHTNESS + (peak - ACCENT_LIGHTNESS) * pull, chroma, hue)
}

/// The colour on screen, with as much of the chroma as sRGB can show.
fn from_lch(light: f32, mut chroma: f32, hue: f32) -> (u8, u8, u8) {
    let (sin, cos) = hue.to_radians().sin_cos();
    loop {
        let (a, b) = (chroma * cos, chroma * sin);
        let l = (light + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
        let m = (light - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
        let s = (light - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
        let rgb = [
            4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s,
            -1.268_438 * l + 2.609_757_4 * m - 0.341_319_4 * s,
            -0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s,
        ];
        if chroma <= 0.0 || rgb.iter().all(|v| (-0.001..=1.001).contains(v)) {
            let [r, g, b] = rgb.map(|v| {
                let v = v.clamp(0.0, 1.0);
                let v = if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
                (v * 255.0).round() as u8
            });
            return (r, g, b);
        }
        chroma -= 0.005;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WARNING: (u8, u8, u8) = (0xff, 0xb4, 0x54);
    const SURFACE: (u8, u8, u8) = (0x12, 0x15, 0x1b);

    fn contrast(a: (u8, u8, u8), b: (u8, u8, u8)) -> f32 {
        let y = |c: (u8, u8, u8)| 0.2126 * to_linear(c.0) + 0.7152 * to_linear(c.1) + 0.0722 * to_linear(c.2) + 0.05;
        y(a).max(y(b)) / y(a).min(y(b))
    }

    #[test]
    fn takes_the_hue_of_the_picture() {
        for rgb in [(20, 60, 200), (10, 120, 60), (150, 20, 120), (200, 20, 40)] {
            let p = extract(&[rgb; 100]).unwrap();
            assert!(hue_distance(to_lch(p.accent).2, to_lch(rgb).2) < 10.0, "{rgb:?} gave {p:?}");
        }
    }

    #[test]
    fn bold_pictures_get_bold_accents() {
        let chroma = |rgb| to_lch(extract(&[rgb; 100]).unwrap().accent).1;
        assert!(chroma((200, 20, 30)) > 0.2, "red, not pink");
        assert!(chroma((20, 60, 200)) > 0.15);
        assert!(chroma((120, 80, 75)) < 0.12, "muted stays muted");
    }

    #[test]
    fn prefers_the_highlight_to_the_hue_that_fills_the_picture() {
        let hue = |rgb| to_lch(rgb).2;
        let (yellow, blue, pink, gold, purple) =
            ((255, 221, 80), (30, 60, 200), (225, 20, 95), (190, 130, 50), (110, 40, 140));
        // Yellow, with a figure in blue and pink.
        let mut picture = vec![yellow; 800];
        picture.extend([blue; 100]);
        picture.extend([pink; 60]);
        let p = extract(&picture).unwrap();
        assert!(hue_distance(hue(p.accent), hue(blue)) < 12.0, "{p:?}");
        assert!(hue_distance(hue(p.secondary), hue(pink)) < 15.0, "{p:?}");
        // Gold lettering and a little purple on black.
        let mut picture = vec![(12, 12, 13); 800];
        picture.extend([gold; 150]);
        picture.extend([purple; 25]);
        let p = extract(&picture).unwrap();
        assert!(hue_distance(hue(p.accent), hue(purple)) < 12.0, "{p:?}");
    }

    #[test]
    fn a_highlight_must_be_worth_the_name() {
        // Grey beside a colour, stray pixels, and a neighbouring hue.
        let mut picture = vec![(200, 20, 40); 1000];
        let one = extract(&picture).unwrap();
        assert!(to_lch(one.secondary).1 < 0.05, "a tint: {one:?}");
        picture.extend([(90, 92, 100); 300]);
        picture.extend([(20, 60, 200); 3]);
        picture.extend([(210, 60, 20); 100]);
        assert!(hue_distance(to_lch(extract(&picture).unwrap().accent).2, to_lch(one.accent).2) < 10.0);
        // Amber beside orange would have to become another colour.
        let mut picture = vec![(230, 90, 20); 600];
        picture.extend([(250, 200, 60); 300]);
        let p = extract(&picture).unwrap();
        assert!(hue_distance(to_lch(p.accent).2, to_lch((230, 90, 20)).2) < 15.0, "{p:?}");
    }

    #[test]
    fn greyscale_has_no_palette() {
        assert_eq!(extract(&[]), None);
        assert_eq!(extract(&[(0, 0, 0), (128, 128, 128), (255, 255, 255)]), None);
    }

    #[test]
    fn every_hue_is_readable_and_unlike_a_warning() {
        assert!(hue_distance(to_lch(WARNING).2, WARNING_HUE) < 3.0);
        for hue in 0..360 {
            for (l, c) in [(0.3, 0.05), (0.5, 0.2), (0.9, 0.08)] {
                let Some(p) = extract(&[from_lch(l, c, hue as f32); 10]) else { continue };
                assert!(contrast(p.accent, SURFACE) >= 4.5, "{hue}: {p:?}");
                assert!(contrast(p.secondary, SURFACE) >= 7.0, "{hue}: {p:?}");
                // Dark marks on an accent, as in switches and buttons.
                assert!(contrast(p.accent, (0x0b, 0x0d, 0x10)) >= 4.5, "{hue}: {p:?}");
                assert!(hue_distance(to_lch(p.accent).2, WARNING_HUE) >= WARNING_MARGIN - 3.0, "{hue}: {p:?}");
            }
        }
    }
}
