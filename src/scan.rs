//! Loading scans and saving photos without losing quality: 16-bit data, ICC colour
//! profiles and DPI are carried over from the scan to the cut-out photos.

use crate::detect::PhotoRect;
use crate::io::Format;
use anyhow::{Context, Result, bail};
use image::{
    DynamicImage, ExtendedColorType, ImageBuffer, ImageEncoder, ImageFormat, Rgb, RgbImage,
};
use std::borrow::Cow;
use std::io::{BufWriter, Read};
use std::path::Path;

pub type Rgb16Image = ImageBuffer<Rgb<u16>, Vec<u16>>;

/// Pixel data of a scan or photo, 8 or 16 bits per channel.
#[derive(Clone)]
pub enum Pixels {
    Rgb8(RgbImage),
    Rgb16(Rgb16Image),
}

impl Pixels {
    pub fn dimensions(&self) -> (u32, u32) {
        match self {
            Pixels::Rgb8(i) => i.dimensions(),
            Pixels::Rgb16(i) => i.dimensions(),
        }
    }

    /// 8-bit view (used for detection and previews).
    pub fn rgb8(&self) -> Cow<'_, RgbImage> {
        match self {
            Pixels::Rgb8(i) => Cow::Borrowed(i),
            Pixels::Rgb16(i) => Cow::Owned(to_8bit(i)),
        }
    }

    pub fn into_rgb8(self) -> RgbImage {
        match self {
            Pixels::Rgb8(i) => i,
            Pixels::Rgb16(i) => to_8bit(&i),
        }
    }

    pub fn is_16bit(&self) -> bool {
        matches!(self, Pixels::Rgb16(_))
    }
}

fn to_8bit(i: &Rgb16Image) -> RgbImage {
    let raw = i
        .as_raw()
        .iter()
        .map(|&v| ((v as u32 * 255 + 32767) / 65535) as u8)
        .collect();
    RgbImage::from_raw(i.width(), i.height(), raw).expect("size")
}

/// A decoded scan together with the metadata worth keeping.
pub struct Scan {
    pub pixels: Pixels,
    pub icc: Option<Vec<u8>>,
    /// Horizontal and vertical resolution in dots per inch.
    pub dpi: Option<(f32, f32)>,
    pub format: Option<ImageFormat>,
}

impl Scan {
    pub fn open(path: &Path) -> Result<Scan> {
        let reader = image::ImageReader::open(path)
            .with_context(|| format!("opening {}", path.display()))?
            .with_guessed_format()?;
        let format = reader.format();
        let mut decoder = match reader.into_decoder() {
            Ok(d) => d,
            Err(e) if format == Some(ImageFormat::Tiff) => {
                // e.g. YCbCr TIFFs, which the `image` crate rejects.
                return open_tiff_direct(path)
                    .ok_or(e)
                    .with_context(|| format!("decoding {}", path.display()));
            }
            Err(e) => return Err(e).with_context(|| format!("decoding {}", path.display())),
        };
        let mut icc = image::ImageDecoder::icc_profile(&mut decoder)
            .ok()
            .flatten();
        if icc.is_none() && format == Some(ImageFormat::Tiff) {
            icc = tiff_icc(path);
        }
        let img = DynamicImage::from_decoder(decoder)
            .with_context(|| format!("decoding {}", path.display()))?;
        let pixels = match img {
            DynamicImage::ImageRgb16(_)
            | DynamicImage::ImageRgba16(_)
            | DynamicImage::ImageLuma16(_)
            | DynamicImage::ImageLumaA16(_) => Pixels::Rgb16(img.to_rgb16()),
            _ => Pixels::Rgb8(img.to_rgb8()),
        };
        Ok(Scan {
            pixels,
            icc,
            dpi: read_dpi(path, format),
            format,
        })
    }

    pub fn rgb8(&self) -> Cow<'_, RgbImage> {
        self.pixels.rgb8()
    }

    pub fn into_rgb8(self) -> RgbImage {
        self.pixels.into_rgb8()
    }

    /// Cut a photo out of the scan (rotated upright, resampled once from the original data).
    pub fn extract(&self, rect: &PhotoRect, inset: f32) -> Pixels {
        match &self.pixels {
            Pixels::Rgb8(i) => Pixels::Rgb8(crate::extract::extract(i, rect, inset)),
            Pixels::Rgb16(i) => Pixels::Rgb16(crate::extract::extract(i, rect, inset)),
        }
    }

    /// Save a photo cut from this scan, keeping the scan's colour profile and DPI.
    pub fn save_photo(&self, photo: &Pixels, path: &Path, fmt: Format, quality: u8) -> Result<()> {
        let fmt = fmt.resolve(self.format);
        save(photo, path, fmt, quality, self.icc.as_deref(), self.dpi)
    }
}

pub fn save(
    photo: &Pixels,
    path: &Path,
    fmt: Format,
    quality: u8,
    icc: Option<&[u8]>,
    dpi: Option<(f32, f32)>,
) -> Result<()> {
    let (w, h) = photo.dimensions();
    match fmt {
        Format::Jpg | Format::Same => {
            if w > 65535 || h > 65535 {
                bail!("photo too large for JPEG ({w}x{h}); use PNG or TIFF");
            }
            let img = photo.rgb8();
            let mut enc = jpeg_encoder::Encoder::new_file(path, quality.clamp(1, 100))?;
            // Full-resolution chroma: the default 4:2:0/4:2:2 subsampling would lose colour detail.
            enc.set_sampling_factor(jpeg_encoder::SamplingFactor::F_1_1);
            if let Some(icc) = icc {
                enc.add_icc_profile(icc)?;
            }
            if let Some((x, y)) = dpi {
                enc.set_density(jpeg_encoder::PixelDensity {
                    density: (
                        x.round().clamp(1.0, 65535.0) as u16,
                        y.round().clamp(1.0, 65535.0) as u16,
                    ),
                    unit: jpeg_encoder::PixelDensityUnit::Inches,
                });
            }
            enc.encode(
                img.as_raw(),
                w as u16,
                h as u16,
                jpeg_encoder::ColorType::Rgb,
            )?;
        }
        Format::Png => {
            let mut bytes = Vec::new();
            let mut enc = image::codecs::png::PngEncoder::new(&mut bytes);
            if let Some(icc) = icc {
                let _ = enc.set_icc_profile(icc.to_vec());
            }
            match photo {
                Pixels::Rgb8(i) => enc.write_image(i.as_raw(), w, h, ExtendedColorType::Rgb8)?,
                Pixels::Rgb16(i) => {
                    let ne: Vec<u8> = i.as_raw().iter().flat_map(|v| v.to_ne_bytes()).collect();
                    enc.write_image(&ne, w, h, ExtendedColorType::Rgb16)?
                }
            }
            if let Some((x, y)) = dpi {
                insert_png_phys(&mut bytes, x, y);
            }
            std::fs::write(path, bytes)?;
        }
        Format::Tiff => {
            use tiff::encoder::{Compression, Rational, TiffEncoder, colortype};
            use tiff::tags::{ResolutionUnit, Tag};
            let file = BufWriter::new(std::fs::File::create(path)?);
            let mut enc = TiffEncoder::new(file)?.with_compression(Compression::Lzw);
            macro_rules! write {
                ($ct:ty, $data:expr) => {{
                    let mut img = enc.new_image::<$ct>(w, h)?;
                    if let Some((x, y)) = dpi {
                        img.resolution_unit(ResolutionUnit::Inch);
                        img.x_resolution(Rational {
                            n: (x * 100.0).round() as u32,
                            d: 100,
                        });
                        img.y_resolution(Rational {
                            n: (y * 100.0).round() as u32,
                            d: 100,
                        });
                    }
                    if let Some(icc) = icc {
                        img.encoder().write_tag(Tag::IccProfile, icc)?;
                    }
                    img.write_data($data)?;
                }};
            }
            match photo {
                Pixels::Rgb8(i) => write!(colortype::RGB8, i.as_raw()),
                Pixels::Rgb16(i) => write!(colortype::RGB16, i.as_raw()),
            }
        }
    }
    Ok(())
}

/// The `image` crate does not expose TIFF colour profiles, so read the tag directly.
/// Fallback TIFF reader for colour types the `image` crate does not handle (YCbCr).
fn open_tiff_direct(path: &Path) -> Option<Scan> {
    use tiff::ColorType;
    use tiff::decoder::{Decoder, DecodingResult};
    let file = std::io::BufReader::new(std::fs::File::open(path).ok()?);
    let mut dec = Decoder::new(file).ok()?;
    let (w, h) = dec.dimensions().ok()?;
    let color = dec.colortype().ok()?;
    let icc = dec.get_tag_u8_vec(tiff::tags::Tag::IccProfile).ok();
    let data = dec.read_image().ok()?;
    let ycc = |y: f32, cb: f32, cr: f32, max: f32| {
        let half = (max + 1.0) / 2.0;
        let (cb, cr) = (cb - half, cr - half);
        [
            y + 1.402 * cr,
            y - 0.344136 * cb - 0.714136 * cr,
            y + 1.772 * cb,
        ]
    };
    let pixels = match (color, data) {
        (ColorType::YCbCr(8), DecodingResult::U8(d)) => {
            let mut out = Vec::with_capacity(d.len());
            for p in d.as_chunks::<3>().0 {
                for c in ycc(p[0] as f32, p[1] as f32, p[2] as f32, 255.0) {
                    out.push(c.round().clamp(0.0, 255.0) as u8);
                }
            }
            Pixels::Rgb8(RgbImage::from_raw(w, h, out)?)
        }
        (ColorType::YCbCr(16), DecodingResult::U16(d)) => {
            let mut out = Vec::with_capacity(d.len());
            for p in d.as_chunks::<3>().0 {
                for c in ycc(p[0] as f32, p[1] as f32, p[2] as f32, 65535.0) {
                    out.push(c.round().clamp(0.0, 65535.0) as u16);
                }
            }
            Pixels::Rgb16(Rgb16Image::from_raw(w, h, out)?)
        }
        _ => return None,
    };
    let bytes = std::fs::read(path).ok()?;
    Some(Scan {
        pixels,
        icc,
        dpi: tiff_dpi(&bytes),
        format: Some(ImageFormat::Tiff),
    })
}

fn tiff_icc(path: &Path) -> Option<Vec<u8>> {
    let file = std::io::BufReader::new(std::fs::File::open(path).ok()?);
    let mut dec = tiff::decoder::Decoder::new(file).ok()?;
    dec.get_tag_u8_vec(tiff::tags::Tag::IccProfile).ok()
}

// ---------------------------------------------------------------- DPI reading / writing

fn read_dpi(path: &Path, format: Option<ImageFormat>) -> Option<(f32, f32)> {
    let mut f = std::fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    match format? {
        // The TIFF directory can sit anywhere in the file.
        ImageFormat::Tiff => {
            f.read_to_end(&mut bytes).ok()?;
            tiff_dpi(&bytes)
        }
        // JPEG/PNG keep resolution in the first segments/chunks.
        ImageFormat::Jpeg => {
            f.take(1 << 20).read_to_end(&mut bytes).ok()?;
            jpeg_dpi(&bytes)
        }
        ImageFormat::Png => {
            f.take(1 << 16).read_to_end(&mut bytes).ok()?;
            png_dpi(&bytes)
        }
        _ => None,
    }
}

struct Reader<'a> {
    b: &'a [u8],
    le: bool,
}

impl Reader<'_> {
    fn u16(&self, o: usize) -> Option<u16> {
        let a: [u8; 2] = self.b.get(o..o + 2)?.try_into().ok()?;
        Some(if self.le {
            u16::from_le_bytes(a)
        } else {
            u16::from_be_bytes(a)
        })
    }
    fn u32(&self, o: usize) -> Option<u32> {
        let a: [u8; 4] = self.b.get(o..o + 4)?.try_into().ok()?;
        Some(if self.le {
            u32::from_le_bytes(a)
        } else {
            u32::from_be_bytes(a)
        })
    }
}

/// Resolution from the first IFD of a TIFF (also used for the Exif block inside JPEGs).
fn tiff_dpi(b: &[u8]) -> Option<(f32, f32)> {
    let le = match b.get(0..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let r = Reader { b, le };
    if r.u16(2)? != 42 {
        return None;
    }
    let ifd = r.u32(4)? as usize;
    let (mut x, mut y, mut unit) = (None, None, 2u16);
    for i in 0..r.u16(ifd)? as usize {
        let e = ifd + 2 + i * 12;
        let (tag, typ) = (r.u16(e)?, r.u16(e + 2)?);
        match tag {
            282 | 283 if typ == 5 => {
                let off = r.u32(e + 8)? as usize;
                let v = r.u32(off)? as f32 / r.u32(off + 4)?.max(1) as f32;
                if tag == 282 { x = Some(v) } else { y = Some(v) }
            }
            296 => unit = r.u16(e + 8)?,
            _ => {}
        }
    }
    let scale = match unit {
        2 => 1.0,
        3 => 2.54,
        _ => return None,
    };
    let x = x?;
    let y = y.unwrap_or(x);
    (x > 0.0 && y > 0.0).then_some((x * scale, y * scale))
}

fn jpeg_dpi(b: &[u8]) -> Option<(f32, f32)> {
    let (mut jfif, mut exif) = (None, None);
    let mut pos = 2;
    while pos + 4 <= b.len() && b[pos] == 0xFF {
        let marker = b[pos + 1];
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        let len = u16::from_be_bytes([b[pos + 2], b[pos + 3]]) as usize;
        let data = b.get(pos + 4..pos + 2 + len)?;
        if marker == 0xE0 && data.starts_with(b"JFIF\0") && data.len() >= 12 {
            let (xd, yd) = (
                u16::from_be_bytes([data[8], data[9]]),
                u16::from_be_bytes([data[10], data[11]]),
            );
            jfif = match data[7] {
                1 if xd > 0 && yd > 0 => Some((xd as f32, yd as f32)),
                2 if xd > 0 && yd > 0 => Some((xd as f32 * 2.54, yd as f32 * 2.54)),
                _ => None,
            };
        } else if marker == 0xE1 && data.starts_with(b"Exif\0\0") {
            exif = tiff_dpi(&data[6..]);
        }
        pos += 2 + len;
    }
    jfif.or(exif)
}

fn png_dpi(b: &[u8]) -> Option<(f32, f32)> {
    let mut pos = 8;
    while pos + 8 <= b.len() {
        let len = u32::from_be_bytes(b[pos..pos + 4].try_into().ok()?) as usize;
        let kind = &b[pos + 4..pos + 8];
        if kind == b"pHYs" {
            let d = b.get(pos + 8..pos + 17)?;
            let (x, y) = (
                u32::from_be_bytes(d[0..4].try_into().ok()?),
                u32::from_be_bytes(d[4..8].try_into().ok()?),
            );
            return (d[8] == 1 && x > 0 && y > 0).then_some((x as f32 * 0.0254, y as f32 * 0.0254));
        }
        if kind == b"IDAT" {
            return None;
        }
        pos += 12 + len;
    }
    None
}

/// Insert a pHYs chunk right after IHDR of an encoded PNG.
fn insert_png_phys(png: &mut Vec<u8>, dpi_x: f32, dpi_y: f32) {
    const AFTER_IHDR: usize = 8 + 4 + 4 + 13 + 4;
    if png.len() < AFTER_IHDR {
        return;
    }
    let ppm = |d: f32| (d / 0.0254).round() as u32;
    let mut chunk = Vec::with_capacity(21);
    chunk.extend_from_slice(&9u32.to_be_bytes());
    chunk.extend_from_slice(b"pHYs");
    chunk.extend_from_slice(&ppm(dpi_x).to_be_bytes());
    chunk.extend_from_slice(&ppm(dpi_y).to_be_bytes());
    chunk.push(1);
    let crc = crc32(&chunk[4..]);
    chunk.extend_from_slice(&crc.to_be_bytes());
    png.splice(AFTER_IHDR..AFTER_IHDR, chunk);
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}
