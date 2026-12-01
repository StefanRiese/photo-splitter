//! File discovery and saving shared by the CLI and the GUI.

use anyhow::{Context, Result, bail};
use image::RgbImage;
use std::path::{Path, PathBuf};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "cli", derive(clap::ValueEnum))]
pub enum Format {
    Jpg,
    Png,
    Tiff,
}

impl Format {
    pub const ALL: [Format; 3] = [Format::Jpg, Format::Png, Format::Tiff];

    pub fn ext(self) -> &'static str {
        match self {
            Format::Jpg => "jpg",
            Format::Png => "png",
            Format::Tiff => "tif",
        }
    }
}

pub const EXTS: &[&str] = &["jpg", "jpeg", "png", "tif", "tiff", "bmp", "webp"];

pub fn is_image(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTS.contains(&e.to_ascii_lowercase().as_str()))
}

/// Expand files and directories (non-recursive) into a sorted list of images.
pub fn collect(inputs: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for p in inputs {
        if p.is_dir() {
            for e in std::fs::read_dir(p).with_context(|| format!("reading {}", p.display()))? {
                let path = e?.path();
                if path.is_file() && is_image(&path) {
                    files.push(path);
                }
            }
        } else if p.is_file() {
            files.push(p.clone());
        } else {
            bail!("{} does not exist", p.display());
        }
    }
    files.sort();
    files.dedup();
    Ok(files)
}

pub fn save(img: &RgbImage, path: &Path, fmt: Format, quality: u8) -> Result<()> {
    match fmt {
        Format::Jpg => {
            let f = std::io::BufWriter::new(std::fs::File::create(path)?);
            image::codecs::jpeg::JpegEncoder::new_with_quality(f, quality).encode_image(img)?;
        }
        _ => img.save(path)?,
    }
    Ok(())
}

/// Output file name for photo number `index` (1-based) of `scan`.
pub fn output_name(scan: &Path, index: usize, fmt: Format) -> String {
    let stem = scan.file_stem().and_then(|s| s.to_str()).unwrap_or("scan");
    format!("{stem}_{index:02}.{}", fmt.ext())
}
