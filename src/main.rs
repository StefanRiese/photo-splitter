// On Windows the binary is a GUI-subsystem program (no console window when double-clicked);
// CLI mode re-attaches to the parent console, see `attach_console`.
#![cfg_attr(all(windows, feature = "gui"), windows_subsystem = "windows")]

#[cfg(feature = "gui")]
mod gui;

use anyhow::{Result, bail};
use clap::Parser;
use rayon::prelude::*;
use std::path::{Path, PathBuf};

use photo_splitter::detect::{DetectOptions, detect};
use photo_splitter::io::{Format, collect, output_name};
use photo_splitter::pipeline::{OutputOptions, write_photos};
use photo_splitter::scan::Scan;

/// Split flatbed scans containing several photos into individual, deskewed photos.
#[derive(Parser)]
#[command(version, about)]
struct Cli {
    /// Scan files and/or directories containing scans
    inputs: Vec<PathBuf>,

    /// Open the graphical interface (optionally with the given files/folders)
    #[arg(long)]
    gui: bool,

    /// Output directory
    #[arg(short, long, default_value = "out")]
    output: PathBuf,

    /// Output format (default: same as the scan; JPEG output uses full-resolution chroma)
    #[arg(short, long, value_enum, default_value = "same")]
    format: Format,

    /// Rotate every photo clockwise by 0, 90, 180 or 270 degrees
    #[arg(long, default_value_t = 0, value_parser = parse_rotate)]
    rotate: u16,

    /// JPEG quality (1-100)
    #[arg(short, long, default_value_t = 95)]
    quality: u8,

    /// Colour difference (0-255) from the scanner bed that counts as photo
    #[arg(short, long, default_value_t = 28)]
    threshold: u8,

    /// Minimum photo side as a fraction of the scan's shorter side
    #[arg(long, default_value_t = 0.08)]
    min_size: f32,

    /// Don't use brightness edges (they find light photos on a light bed)
    #[arg(long)]
    no_edges: bool,

    /// Don't try to separate touching photos
    #[arg(long)]
    no_split: bool,

    /// Don't refine the rectangles on the full-resolution scan
    #[arg(long)]
    no_refine: bool,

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

fn parse_rotate(s: &str) -> Result<u16, String> {
    match s.parse::<u16>() {
        Ok(d @ (0 | 90 | 180 | 270)) => Ok(d),
        _ => Err("expected 0, 90, 180 or 270".into()),
    }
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
    let scan = Scan::open(file)?;
    let opts = DetectOptions {
        threshold: cli.threshold,
        min_size: cli.min_size,
        background: cli.background,
        edges: !cli.no_edges,
        split: !cli.no_split,
        refine: !cli.no_refine,
        ..Default::default()
    };
    let mut rects = detect(&scan.rgb8(), &opts);
    for r in &mut rects {
        r.quarters = (r.quarters + (cli.rotate / 90) as u8) % 4;
    }
    let fmt = cli.format.resolve(scan.format);
    let mut log = format!("{}: {} photo(s)\n", file.display(), rects.len());
    for (i, r) in rects.iter().enumerate() {
        log += &format!(
            "  {}: {:.0}x{:.0}px, tilt {:+.1}°{}\n",
            output_name(file, i + 1, fmt),
            r.width,
            r.height,
            r.angle_deg(),
            if r.fill < 0.85 {
                "  (warning: not rectangular - touching photos?)"
            } else {
                ""
            }
        );
    }
    if !cli.dry_run {
        let out = OutputOptions {
            format: cli.format,
            quality: cli.quality,
            inset: cli.inset,
        };
        write_photos(&scan, file, &rects, &cli.output, &out)?;
    }
    print!("{log}");
    Ok(rects.len())
}

/// Windows GUI-subsystem programs start without a console. For CLI use, attach to the
/// parent's console and point the standard handles at it so output is visible.
#[cfg(windows)]
fn attach_console() {
    use std::os::windows::io::IntoRawHandle;
    unsafe extern "system" {
        fn AttachConsole(process_id: u32) -> i32;
        fn GetStdHandle(std_handle: u32) -> isize;
        fn SetStdHandle(std_handle: u32, handle: isize) -> i32;
    }
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
    const STD_ERROR_HANDLE: u32 = -12i32 as u32;
    unsafe {
        if AttachConsole(ATTACH_PARENT_PROCESS) == 0 {
            return; // no parent console (e.g. started from Explorer)
        }
        for std_handle in [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
            // Keep redirections (`> file`, pipes); only fill in missing handles.
            let current = GetStdHandle(std_handle);
            if current == 0 || current == -1 {
                if let Ok(f) = std::fs::OpenOptions::new().write(true).open("CONOUT$") {
                    SetStdHandle(std_handle, f.into_raw_handle() as isize);
                }
            }
        }
    }
}

fn main() -> Result<()> {
    // Started without arguments (double-click, app bundle, shortcut): open the GUI.
    // macOS may add a `-psn_...` argument when launching an app; ignore it.
    #[cfg_attr(not(any(windows, feature = "gui")), allow(unused_variables))]
    let args: Vec<_> = std::env::args_os()
        .skip(1)
        .filter(|a| !a.to_string_lossy().starts_with("-psn_"))
        .collect();
    #[cfg(windows)]
    if !args.is_empty() {
        attach_console();
    }
    #[cfg(feature = "gui")]
    if args.is_empty() {
        return gui::run(vec![]).map_err(|e| anyhow::anyhow!("GUI failed: {e}"));
    }
    let cli = Cli::parse();
    if cli.gui {
        #[cfg(feature = "gui")]
        return gui::run(cli.inputs).map_err(|e| anyhow::anyhow!("GUI failed: {e}"));
        #[cfg(not(feature = "gui"))]
        bail!("this build has no GUI (compiled without the `gui` feature)");
    }
    if cli.inputs.is_empty() {
        bail!("no input files; pass scans/folders, or use --gui (see --help)");
    }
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
