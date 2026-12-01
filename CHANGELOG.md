# Changelog

All notable changes to this project are documented here.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the
project uses [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.1.2] - 2026-12-01

### Changed
- GUI and CLI are now one binary, `photo-splitter`: no arguments opens the GUI, arguments run
  the CLI, `--gui` opens the GUI with files preloaded. Release packages contain a single program.

### Added
- Rotate photos by 90° steps: buttons in the GUI (an arrow marks the top edge of each photo),
  `--rotate` in the CLI.
- Output format "same as scan" (new default).

### Improved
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
