//! Pictures through Windows' own decoders, scaled to exactly the pixels they
//! cover, since the software renderer's own scaling is coarse, with the
//! corners rounded, which it cannot do.

use slint::{Image, Rgba8Pixel, SharedPixelBuffer};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::core::{Error, GUID, Interface, Result};

/// Larger files and pictures are refused rather than decoded.
pub const MAX_FILE: usize = 24 << 20;
const MAX_SIDE: u32 = 10_000;

/// Premultiplied RGBA, ready to become an [`Image`] on the UI thread.
pub struct Pixels {
    bytes: Vec<u8>,
    width: u32,
    height: u32,
}

impl Pixels {
    pub fn image(&self) -> Image {
        let buffer = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&self.bytes, self.width, self.height);
        Image::from_rgba8_premultiplied(buffer)
    }

    pub fn rounded(mut self, radius: f32) -> Self {
        let (w, h) = (self.width as f32, self.height as f32);
        let r = radius.min(w / 2.0).min(h / 2.0);
        let reach = r.ceil() as u32;
        for y in (0..reach).chain(self.height - reach..self.height) {
            for x in (0..reach).chain(self.width - reach..self.width) {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let (dx, dy) = ((r - px).max(px - (w - r)).max(0.0), (r - py).max(py - (h - r)).max(0.0));
                let cover = (r + 0.5 - dx.hypot(dy)).clamp(0.0, 1.0);
                if cover < 1.0 {
                    let i = ((y * self.width + x) * 4) as usize;
                    self.bytes[i..i + 4].iter_mut().for_each(|b| *b = (*b as f32 * cover) as u8);
                }
            }
        }
        self
    }
}

/// For threads of their own; the UI thread has COM already.
pub fn prepare_thread() {
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
}

fn factory() -> Result<IWICImagingFactory> {
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
}

fn refused(why: &str) -> Error {
    Error::new(windows::Win32::Foundation::E_INVALIDARG, why)
}

/// The first frame of a JPEG or PNG of reasonable size. Nothing is decoded yet.
fn open(wic: &IWICImagingFactory, bytes: &[u8]) -> Result<(IWICBitmapFrameDecode, u32, u32)> {
    if bytes.len() > MAX_FILE {
        return Err(refused("the file is too large"));
    }
    let stream = unsafe { SHCreateMemStream(Some(bytes)) }.ok_or_else(Error::from_thread)?;
    unsafe {
        let decoder = wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
        let kind: GUID = decoder.GetContainerFormat()?;
        if kind != GUID_ContainerFormatJpeg && kind != GUID_ContainerFormatPng {
            return Err(refused("it is not a JPEG or PNG"));
        }
        let frame = decoder.GetFrame(0)?;
        let (mut width, mut height) = (0, 0);
        frame.GetSize(&mut width, &mut height)?;
        if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
            return Err(refused("the picture is too large"));
        }
        Ok((frame, width, height))
    }
}

/// Fills `width` by `height`, cutting what does not fit off evenly.
pub fn decode(bytes: &[u8], width: u32, height: u32) -> Result<Pixels> {
    let (width, height) = (width.clamp(1, 4096), height.clamp(1, 4096));
    let wic = factory()?;
    let (frame, w, h) = open(&wic, bytes)?;
    unsafe {
        let scale = (width as f32 / w as f32).max(height as f32 / h as f32);
        let cut = |whole: u32, part: u32| ((part as f32 / scale).round() as u32).clamp(1, whole);
        let (cw, ch) = (cut(w, width), cut(h, height));
        let clipper = wic.CreateBitmapClipper()?;
        let area = WICRect { X: ((w - cw) / 2) as i32, Y: ((h - ch) / 2) as i32, Width: cw as i32, Height: ch as i32 };
        clipper.Initialize(&frame, &area)?;
        let plain = convert(&wic, &clipper.cast()?, &GUID_WICPixelFormat32bppPBGRA)?;
        let scaler = wic.CreateBitmapScaler()?;
        scaler.Initialize(&plain, width, height, WICBitmapInterpolationModeFant)?;
        // Last, because the scaler chooses the order of its channels itself.
        let ordered = convert(&wic, &scaler.cast()?, &GUID_WICPixelFormat32bppPRGBA)?;
        let mut bytes = vec![0; (width * height * 4) as usize];
        ordered.CopyPixels(std::ptr::null(), width * 4, &mut bytes)?;
        Ok(Pixels { bytes, width, height })
    }
}

fn convert(wic: &IWICImagingFactory, from: &IWICBitmapSource, format: &GUID) -> Result<IWICFormatConverter> {
    unsafe {
        let c = wic.CreateFormatConverter()?;
        c.Initialize(from, format, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        Ok(c)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A PNG, uncompressed, whose left half is red and right half blue.
    pub fn png(width: u32, height: u32) -> Vec<u8> {
        let crc = |b: &[u8]| {
            !b.iter().fold(!0u32, |c, b| {
                (0..8).fold(c ^ *b as u32, |c, _| if c & 1 != 0 { 0xedb8_8320 ^ c >> 1 } else { c >> 1 })
            })
        };
        let mut raw = Vec::new();
        for _ in 0..height {
            raw.extend([0]);
            (0..width).for_each(|x| raw.extend(if x < width / 2 { [255, 0, 0] } else { [0, 0, 255] }));
        }
        let mut head = [width.to_be_bytes(), height.to_be_bytes()].concat();
        head.extend([8, 2, 0, 0, 0]);
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let data = miniz_oxide::deflate::compress_to_vec_zlib(&raw, 1);
        for (kind, data) in [(b"IHDR", head), (b"IDAT", data), (b"IEND", vec![])] {
            out.extend((data.len() as u32).to_be_bytes());
            let body = [kind.as_slice(), &data].concat();
            out.extend(&body);
            out.extend(crc(&body).to_be_bytes());
        }
        out
    }

    #[test]
    fn pictures_fill_their_space_with_round_corners() {
        prepare_thread();
        let p = decode(&png(60, 40), 20, 30).unwrap();
        assert_eq!((p.width, p.height, p.bytes.len()), (20, 30, 2400));
        let at = |p: &Pixels, x: usize, y: usize| p.bytes[(y * 20 + x) * 4..(y * 20 + x) * 4 + 4].to_vec();
        assert_eq!(at(&p, 0, 0), [255, 0, 0, 255]);
        assert_eq!(at(&p, 18, 15), [0, 0, 255, 255], "the middle is kept");
        let p = p.rounded(6.0);
        assert_eq!(at(&p, 0, 0), [0, 0, 0, 0], "the corner is cut");
        assert_eq!(at(&p, 1, 15), [255, 0, 0, 255]);
    }

    #[test]
    fn unsuitable_pictures_are_refused() {
        prepare_thread();
        assert!(decode(b"not a picture", 9, 9).is_err() && decode(&[], 9, 9).is_err());
        let mut huge = png(8, 8);
        huge[16..20].copy_from_slice(&60_000u32.to_be_bytes());
        assert!(decode(&huge, 9, 9).is_err());
        assert!(decode(b"\x89PNG\r\n\x1a\n", 9, 9).is_err());
    }
}
