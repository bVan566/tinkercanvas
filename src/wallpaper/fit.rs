//! Fitting a picture of any shape to a screen. Pure arithmetic: where the
//! picture goes, and what fills the space around it. A picture is never
//! stretched out of shape; only its size and place change.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Method {
    /// Crops a picture that nearly fits, and surrounds one that does not.
    #[default]
    Auto,
    /// The whole picture, with black beside it.
    Original,
    /// Fills the screen, cutting the same off both sides.
    Fill,
    /// Fills the screen, keeping what stands out.
    Smart,
    /// The whole picture, with its own colours beside it.
    Colour,
    /// The whole picture over a blurred, enlarged copy.
    Blur,
    /// The whole picture, with its edges continued in reflection.
    Mirror,
    /// Placed by hand.
    Manual,
}

/// In the order the interface lists them.
pub const METHODS: [Method; 8] = [
    Method::Auto,
    Method::Fill,
    Method::Smart,
    Method::Original,
    Method::Colour,
    Method::Blur,
    Method::Mirror,
    Method::Manual,
];

impl Method {
    pub fn id(self) -> &'static str {
        match self {
            Method::Auto => "auto",
            Method::Original => "original",
            Method::Fill => "fill",
            Method::Smart => "smart",
            Method::Colour => "colour",
            Method::Blur => "blur",
            Method::Mirror => "mirror",
            Method::Manual => "manual",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        METHODS.into_iter().find(|m| m.id() == s.trim().to_ascii_lowercase())
    }
}

/// What is beside a picture that does not cover the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Backdrop {
    #[default]
    Blur,
    Colour,
    Mirror,
    Black,
}

pub const BACKDROPS: [Backdrop; 4] = [Backdrop::Blur, Backdrop::Colour, Backdrop::Mirror, Backdrop::Black];

impl Backdrop {
    pub fn id(self) -> &'static str {
        match self {
            Backdrop::Blur => "blur",
            Backdrop::Colour => "colour",
            Backdrop::Mirror => "mirror",
            Backdrop::Black => "black",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        BACKDROPS.into_iter().find(|b| b.id() == s.trim().to_ascii_lowercase())
    }
}

/// A placement by hand.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Manual {
    /// At 1 the whole picture is just visible.
    pub zoom: f32,
    /// From 0, where its left edge is at the screen's, to 1 for the right.
    pub x: f32,
    pub y: f32,
    pub backdrop: Backdrop,
}

pub const ZOOM: (f32, f32) = (0.4, 4.0);

impl Default for Manual {
    fn default() -> Self {
        Self { zoom: 1.0, x: 0.5, y: 0.5, backdrop: Backdrop::Blur }
    }
}

impl Manual {
    /// Files may be edited by hand.
    fn tidy(self) -> Self {
        let within = |v: f32, lo: f32, hi: f32, or: f32| if v.is_finite() { v.clamp(lo, hi) } else { or };
        Self {
            zoom: within(self.zoom, ZOOM.0, ZOOM.1, 1.0),
            x: within(self.x, 0.0, 1.0, 0.5),
            y: within(self.y, 0.0, 1.0, 0.5),
            ..self
        }
    }
}

/// A picture's own choice, instead of the general one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Fit {
    pub method: Method,
    #[serde(default)]
    pub manual: Manual,
}

/// The general choice, and what [`Method::Auto`] does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Preference {
    pub method: Method,
    /// The largest part of a picture that Auto may cut off.
    pub crop: f32,
    /// What Auto puts beside a picture that would lose more.
    pub backdrop: Backdrop,
}

impl Default for Preference {
    fn default() -> Self {
        Self { method: Method::Auto, crop: 0.3, backdrop: Backdrop::Blur }
    }
}

/// Where the whole picture goes on the screen, in pixels. It may reach over
/// the edges.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

/// Fully decided: nothing here depends on settings any more.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Recipe {
    /// Covers the screen. `smart` looks for the part to keep.
    Cover {
        smart: bool,
    },
    Whole(Backdrop),
    Manual(Manual),
}

pub fn decide(own: Option<Fit>, general: &Preference, picture: (u32, u32), screen: (u32, u32)) -> Recipe {
    let fit = own.unwrap_or(Fit { method: general.method, ..Default::default() });
    let whole = |b| if cropped(picture, screen) < 0.002 { Recipe::Cover { smart: false } } else { Recipe::Whole(b) };
    match fit.method {
        // Nothing to place without a placement.
        Method::Manual if own.is_some() => Recipe::Manual(fit.manual.tidy()),
        Method::Auto | Method::Manual => {
            let smart = Recipe::Cover { smart: true };
            if cropped(picture, screen) <= general.crop { smart } else { whole(general.backdrop) }
        }
        Method::Fill => Recipe::Cover { smart: false },
        Method::Smart => Recipe::Cover { smart: true },
        Method::Original => whole(Backdrop::Black),
        Method::Colour => whole(Backdrop::Colour),
        Method::Blur => whole(Backdrop::Blur),
        Method::Mirror => whole(Backdrop::Mirror),
    }
}

/// The part of a picture that is lost when it fills the screen, from 0.
pub fn cropped(picture: (u32, u32), screen: (u32, u32)) -> f32 {
    let aspect = |(w, h): (u32, u32)| w.max(1) as f32 / h.max(1) as f32;
    let (a, b) = (aspect(picture), aspect(screen));
    1.0 - (a / b).min(b / a)
}

/// `focus` is the place [`focus`] found, for a smart crop.
pub fn place(recipe: &Recipe, picture: (u32, u32), screen: (u32, u32), focus: (f32, f32)) -> (Place, Backdrop) {
    let (w, h) = (picture.0.max(1) as f64, picture.1.max(1) as f64);
    let (sw, sh) = (screen.0.max(1) as f64, screen.1.max(1) as f64);
    let (all, cover) = ((sw / w).min(sh / h), (sw / w).max(sh / h));
    let (scale, (x, y), backdrop) = match recipe {
        Recipe::Cover { smart } => (cover, if *smart { focus } else { (0.5, 0.5) }, Backdrop::Black),
        Recipe::Whole(b) => (all, (0.5, 0.5), *b),
        Recipe::Manual(m) => (all * m.zoom as f64, (m.x, m.y), m.backdrop),
    };
    // No gap of a pixel at the edges of one that is meant to cover.
    let size = |v: f64, s: f64| {
        let r = (v * scale).round().max(1.0);
        if matches!(recipe, Recipe::Cover { .. }) { r.max(s) } else { r }
    };
    let (pw, ph) = (size(w, sw), size(h, sh));
    let at = |space: f64, part: f32| (space * part as f64).round() as i32;
    (Place { x: at(sw - pw, x), y: at(sh - ph, y), w: pw as u32, h: ph as u32 }, backdrop)
}

/// Pixels as blue, green, red and one unused byte.
#[derive(Clone, Debug, PartialEq)]
pub struct Raster {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u8>,
}

impl Raster {
    fn at(&self, x: usize, y: usize) -> [f32; 3] {
        let i = (y * self.w as usize + x) * 4;
        [self.px[i] as f32, self.px[i + 1] as f32, self.px[i + 2] as f32]
    }
}

/// Where the subject of a picture seems to be, so that a crop for the screen
/// keeps it: positions as in [`Manual`]. Looks for what differs from the
/// picture as a whole and for detail, as a person's eye does first; it does
/// not know what things are. `sample` is the whole picture, much reduced.
pub fn focus(sample: &Raster, screen: (u32, u32)) -> (f32, f32) {
    let (w, h) = (sample.w as usize, sample.h as usize);
    if w < 4 || h < 4 {
        return (0.5, 0.5);
    }
    // Lightness and two colour differences tell hues apart better than RGB.
    let cells: Vec<[f32; 3]> = (0..w * h)
        .map(|i| {
            let [b, g, r] = sample.at(i % w, i / w);
            [(r + g + b) / 3.0, r - g, (r + g) / 2.0 - b]
        })
        .collect();
    let mut mean = [0.0; 3];
    cells.iter().for_each(|c| (0..3).for_each(|k| mean[k] += c[k] / cells.len() as f32));
    let apart = |a: &[f32; 3], b: &[f32; 3]| (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f32>().sqrt();
    let mut weight: Vec<f32> = (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let right = if x + 1 < w { apart(&cells[i], &cells[i + 1]) } else { 0.0 };
            let below = if y + 1 < h { apart(&cells[i], &cells[i + w]) } else { 0.0 };
            apart(&cells[i], &mean) + (right + below) * 0.7
        })
        .collect();
    // Only what stands out counts, not a wide and even sky.
    let usual = weight.iter().sum::<f32>() / weight.len() as f32;
    weight.iter_mut().for_each(|v| *v = (*v - usual * 1.1).max(0.0));
    let columns: Vec<f32> = (0..w).map(|x| (0..h).map(|y| weight[y * w + x]).sum()).collect();
    let rows: Vec<f32> = (0..h).map(|y| (0..w).map(|x| weight[y * w + x]).sum()).collect();

    let aspect = w as f32 / h as f32;
    let wanted = screen.0.max(1) as f32 / screen.1.max(1) as f32;
    if aspect > wanted { (window(&columns, wanted / aspect), 0.5) } else { (0.5, window(&rows, aspect / wanted)) }
}

/// The place of a window over `part` of a profile that holds the most, best
/// towards its middle.
fn window(profile: &[f32], part: f32) -> f32 {
    let n = profile.len();
    let size = ((n as f32 * part).round() as usize).clamp(1, n);
    let steps = n - size;
    if steps == 0 || profile.iter().sum::<f32>() <= f32::EPSILON {
        return 0.5;
    }
    let half = size as f32 / 2.0;
    let value = |start: usize| -> f32 {
        let inside: f32 = (0..size)
            .map(|i| {
                let off = (i as f32 + 0.5 - half) / half;
                profile[start + i] * (1.0 - 0.6 * off * off)
            })
            .sum();
        // Between equals, the middle of the picture.
        inside * (1.0 - 0.08 * (start as f32 / steps as f32 * 2.0 - 1.0).abs())
    };
    let best = (0..=steps).map(|s| (s, value(s))).fold((0, f32::MIN), |a, b| if b.1 > a.1 { b } else { a });
    best.0 as f32 / steps as f32
}

/// A part of the picture, in fractions of its width and height, as so many pixels.
pub type Part = (f64, f64, f64, f64);

/// Makes the finished wallpaper. `fetch` gives a part of the picture at a
/// size; it is called for no more than is seen.
pub fn compose<E>(
    place: Place,
    backdrop: Backdrop,
    screen: (u32, u32),
    mut fetch: impl FnMut(Part, u32, u32) -> Result<Raster, E>,
) -> Result<Raster, E> {
    let (sw, sh) = (screen.0 as i32, screen.1 as i32);
    let (x0, y0) = (place.x.clamp(0, sw - 1), place.y.clamp(0, sh - 1));
    let x1 = (place.x + place.w as i32).clamp(x0 + 1, sw);
    let y1 = (place.y + place.h as i32).clamp(y0 + 1, sh);
    let part = |from: i32, to: i32, at: i32, size: u32| {
        let start = (from - at) as f64 / size as f64;
        (start.clamp(0.0, 1.0), ((to - from) as f64 / size as f64).min(1.0))
    };
    let ((px, pw), (py, ph)) = (part(x0, x1, place.x, place.w), part(y0, y1, place.y, place.h));
    let front = fetch((px, py, pw, ph), (x1 - x0) as u32, (y1 - y0) as u32)?;
    if (front.w, front.h) == screen {
        return Ok(front);
    }
    let mut out = Raster { w: screen.0, h: screen.1, px: vec![0; (screen.0 * screen.1 * 4) as usize] };
    let (x0, y0) = (x0 as usize, y0 as usize);
    match backdrop {
        Backdrop::Black => {}
        Backdrop::Colour => colours(&mut out, &front, x0, y0),
        Backdrop::Mirror => mirror(&mut out, &front, x0, y0),
        Backdrop::Blur => {
            // The middle of the picture, as large as the screen but with few pixels.
            let aspect = (place.w as f64 / place.h as f64) / (screen.0 as f64 / screen.1 as f64);
            let (w, h) = if aspect > 1.0 { (1.0 / aspect, 1.0) } else { (1.0, aspect) };
            let small = reduced(screen, 20);
            let copy = fetch(((1.0 - w) / 2.0, (1.0 - h) / 2.0, w, h), small.0, small.1)?;
            let soft = Soft::of(&copy, 3);
            let shade = screen.1 as f32 * 0.035;
            fill(&mut out, &front, x0, y0, |x, y, away| {
                let near = (1.0 - away / shade).max(0.0);
                soft.at(x, y).map(|v| v * 0.72 * (1.0 - 0.4 * near * near))
            });
        }
    }
    lay(&mut out, &front, x0, y0);
    Ok(out)
}

fn reduced(screen: (u32, u32), by: u32) -> (u32, u32) {
    ((screen.0 / by).max(4), (screen.1 / by).max(4))
}

/// Puts the picture in its place.
fn lay(out: &mut Raster, front: &Raster, x0: usize, y0: usize) {
    let (w, row) = (out.w as usize * 4, front.w as usize * 4);
    for (y, line) in front.px.chunks_exact(row).enumerate() {
        let i = (y0 + y) * w + x0 * 4;
        out.px[i..i + row].copy_from_slice(line);
    }
}

/// Colours every pixel beside the picture. `colour` is given its place on the
/// screen, from 0 to 1, and how many pixels it is away from the picture.
fn fill(out: &mut Raster, front: &Raster, x0: usize, y0: usize, colour: impl Fn(f32, f32, f32) -> [f32; 3]) {
    let (w, h) = (out.w as usize, out.h as usize);
    let (x1, y1) = (x0 + front.w as usize, y0 + front.h as usize);
    let beyond = |v: usize, from: usize, to: usize| if v < from { from - v } else { (v + 1).saturating_sub(to) };
    let mut noise = 0x9e37_79b9u32;
    for y in 0..h {
        let dy = beyond(y, y0, y1);
        for x in 0..w {
            let dx = beyond(x, x0, x1);
            if dx == 0 && dy == 0 {
                continue;
            }
            let away = ((dx * dx + dy * dy) as f32).sqrt();
            let c = colour((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32, away);
            // A little noise, or soft changes of colour would show steps.
            noise ^= noise << 13;
            noise ^= noise >> 17;
            noise ^= noise << 5;
            let grain = (noise >> 24) as f32 / 256.0;
            let i = (y * w + x) * 4;
            (0..3).for_each(|k| out.px[i + k] = (c[k] + grain).clamp(0.0, 255.0) as u8);
        }
    }
}

/// Carries on with the colours at the picture's edges, each side with its own.
fn colours(out: &mut Raster, front: &Raster, x0: usize, y0: usize) {
    let (fw, fh) = (front.w as usize, front.h as usize);
    let (sw, sh) = (out.w as f32, out.h as f32);
    let deep = |n: usize| (n / 40).clamp(1, 24).min(n);
    let mean = |xs: std::ops::Range<usize>, ys: std::ops::Range<usize>| {
        let n = (xs.len() * ys.len()).max(1) as f32;
        let mut sum = [0.0; 3];
        for y in ys {
            for x in xs.clone() {
                let c = front.at(x, y);
                (0..3).for_each(|k| sum[k] += c[k] / n);
            }
        }
        sum
    };
    let (dx, dy) = (deep(fw), deep(fh));
    let left = smooth((0..fh).map(|y| mean(0..dx, y..y + 1)).collect());
    let right = smooth((0..fh).map(|y| mean(fw - dx..fw, y..y + 1)).collect());
    let top = smooth((0..fw).map(|x| mean(x..x + 1, 0..dy)).collect());
    let bottom = smooth((0..fw).map(|x| mean(x..x + 1, fh - dy..fh)).collect());
    let whole = |side: &[[f32; 3]]| {
        let mut sum = [0.0; 3];
        side.iter().for_each(|c| (0..3).for_each(|k| sum[k] += c[k] / side.len() as f32));
        sum
    };
    let means = [whole(&left), whole(&right), whole(&top), whole(&bottom)];
    let (x1, y1) = (x0 + fw, y0 + fh);
    let reach = (sw - fw as f32).max(sh - fh as f32) / 2.0;
    fill(out, front, x0, y0, |x, y, away| {
        let (x, y) = ((x * sw) as usize, (y * sh) as usize);
        let (ix, iy) = (x.clamp(x0, x1 - 1) - x0, y.clamp(y0, y1 - 1) - y0);
        let across = if x < x0 { Some((left[iy], means[0])) } else { (x >= x1).then(|| (right[iy], means[1])) };
        let along = if y < y0 { Some((top[ix], means[2])) } else { (y >= y1).then(|| (bottom[ix], means[3])) };
        let (edge, side) = match (across, along) {
            (Some(a), Some(b)) => (blend(a.0, b.0, 0.5), blend(a.1, b.1, 0.5)),
            (Some(a), None) | (None, Some(a)) => a,
            (None, None) => return [0.0; 3],
        };
        let t = ease((away / reach.max(1.0)).min(1.0));
        blend(edge, side, t * 0.75).map(|v| v * (1.0 - 0.22 * t))
    });
}

/// Continues the picture in reflection, softer the further from it.
fn mirror(out: &mut Raster, front: &Raster, x0: usize, y0: usize) {
    let (w, h) = (out.w as usize, out.h as usize);
    let (fw, fh) = (front.w as usize, front.h as usize);
    let back = |v: usize, from: usize, n: usize| {
        let i = (v as i64 - from as i64).rem_euclid(2 * n as i64) as usize;
        if i < n { i } else { 2 * n - 1 - i }
    };
    // Enough of the whole for the soft copy; every pixel would not show.
    let small = reduced((out.w, out.h), 12);
    let mut copy = Raster { w: small.0, h: small.1, px: vec![0; (small.0 * small.1 * 4) as usize] };
    let (cw, ch) = (small.0 as usize, small.1 as usize);
    for y in 0..ch {
        for x in 0..cw {
            let mut sum = [0.0; 3];
            for (i, j) in (0..16).map(|n| (n % 4 * 2 + 1, n / 4 * 2 + 1)) {
                let c = front.at(back((x * 8 + i) * w / (cw * 8), x0, fw), back((y * 8 + j) * h / (ch * 8), y0, fh));
                (0..3).for_each(|k| sum[k] += c[k] / 16.0);
            }
            (0..3).for_each(|k| copy.px[(y * cw + x) * 4 + k] = sum[k] as u8);
        }
    }
    let soft = Soft::of(&copy, 2);
    let reach = (w - fw).max(h - fh) as f32 / 2.0;
    fill(out, front, x0, y0, |x, y, away| {
        let sharp = front.at(back((x * w as f32) as usize, x0, fw), back((y * h as f32) as usize, y0, fh));
        let t = (away / reach.max(1.0)).min(1.0);
        blend(sharp, soft.at(x, y), ease((t * 2.6).min(1.0))).map(|v| v * (1.0 - 0.3 * t))
    });
}

fn blend(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t)
}

fn ease(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

/// An edge's colours without its small details.
fn smooth(mut line: Vec<[f32; 3]>) -> Vec<[f32; 3]> {
    let reach = line.len() / 14;
    for _ in 0..3 {
        line = averaged(&line, reach);
    }
    line
}

/// The mean of each value and `reach` neighbours to both sides.
fn averaged(line: &[[f32; 3]], reach: usize) -> Vec<[f32; 3]> {
    let n = line.len();
    let get = |i: i64| line[i.clamp(0, n as i64 - 1) as usize];
    let count = (2 * reach + 1) as f32;
    let mut sum = [0.0f32; 3];
    for i in -(reach as i64)..=reach as i64 {
        (0..3).for_each(|k| sum[k] += get(i)[k]);
    }
    (0..n as i64)
        .map(|i| {
            let mean = sum.map(|v| v / count);
            let (add, drop) = (get(i + reach as i64 + 1), get(i - reach as i64));
            (0..3).for_each(|k| sum[k] += add[k] - drop[k]);
            mean
        })
        .collect()
}

/// A blurred copy with few pixels, read smoothly at any place.
struct Soft {
    w: usize,
    h: usize,
    px: Vec<[f32; 3]>,
}

impl Soft {
    fn of(r: &Raster, reach: usize) -> Self {
        let (w, h) = (r.w as usize, r.h as usize);
        let mut px: Vec<[f32; 3]> = (0..w * h).map(|i| r.at(i % w, i / w)).collect();
        for _ in 0..3 {
            px = px.chunks_exact(w).flat_map(|row| averaged(row, reach)).collect();
            for x in 0..w {
                let column: Vec<_> = (0..h).map(|y| px[y * w + x]).collect();
                averaged(&column, reach).into_iter().enumerate().for_each(|(y, c)| px[y * w + x] = c);
            }
        }
        Self { w, h, px }
    }

    fn at(&self, x: f32, y: f32) -> [f32; 3] {
        let axis = |v: f32, n: usize| {
            let p = (v * n as f32 - 0.5).clamp(0.0, (n - 1) as f32);
            let i = (p as usize).min(n - 1);
            (i, (i + 1).min(n - 1), p - i as f32)
        };
        let ((x0, x1, tx), (y0, y1, ty)) = (axis(x, self.w), axis(y, self.h));
        let row = |y: usize| blend(self.px[y * self.w + x0], self.px[y * self.w + x1], tx);
        blend(row(y0), row(y1), ty)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: (u32, u32) = (1920, 1080);

    fn general(method: Method) -> Preference {
        Preference { method, ..Default::default() }
    }

    #[test]
    fn nothing_is_ever_stretched() {
        for picture in [(4000, 3000), (3000, 4000), (800, 800), (5120, 1440), (640, 480), (1, 900), (97, 31)] {
            for screen in [SCREEN, (1080, 1920), (3440, 1440), (1366, 768)] {
                for method in METHODS {
                    let own = Fit { method, manual: Manual { zoom: 1.7, x: 0.2, y: 0.9, ..Default::default() } };
                    let recipe = decide(Some(own), &general(Method::Auto), picture, screen);
                    let (p, _) = place(&recipe, picture, screen, (0.3, 0.8));
                    let (sx, sy) = (p.w as f64 / picture.0 as f64, p.h as f64 / picture.1 as f64);
                    // Whole pixels are all that may differ.
                    let slack = (1.0 / p.w as f64 + 1.0 / p.h as f64) * 1.01;
                    assert!((sx / sy - 1.0).abs() <= slack, "{method:?} {picture:?} {screen:?} {p:?}");
                    if matches!(recipe, Recipe::Cover { .. }) {
                        assert!(p.x <= 0 && p.y <= 0);
                        assert!(p.x + p.w as i32 >= screen.0 as i32 && p.y + p.h as i32 >= screen.1 as i32);
                    }
                }
            }
        }
    }

    #[test]
    fn auto_crops_little_and_surrounds_the_rest() {
        let auto = |picture| decide(None, &general(Method::Auto), picture, SCREEN);
        assert_eq!(auto((3840, 2160)), Recipe::Cover { smart: true });
        assert_eq!(auto((4000, 3000)), Recipe::Cover { smart: true });
        assert_eq!(auto((2000, 2000)), Recipe::Whole(Backdrop::Blur));
        assert_eq!(auto((1080, 1920)), Recipe::Whole(Backdrop::Blur));
        assert_eq!(auto((5120, 1440)), Recipe::Whole(Backdrop::Blur));
        let strict = Preference { crop: 0.0, backdrop: Backdrop::Colour, ..Default::default() };
        assert_eq!(decide(None, &strict, (4000, 3000), SCREEN), Recipe::Whole(Backdrop::Colour));
        // Its own choice wins; a picture of the right shape has nothing beside it.
        let own = Fit { method: Method::Fill, ..Default::default() };
        assert_eq!(decide(Some(own), &strict, (500, 900), SCREEN), Recipe::Cover { smart: false });
        assert_eq!(decide(None, &general(Method::Blur), (1280, 720), SCREEN), Recipe::Cover { smart: false });
    }

    /// Grey, with a red square at a place.
    fn sample(w: u32, h: u32, at: (u32, u32)) -> Raster {
        let px = (0..w * h).flat_map(|i| {
            let inside = (at.0..at.0 + 10).contains(&(i % w)) && (at.1..at.1 + 10).contains(&(i / w));
            if inside { [20, 20, 230, 0] } else { [120, 120, 120, 0] }
        });
        Raster { w, h, px: px.collect() }
    }

    #[test]
    fn a_smart_crop_keeps_the_subject() {
        let keeps = |size: (u32, u32), at: (u32, u32), screen: (u32, u32)| {
            let f = focus(&sample(size.0, size.1, at), screen);
            let (p, _) = place(&Recipe::Cover { smart: true }, size, screen, f);
            let scale = p.w as f32 / size.0 as f32;
            let (left, top) = (p.x as f32 + at.0 as f32 * scale, p.y as f32 + at.1 as f32 * scale);
            let side = 10.0 * scale;
            left >= -1.0 && top >= -1.0 && left + side <= screen.0 as f32 + 1.0 && top + side <= screen.1 as f32 + 1.0
        };
        assert!(keeps((64, 96), (20, 2), SCREEN), "near the top of a portrait");
        assert!(keeps((64, 96), (20, 84), SCREEN), "near its bottom");
        assert!(keeps((96, 27), (2, 8), (1080, 1080)), "at the left of a panorama");
        assert!(keeps((96, 27), (84, 8), (1080, 1080)), "at its right");
        let plain = Raster { w: 40, h: 80, px: vec![90; 40 * 80 * 4] };
        assert_eq!(focus(&plain, SCREEN), (0.5, 0.5), "nothing stands out");
    }

    /// One colour to the left, another to the right.
    fn fetch(_: Part, w: u32, h: u32) -> Result<Raster, ()> {
        let px = (0..w * h).flat_map(|i| if i % w < w / 2 { [200, 40, 10, 0] } else { [10, 60, 210, 0] });
        Ok(Raster { w, h, px: px.collect() })
    }

    #[test]
    fn the_space_beside_a_picture_is_filled_from_it() {
        let (picture, screen) = ((300, 300), (320, 180));
        for backdrop in BACKDROPS {
            let (p, b) = place(&Recipe::Whole(backdrop), picture, screen, (0.5, 0.5));
            assert_eq!((p.x, p.y, p.w, p.h), (70, 0, 180, 180));
            let out = compose(p, b, screen, fetch).unwrap();
            assert_eq!((out.w, out.h, out.px.len()), (320, 180, 320 * 180 * 4));
            assert_eq!(out.at(71, 90), [200.0, 40.0, 10.0], "the picture itself is untouched");
            let (left, right) = (out.at(5, 90), out.at(314, 90));
            if backdrop == Backdrop::Black {
                assert_eq!((left, right), ([0.0; 3], [0.0; 3]));
            } else {
                assert!(left[0] > left[2] && right[2] > right[0], "{backdrop:?} {left:?} {right:?}");
            }
        }
    }

    #[test]
    fn a_small_picture_may_have_space_all_around() {
        let m = Manual { zoom: 0.5, x: 0.0, y: 1.0, backdrop: Backdrop::Mirror };
        let (p, b) = place(&Recipe::Manual(m), (300, 300), (320, 180), (0.5, 0.5));
        assert_eq!((p.x, p.y, p.w, p.h), (0, 90, 90, 90));
        for backdrop in [b, Backdrop::Colour, Backdrop::Blur] {
            let out = compose(p, backdrop, (320, 180), fetch).unwrap();
            assert!(out.at(319, 0).iter().sum::<f32>() > 20.0);
        }
    }

    #[test]
    fn only_what_is_seen_is_fetched() {
        let m = Manual { zoom: 4.0, x: 1.0, y: 0.0, backdrop: Backdrop::Blur };
        let (p, b) = place(&Recipe::Manual(m), (1920, 1080), (192, 108), (0.5, 0.5));
        let out = compose(p, b, (192, 108), |part, w, h| {
            assert_eq!(part, (0.75, 0.0, 0.25, 0.25));
            fetch(part, w, h)
        });
        assert_eq!(out.unwrap().w, 192);
    }

    #[test]
    fn names_round_trip_and_odd_values_are_tamed() {
        METHODS.iter().for_each(|m| assert_eq!(Method::parse(m.id()), Some(*m)));
        BACKDROPS.iter().for_each(|b| assert_eq!(Backdrop::parse(b.id()), Some(*b)));
        let odd = Manual { zoom: f32::NAN, x: -4.0, y: 9.0, backdrop: Backdrop::Black }.tidy();
        assert_eq!((odd.zoom, odd.x, odd.y), (1.0, 0.0, 1.0));
    }
}
