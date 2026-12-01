use anyhow::{Context, Result, bail};
use clap::Parser;
use rayon::prelude::*;
use std::path::{Path, PathBuf};

use photo_splitter::detect::{DetectOptions, detect};
use photo_splitter::extract;
use photo_splitter::io::{Format, collect, output_name, save};

/// Split flatbed scans containing several photos into individual, deskewed photos.
#[derive(Parser)]
#[command(version, about)]
struct Cli {
    /// Scan files and/or directories containing scans
    #[arg(required = true)]
    inputs: Vec<PathBuf>,

    /// Output directory
    #[arg(short, long, default_value = "out")]
    output: PathBuf,

    /// Output format
    #[arg(short, long, value_enum, default_value = "jpg")]
    format: Format,

    /// JPEG quality (1-100)
    #[arg(short, long, default_value_t = 95)]
    quality: u8,

    /// Colour difference (0-255) from the scanner bed that counts as photo
    #[arg(short, long, default_value_t = 28)]
    threshold: u8,

    /// Minimum photo side as a fraction of the scan's shorter side
    #[arg(long, default_value_t = 0.08)]
    min_size: f32,

    /// Pixels trimmed from every photo edge (removes bed fringe)
    #[arg(long, default_value_t = 3.0)]
    inset: f32,

    /// Background colour as hex (e.g. ffffff); default: estimated from scan border
    #[arg(long, value_parser = parse_hex)]
    background: Option<[u8; 3]>,

    /// Detect and report only; don't write files
    #[arg(long)]
    dry_run: bool,
}

fn parse_hex(s: &str) -> Result<[u8; 3], String> {
    let s = s.trim_start_matches('#');
    if s.len() != 6 {
        return Err("expected 6 hex digits".into());
    }
    let v = u32::from_str_radix(s, 16).map_err(|e| e.to_string())?;
    Ok([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

fn process(file: &Path, cli: &Cli) -> Result<usize> {
    let img = image::open(file)
        .with_context(|| format!("opening {}", file.display()))?
        .to_rgb8();
    let opts = DetectOptions {
        threshold: cli.threshold,
        min_size: cli.min_size,
        background: cli.background,
        ..Default::default()
    };
    let rects = detect(&img, &opts);
    let mut log = format!("{}: {} photo(s)\n", file.display(), rects.len());
    for (i, r) in rects.iter().enumerate() {
        let name = output_name(file, i + 1, cli.format);
        log += &format!(
            "  {name}: {:.0}x{:.0}px, tilt {:+.1}°{}\n",
            r.width,
            r.height,
            r.angle_deg(),
            if r.fill < 0.85 {
                "  (warning: not rectangular - touching photos?)"
            } else {
                ""
            }
        );
        if !cli.dry_run {
            let crop = extract::extract(&img, r, cli.inset);
            save(&crop, &cli.output.join(&name), cli.format, cli.quality)?;
        }
    }
    print!("{log}");
    Ok(rects.len())
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let files = collect(&cli.inputs)?;
    if files.is_empty() {
        bail!("no images found");
    }
    if !cli.dry_run {
        std::fs::create_dir_all(&cli.output)?;
    }
    let results: Vec<Result<usize>> = files.par_iter().map(|f| process(f, &cli)).collect();
    let (mut total, mut failed) = (0, 0);
    for r in results {
        match r {
            Ok(n) => total += n,
            Err(e) => {
                failed += 1;
                eprintln!("error: {e:#}");
            }
        }
    }
    println!(
        "{} scan(s) -> {total} photo(s), {failed} failed",
        files.len()
    );
    if failed > 0 {
        std::process::exit(1);
    }
    Ok(())
}
