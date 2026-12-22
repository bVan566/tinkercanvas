//! Reading and writing pictures through Windows' own codecs. A source file is
//! only ever opened for reading.

use super::fit::{Part, Raster};
use std::path::Path;
use windows::Win32::Foundation::{E_INVALIDARG, GENERIC_READ, GENERIC_WRITE};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::StructuredStorage::{PROPBAG2, PROPVARIANT};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::System::Variant::VARIANT;
use windows::core::{Error, HSTRING, Interface, PWSTR, Result, w};

/// What is taken from a folder. WebP is read by the codec in Windows 11.
const EXTENSIONS: [&str; 8] = ["jpg", "jpeg", "jfif", "png", "webp", "bmp", "tif", "tiff"];
pub const PATTERN: &str = "*.jpg;*.jpeg;*.jfif;*.png;*.webp;*.bmp;*.tif;*.tiff";
/// A picture with more pixels than this is refused rather than decoded.
const MAX_PIXELS: u64 = 400_000_000;

pub fn is_picture(path: &Path) -> bool {
    let extension = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase());
    extension.is_some_and(|e| EXTENSIONS.contains(&e.as_str()))
}

/// An opened picture. Little is decoded until a part of it is asked for.
pub struct Source {
    wic: IWICImagingFactory,
    pixels: IWICBitmapSource,
    /// For a file: each read opens it again. Windows' JPEG decoder crashes when
    /// a picture it has read reduced is then read in full, even from a new frame.
    file: Option<std::path::PathBuf>,
    /// As stored, which may be on its side.
    stored: (u32, u32),
    /// How it was held, as EXIF writes it; 1 is upright.
    orientation: u16,
    /// Upright, and in full even if `pixels` is a reduced copy.
    size: (u32, u32),
}

fn factory() -> Result<IWICImagingFactory> {
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
}

fn upright(size: (u32, u32), orientation: u16) -> (u32, u32) {
    if orientation >= 5 { (size.1, size.0) } else { size }
}

impl Source {
    pub fn open(path: &Path) -> Result<Self> {
        let wic = factory()?;
        unsafe {
            let file = HSTRING::from(path);
            let decoder = wic.CreateDecoderFromFilename(&file, None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
            let frame = decoder.GetFrame(0)?;
            let mut stored = (0, 0);
            frame.GetSize(&mut stored.0, &mut stored.1)?;
            if stored.0 == 0 || stored.1 == 0 || stored.0 as u64 * stored.1 as u64 > MAX_PIXELS {
                return Err(Error::new(E_INVALIDARG, "the picture is too large"));
            }
            let mut value = PROPVARIANT::default();
            let read = frame
                .GetMetadataQueryReader()
                .and_then(|m| m.GetMetadataByName(w!("System.Photo.Orientation"), &mut value));
            let orientation = read.ok().and_then(|_| u16::try_from(&value).ok()).unwrap_or(1);
            let orientation = if (1..=8).contains(&orientation) { orientation } else { 1 };
            let size = upright(stored, orientation);
            Ok(Self { wic, pixels: frame.cast()?, file: Some(path.to_owned()), stored, orientation, size })
        }
    }

    /// Reads from a copy made before of a picture of the given size.
    pub fn from_copy(copy: &Raster, size: (u32, u32)) -> Result<Self> {
        let wic = factory()?;
        let format = &GUID_WICPixelFormat32bppPBGRA;
        let bitmap = unsafe { wic.CreateBitmapFromMemory(copy.w, copy.h, format, copy.w * 4, &copy.px)? };
        Ok(Self { wic, pixels: bitmap.cast()?, file: None, stored: (copy.w, copy.h), orientation: 1, size })
    }

    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// The whole picture, with neither side longer than `most`.
    pub fn reduced(&self, most: u32) -> Result<Raster> {
        let (w, h) = within(self.size, (most, most));
        self.part((0.0, 0.0, 1.0, 1.0), w, h)
    }

    /// A part of the picture at a size in pixels, upright. Transparent places are black.
    pub fn part(&self, part: Part, w: u32, h: u32) -> Result<Raster> {
        let (w, h) = (w.max(1), h.max(1));
        let (x, y, pw, ph) = turned(part, self.orientation);
        let across = |v: f64, whole: u32| (v * whole as f64).round() as u32;
        let left = across(x, self.stored.0).min(self.stored.0 - 1);
        let top = across(y, self.stored.1).min(self.stored.1 - 1);
        let width = across(pw, self.stored.0).clamp(1, self.stored.0 - left);
        let height = across(ph, self.stored.1).clamp(1, self.stored.1 - top);
        let (sw, sh) = if self.orientation >= 5 { (h, w) } else { (w, h) };
        let mut px = vec![0; sw as usize * sh as usize * 4];
        unsafe {
            let mut from: IWICBitmapSource = match &self.file {
                Some(f) => {
                    let d = self.wic.CreateDecoderFromFilename(
                        &HSTRING::from(f.as_path()),
                        None,
                        GENERIC_READ,
                        WICDecodeMetadataCacheOnDemand,
                    )?;
                    d.GetFrame(0)?.cast()?
                }
                None => self.pixels.clone(),
            };
            // Unclipped, a JPEG is decoded at a lower resolution where that is enough.
            if (width, height) != self.stored {
                let clipper = self.wic.CreateBitmapClipper()?;
                let area = WICRect { X: left as i32, Y: top as i32, Width: width as i32, Height: height as i32 };
                clipper.Initialize(&from, &area)?;
                from = clipper.cast()?;
            }
            let scaler = self.wic.CreateBitmapScaler()?;
            if (width, height) == (sw, sh) {
                convert(&self.wic, &from)?.CopyPixels(std::ptr::null(), sw * 4, &mut px)?;
            } else {
                // Converted first: see-through edges must not bleed their hidden colour.
                let from = if (width, height) == self.stored { from } else { convert(&self.wic, &from)?.cast()? };
                scaler.Initialize(&from, sw, sh, WICBitmapInterpolationModeHighQualityCubic)?;
                convert(&self.wic, &scaler.cast()?)?.CopyPixels(std::ptr::null(), sw * 4, &mut px)?;
            }
        }
        Ok(Raster { w, h, px: raised(px, sw as usize, sh as usize, self.orientation) })
    }
}

fn convert(wic: &IWICImagingFactory, from: &IWICBitmapSource) -> Result<IWICFormatConverter> {
    unsafe {
        let c = wic.CreateFormatConverter()?;
        let format = &GUID_WICPixelFormat32bppPBGRA;
        c.Initialize(from, format, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        Ok(c)
    }
}

/// The size of something that keeps its shape in a space, never enlarged.
pub fn within(size: (u32, u32), space: (u32, u32)) -> (u32, u32) {
    let scale = (space.0 as f64 / size.0 as f64).min(space.1 as f64 / size.1 as f64).min(1.0);
    let side = |v: u32| ((v as f64 * scale).round() as u32).max(1);
    (side(size.0), side(size.1))
}

/// Where a part of the upright picture is in the stored one.
fn turned((x, y, w, h): Part, orientation: u16) -> Part {
    let (right, below) = (1.0 - x - w, 1.0 - y - h);
    match orientation {
        2 => (right, y, w, h),
        3 => (right, below, w, h),
        4 => (x, below, w, h),
        5 => (y, x, h, w),
        6 => (y, right, h, w),
        7 => (below, right, h, w),
        8 => (below, x, h, w),
        _ => (x, y, w, h),
    }
}

/// Sets stored pixels upright. `w` and `h` are the stored size.
fn raised(px: Vec<u8>, w: usize, h: usize, orientation: u16) -> Vec<u8> {
    if orientation <= 1 {
        return px;
    }
    let (uw, uh) = if orientation >= 5 { (h, w) } else { (w, h) };
    let mut out = vec![0; px.len()];
    for y in 0..uh {
        for x in 0..uw {
            let (sx, sy) = match orientation {
                2 => (w - 1 - x, y),
                3 => (w - 1 - x, h - 1 - y),
                4 => (x, h - 1 - y),
                5 => (y, x),
                6 => (y, h - 1 - x),
                7 => (w - 1 - y, h - 1 - x),
                _ => (w - 1 - y, x),
            };
            let (to, from) = ((y * uw + x) * 4, (sy * w + sx) * 4);
            out[to..to + 4].copy_from_slice(&px[from..from + 4]);
        }
    }
    out
}

/// Writes a JPEG, through a temporary file so that a half-written one is never shown.
pub fn save(r: &Raster, to: &Path, quality: f32) -> Result<()> {
    let tmp = to.with_extension(format!("{}.tmp", std::process::id()));
    let done = write(r, &tmp, quality).and_then(|()| Ok(std::fs::rename(&tmp, to)?));
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

fn write(r: &Raster, to: &Path, quality: f32) -> Result<()> {
    let wic = factory()?;
    unsafe {
        let stream = wic.CreateStream()?;
        stream.InitializeFromFilename(&HSTRING::from(to), GENERIC_WRITE.0)?;
        let encoder = wic.CreateEncoder(&GUID_ContainerFormatJpeg, std::ptr::null())?;
        encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let (mut frame, mut options) = (None, None);
        encoder.CreateNewFrame(&mut frame, &mut options)?;
        let frame = frame.ok_or_else(Error::from_thread)?;
        if let Some(bag) = &options {
            let set = |name: &str, value: VARIANT| {
                let mut name: Vec<u16> = name.encode_utf16().chain([0]).collect();
                let option = PROPBAG2 { pstrName: PWSTR(name.as_mut_ptr()), ..Default::default() };
                bag.Write(1, &option, &value)
            };
            set("ImageQuality", VARIANT::from(quality))?;
            if quality > 0.9 {
                // Full colour resolution: fine coloured lines stay crisp.
                set("JpegYCrCbSubsampling", VARIANT::from(WICJpegYCrCbSubsampling444.0 as u8))?;
            }
        }
        frame.Initialize(options.as_ref())?;
        frame.SetSize(r.w, r.h)?;
        let mut format = GUID_WICPixelFormat24bppBGR;
        frame.SetPixelFormat(&mut format)?;
        let (pixels, _) = r.px.as_chunks::<4>();
        let row = (r.w * 3).div_ceil(4) * 4;
        let mut bytes = vec![0; (row * r.h) as usize];
        for (line, from) in bytes.chunks_exact_mut(row as usize).zip(pixels.chunks_exact(r.w as usize)) {
            line.as_chunks_mut::<3>().0.iter_mut().zip(from).for_each(|(to, p)| to.copy_from_slice(&p[..3]));
        }
        frame.WritePixels(r.h, row, &bytes)?;
        frame.Commit()?;
        encoder.Commit()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::picture::{prepare_thread, tests::png};

    #[test]
    fn parts_are_read_and_written() {
        prepare_thread();
        let dir = std::env::temp_dir().join(format!("tinkercanvas-source-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.png");
        std::fs::write(&file, png(60, 40)).unwrap();
        let s = Source::open(&file).unwrap();
        assert_eq!(s.size(), (60, 40));
        // Red to the left and blue to the right, as blue, green, red.
        let right = s.part((0.6, 0.0, 0.4, 1.0), 12, 20).unwrap();
        assert_eq!((right.w, right.h, &right.px[..3]), (12, 20, &[255, 0, 0][..]));
        let copy = s.reduced(30).unwrap();
        assert_eq!((copy.w, copy.h, &copy.px[..3]), (30, 20, &[0, 0, 255][..]));
        let again = Source::from_copy(&copy, s.size()).unwrap();
        assert_eq!(again.size(), (60, 40));
        assert_eq!(again.part((0.6, 0.0, 0.4, 1.0), 12, 20).unwrap().px[..3], [255, 0, 0]);
        let out = dir.join("b.jpg");
        save(&right, &out, 0.95).unwrap();
        assert_eq!(Source::open(&out).unwrap().size(), (12, 20));
        std::fs::write(dir.join("c.jpg"), b"not a picture").unwrap();
        assert!(Source::open(&dir.join("c.jpg")).is_err() && Source::open(&dir.join("none.jpg")).is_err());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 3, "nothing temporary is left");
        drop(s); // or the file is still open
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_jpeg_read_reduced_and_then_whole() {
        prepare_thread();
        let dir = std::env::temp_dir().join(format!("tinkercanvas-jpeg-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.png"), png(320, 180)).unwrap();
        let file = dir.join("a.jpg");
        save(&Source::open(&dir.join("a.png")).unwrap().reduced(320).unwrap(), &file, 0.8).unwrap();
        let s = Source::open(&file).unwrap();
        // As a smart crop for a screen of the picture's own size does.
        assert_eq!(s.reduced(40).unwrap().w, 40);
        assert_eq!(s.part((0.0, 0.0, 1.0, 1.0), 320, 180).unwrap().w, 320);
        assert_eq!(s.part((0.0, 0.0, 1.0, 1.0), 160, 90).unwrap().w, 160);
        assert_eq!(s.part((0.0, 0.0, 1.0, 1.0), 320, 180).unwrap().w, 320);
        drop(s);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_picture_at_its_own_size() {
        prepare_thread();
        let dir = std::env::temp_dir().join(format!("tinkercanvas-same-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.png"), png(60, 40)).unwrap();
        let s = Source::open(&dir.join("a.png")).unwrap();
        eprintln!("whole");
        let whole = s.part((0.0, 0.0, 1.0, 1.0), 60, 40).unwrap();
        assert_eq!(whole.px[..3], [0, 0, 255]);
        eprintln!("clipped");
        let half = s.part((0.5, 0.0, 0.5, 1.0), 30, 40).unwrap();
        assert_eq!(half.px[..3], [255, 0, 0]);
        drop(s);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn every_way_a_camera_was_held_is_set_upright() {
        // Stored 3 wide and 2 high, each pixel numbered.
        let stored: Vec<u8> = (0..6).flat_map(|n| [n, 0, 0, 0]).collect();
        let numbers = |px: Vec<u8>| px.chunks(4).map(|p| p[0]).collect::<Vec<_>>();
        let expect: [(u16, [u8; 6]); 8] = [
            (1, [0, 1, 2, 3, 4, 5]),
            (2, [2, 1, 0, 5, 4, 3]),
            (3, [5, 4, 3, 2, 1, 0]),
            (4, [3, 4, 5, 0, 1, 2]),
            (5, [0, 3, 1, 4, 2, 5]),
            (6, [3, 0, 4, 1, 5, 2]),
            (7, [5, 2, 4, 1, 3, 0]),
            (8, [2, 5, 1, 4, 0, 3]),
        ];
        for (o, want) in expect {
            assert_eq!(numbers(raised(stored.clone(), 3, 2, o)), want, "{o}");
            // The first pixel of the upright picture, found through `turned`.
            let (uw, uh) = upright((3, 2), o);
            let (x, y, ..) = turned((0.0, 0.0, 1.0 / uw as f64, 1.0 / uh as f64), o);
            let at = (y * 2.0).round() as u8 * 3 + (x * 3.0).round() as u8;
            assert_eq!(at, want[0], "{o}");
        }
    }

    #[test]
    fn sizes_keep_their_shape() {
        assert_eq!(within((4000, 2000), (480, 480)), (480, 240));
        assert_eq!(within((100, 50), (480, 480)), (100, 50));
        assert_eq!(within((9000, 1), (480, 480)), (480, 1));
        assert!(
            is_picture(Path::new("a/B.WebP")) && !is_picture(Path::new("a/b.txt")) && !is_picture(Path::new("jpg"))
        );
    }
}
