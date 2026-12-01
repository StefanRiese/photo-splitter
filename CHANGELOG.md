# Changelog

All notable changes to this project are documented here.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the
project uses [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.1.4] - 2026-12-01

### Changed
- Debug builds are now optimised too (a scan took 12 s to load unoptimised, 0.3 s optimised).
- GUI: the Process button is larger and always visible, pinned to the bottom of the side panel.
- GUI: the crop preview scales with the width of the side panel and never pushes the other
  settings out of view.

## [0.1.3] - 2026-12-01

### Fixed
- TIFF scans with YCbCr colour (common from scanner software) no longer fail with
  "does not support the color type unknown(24)"; they are decoded and converted to RGB.

## [0.1.2] - 2026-12-01

### Changed
- GUI and CLI are now one binary, `photo-splitter`: no arguments opens the GUI, arguments run
  the CLI, `--gui` opens the GUI with files preloaded. Release packages contain a single program.

### Added
- Rotate photos by 90° steps: buttons in the GUI (an arrow marks the top edge of each photo),
  `--rotate` in the CLI.
- Output format "same as scan" (new default).

### Improved
- Detection (all verified on hard synthetic scans in `tests/detection.rs`):
  - rectangles are refined on the full-resolution scan: sizes within a pixel, tilt within 0.1°
    (was ~1.5% too large);
  - touching photos are separated (distance-transform splitting);
  - light photos on a light bed are found through brightness edges, with enclosed regions filled;
  - the bed colour is a smooth plane fitted to the scan border: handles lid gradients and photos
    touching the scan edge;
  - dust, lid edges/rulers, nested duplicates and tiny stickers are filtered out;
  - detection stages can be switched off (`--no-edges`, `--no-split`, `--no-refine`, GUI checkboxes).
- Image quality: single bicubic resampling from the original data, pixel-exact copy of untilted
  photos, 16-bit scans stay 16-bit (PNG/TIFF), ICC profile and DPI carried over, JPEG output
  without chroma subsampling, TIFF output with LZW compression.
- GUI logic (file list, loading, detection state, rectangle editing) moved into a tested
  `model` module; 27 unit tests and 7 quality tests added.

### Fixed
- Windows: no console window behind the GUI; CLI output still works from a terminal.

## [0.1.1] - 2026-12-01

### Fixed
- GUI: scans could load endlessly or never. Image loading is now tracked separately from
  detection, so each scan is decoded once.
- GUI accepts files and folders as command-line arguments.

### Changed
- CI uses Node 24 based GitHub Actions.

## [0.1.0] - 2026-12-01

### Added
- Detection of multiple, slightly tilted photos in a scan.
- Deskewing and cropping of each photo into its own file (JPG, PNG, TIFF).
- Command-line tool `photo-splitter` with batch processing and `--dry-run`.
- GUI `photo-splitter-gui` with file list, split preview, settings and manual rectangle editing.
- App icon, embedded in the Windows executables and in the macOS app bundle.
- `packaging/macos/make-app.sh` to build a macOS `.app` bundle.
- GitHub Actions CI (Linux, Windows, macOS) and release artifacts for version tags.
