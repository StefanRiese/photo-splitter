//! Cutting detected photos out of a scan and writing them to disk.

use crate::detect::PhotoRect;
use crate::io::{Format, output_name};
use crate::scan::Scan;
use anyhow::Result;
use std::path::Path;

#[derive(Clone, Debug)]
pub struct OutputOptions {
    pub format: Format,
    /// JPEG quality (1-100).
    pub quality: u8,
    /// Pixels trimmed from every photo edge.
    pub inset: f32,
}

/// Write every rectangle of `scan_path` into `out_dir`; returns the number of photos written.
pub fn write_photos(
    scan: &Scan,
    scan_path: &Path,
    rects: &[PhotoRect],
    out_dir: &Path,
    opts: &OutputOptions,
) -> Result<usize> {
    let fmt = opts.format.resolve(scan.format);
    for (i, r) in rects.iter().enumerate() {
        let photo = scan.extract(r, opts.inset);
        scan.save_photo(
            &photo,
            &out_dir.join(output_name(scan_path, i + 1, fmt)),
            fmt,
            opts.quality,
        )?;
    }
    Ok(rects.len())
}
