# Changelog

All notable changes to this project are documented here.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the
project uses [Semantic Versioning](https://semver.org/).

## [Unreleased]

## [0.1.2] - 2026-12-01

### Changed
- GUI and CLI are now one binary, `photo-splitter`: no arguments opens the GUI, arguments run
  the CLI, `--gui` opens the GUI with files preloaded. Release packages contain a single program.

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
