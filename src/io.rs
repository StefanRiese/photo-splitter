//! File discovery and saving shared by the CLI and the GUI.

use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};

#[derive(Copy, Clone, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Format {
    /// Same format as the scan (PNG for formats we cannot write, like WebP/BMP)
    Same,
    Jpg,
    Png,
    Tiff,
}

impl Format {
    pub const ALL: [Format; 4] = [Format::Same, Format::Jpg, Format::Png, Format::Tiff];

    pub fn label(self) -> &'static str {
        match self {
            Format::Same => "same as scan",
            Format::Jpg => "jpg",
            Format::Png => "png",
            Format::Tiff => "tiff",
        }
    }

    /// Turn `Same` into a concrete format for a scan decoded from `source`.
    pub fn resolve(self, source: Option<image::ImageFormat>) -> Format {
        match self {
            Format::Same => match source {
                Some(image::ImageFormat::Jpeg) => Format::Jpg,
                Some(image::ImageFormat::Tiff) => Format::Tiff,
                _ => Format::Png,
            },
            f => f,
        }
    }

    /// File extension; `Same` must be resolved first.
    pub fn ext(self) -> &'static str {
        match self {
            Format::Jpg => "jpg",
            Format::Tiff => "tif",
            Format::Png | Format::Same => "png",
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

/// Output file name for photo number `index` (1-based) of `scan`.
pub fn output_name(scan: &Path, index: usize, fmt: Format) -> String {
    let stem = scan.file_stem().and_then(|s| s.to_str()).unwrap_or("scan");
    format!("{stem}_{index:02}.{}", fmt.ext())
}
