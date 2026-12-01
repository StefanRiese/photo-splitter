//! Detection on synthetic scans with the problems real scans have.

use image::{Rgb, RgbImage};
use photo_splitter::detect::{DetectOptions, PhotoRect, detect};

// ------------------------------------------------------------------ scene builder

fn hash(x: u32, y: u32, seed: u32) -> f32 {
    let mut h =
        x.wrapping_mul(374761393) ^ y.wrapping_mul(668265263) ^ seed.wrapping_mul(2246822519);
    h = (h ^ (h >> 13)).wrapping_mul(1274126177);
    h ^= h >> 16;
    (h & 0xFFFF) as f32 / 65535.0
}

#[derive(Clone, Copy, PartialEq)]
enum Style {
    /// Textured colour photo.
    Colour,
    /// Photo with a white margin as light as the bed, only a faint shadow marks its edge.
    WhiteBorder,
    /// Colour photo with a bed-coloured hole (bright sky) inside.
    SkyHole,
}

struct Photo {
    rect: PhotoRect,
    style: Style,
    seed: u32,
}

struct Scene {
    w: u32,
    h: u32,
    bed: [f32; 3],
    /// Bed brightness change across the width.
    gradient: f32,
    noise: f32,
    photos: Vec<Photo>,
    dust: u32,
    lid_strip: bool,
}

impl Scene {
    fn new(photos: Vec<Photo>) -> Self {
        Scene {
            w: 1600,
            h: 1100,
            bed: [247.0, 247.0, 245.0],
            gradient: 0.0,
            noise: 0.0,
            photos,
            dust: 0,
            lid_strip: false,
        }
    }

    fn render(&self) -> RgbImage {
        let mut img = RgbImage::from_fn(self.w, self.h, |x, _y| {
            let g = self.gradient * (x as f32 / self.w as f32 - 0.5);
            Rgb(self.bed.map(|v| (v + g).clamp(0.0, 255.0) as u8))
        });
        for y in 0..self.h {
            for x in 0..self.w {
                let mut colour: Option<[f32; 3]> = None;
                for p in &self.photos {
                    let (lx, ly) = p.rect.to_local((x as f32 + 0.5, y as f32 + 0.5));
                    let (hw, hh) = (p.rect.width / 2.0, p.rect.height / 2.0);
                    // shadow just outside a white-bordered photo
                    if p.style == Style::WhiteBorder
                        && lx.abs() < hw + 2.0
                        && ly.abs() < hh + 2.0
                        && (lx.abs() >= hw || ly.abs() >= hh)
                    {
                        colour = Some([236.0, 236.0, 234.0]);
                    }
                    if lx.abs() < hw && ly.abs() < hh {
                        colour = Some(photo_colour(
                            p,
                            lx / p.rect.width + 0.5,
                            ly / p.rect.height + 0.5,
                            lx,
                            ly,
                        ));
                    }
                }
                if let Some(c) = colour {
                    img.put_pixel(x, y, Rgb(c.map(|v| v.clamp(0.0, 255.0) as u8)));
                }
            }
        }
        for i in 0..self.dust {
            let (cx, cy, r) = (
                hash(i, 1, 9) * self.w as f32,
                hash(i, 2, 9) * self.h as f32,
                1.5 + hash(i, 3, 9) * 2.5,
            );
            for y in (cy - r) as u32..=(cy + r) as u32 {
                for x in (cx - r) as u32..=(cx + r) as u32 {
                    if x < self.w && y < self.h && (x as f32 - cx).hypot(y as f32 - cy) <= r {
                        img.put_pixel(x, y, Rgb([90, 90, 90]));
                    }
                }
            }
        }
        if self.lid_strip {
            for y in 0..self.h {
                for x in 0..6 {
                    img.put_pixel(x, y, Rgb([60, 60, 60]));
                }
            }
        }
        if self.noise > 0.0 {
            for (x, y, p) in img.enumerate_pixels_mut() {
                let n = (hash(x, y, 77) - 0.5) * 3.4 * self.noise;
                p.0 = p.0.map(|v| (v as f32 + n).clamp(0.0, 255.0).round() as u8);
            }
        }
        img
    }
}

fn photo_colour(p: &Photo, a: f32, b: f32, lx: f32, ly: f32) -> [f32; 3] {
    let s = p.seed as f32;
    if p.style == Style::WhiteBorder {
        let margin = 0.09; // white frame around a picture
        if a < margin || a > 1.0 - margin || b < margin || b > 1.0 - margin {
            return [251.0, 251.0, 250.0];
        }
    }
    if p.style == Style::SkyHole && (lx * lx / (90.0 * 90.0) + ly * ly / (60.0 * 60.0)) < 1.0 {
        return [247.0, 247.0, 245.0];
    }
    [
        70.0 + 90.0 * a + 25.0 * (a * 30.0 + s).sin(),
        90.0 + 70.0 * b + 25.0 * (b * 22.0 + s).cos(),
        60.0 + 60.0 * (a + b) / 2.0 + 30.0 * ((a - b) * 18.0).sin(),
    ]
}

fn photo(cx: f32, cy: f32, w: f32, h: f32, deg: f32, style: Style, seed: u32) -> Photo {
    Photo {
        rect: PhotoRect::new((cx, cy), w, h, deg),
        style,
        seed,
    }
}

// ------------------------------------------------------------------ checks

/// Every true photo must be found once (centre within 15 px) with the given accuracy.
fn assert_found(found: &[PhotoRect], truth: &[Photo], size_tol: f32, angle_tol: f32) {
    assert_eq!(
        found.len(),
        truth.len(),
        "found {} photos, expected {}",
        found.len(),
        truth.len()
    );
    for t in truth {
        let t = &t.rect;
        let m = found
            .iter()
            .find(|f| (f.center.0 - t.center.0).hypot(f.center.1 - t.center.1) < 15.0)
            .unwrap_or_else(|| {
                panic!(
                    "photo at {:?} not found; got {:?}",
                    t.center,
                    found.iter().map(|f| f.center).collect::<Vec<_>>()
                )
            });
        assert!(
            (m.width - t.width).abs() <= size_tol,
            "width {} vs {}",
            m.width,
            t.width
        );
        assert!(
            (m.height - t.height).abs() <= size_tol,
            "height {} vs {}",
            m.height,
            t.height
        );
        assert!(
            (m.angle_deg() - t.angle_deg()).abs() <= angle_tol,
            "angle {} vs {}",
            m.angle_deg(),
            t.angle_deg()
        );
    }
}

fn three_photos() -> Vec<Photo> {
    vec![
        photo(420.0, 380.0, 500.0, 380.0, 4.0, Style::Colour, 1),
        photo(1100.0, 400.0, 420.0, 560.0, -6.0, Style::Colour, 2),
        photo(600.0, 910.0, 600.0, 330.0, 1.5, Style::Colour, 3),
    ]
}

// ------------------------------------------------------------------ tests

#[test]
fn baseline_three_tilted_photos_with_precise_edges() {
    let s = Scene::new(three_photos());
    assert_found(
        &detect(&s.render(), &DetectOptions::default()),
        &s.photos,
        2.5,
        0.35,
    );
}

#[test]
fn refinement_makes_rectangles_more_accurate() {
    let s = Scene::new(three_photos());
    let img = s.render();
    let err = |opts: &DetectOptions| -> f32 {
        let found = detect(&img, opts);
        assert_eq!(found.len(), 3);
        s.photos
            .iter()
            .map(|t| {
                let f = found.iter().min_by(|a, b| {
                    let d = |r: &PhotoRect| {
                        (r.center.0 - t.rect.center.0).hypot(r.center.1 - t.rect.center.1)
                    };
                    d(a).total_cmp(&d(b))
                });
                let f = f.unwrap();
                (f.width - t.rect.width).abs() + (f.height - t.rect.height).abs()
            })
            .sum::<f32>()
    };
    let coarse = err(&DetectOptions {
        refine: false,
        ..Default::default()
    });
    let fine = err(&DetectOptions::default());
    assert!(fine < coarse, "refined {fine} should beat coarse {coarse}");
    assert!(fine < 9.0, "refined total error {fine}");
}

#[test]
fn gradient_bed_and_sensor_noise() {
    let mut s = Scene::new(three_photos());
    s.gradient = 30.0; // bed brightness varies by 30 levels across the scan
    s.bed = [225.0, 225.0, 223.0];
    s.noise = 2.0;
    assert_found(
        &detect(&s.render(), &DetectOptions::default()),
        &s.photos,
        4.0,
        0.5,
    );
}

#[test]
fn white_bordered_photos_on_a_white_bed() {
    // The margin is 4 levels from the bed: only the faint shadow edge shows the photo.
    let photos = vec![
        photo(450.0, 380.0, 520.0, 400.0, 3.0, Style::WhiteBorder, 4),
        photo(1150.0, 650.0, 400.0, 520.0, -5.0, Style::WhiteBorder, 5),
    ];
    let mut s = Scene::new(photos);
    s.noise = 1.0;
    let found = detect(&s.render(), &DetectOptions::default());
    assert_found(&found, &s.photos, 8.0, 0.8);
}

#[test]
fn touching_photos_are_separated() {
    let photos = vec![
        photo(420.0, 420.0, 480.0, 340.0, 8.0, Style::Colour, 6),
        photo(860.0, 640.0, 400.0, 500.0, -8.0, Style::Colour, 7),
    ];
    let s = Scene::new(photos);
    let img = s.render();
    let merged = detect(
        &img,
        &DetectOptions {
            split: false,
            ..Default::default()
        },
    );
    assert_eq!(
        merged.len(),
        1,
        "precondition: the photos touch and form one blob"
    );
    let found = detect(&img, &DetectOptions::default());
    assert_eq!(found.len(), 2);
    // Where the photos meet, the dividing line is only an estimate: sizes along the contact are
    // good to about 20%, height/tilt are exact. Both photos are found, which is what matters.
    for t in &s.photos {
        let t = &t.rect;
        let m = found
            .iter()
            .min_by(|a, b| {
                let d = |r: &PhotoRect| (r.center.0 - t.center.0).hypot(r.center.1 - t.center.1);
                d(a).total_cmp(&d(b))
            })
            .unwrap();
        assert!(
            (m.center.0 - t.center.0).hypot(m.center.1 - t.center.1) < 45.0,
            "centre {:?} vs {:?}",
            m.center,
            t.center
        );
        assert!((m.width - t.width).abs() < 95.0 && (m.height - t.height).abs() < 95.0);
        assert!((m.angle_deg() - t.angle_deg()).abs() < 1.5);
    }
}

#[test]
fn dust_and_a_lid_strip_are_ignored() {
    let mut s = Scene::new(three_photos());
    s.dust = 60;
    s.lid_strip = true;
    s.noise = 1.0;
    assert_found(
        &detect(&s.render(), &DetectOptions::default()),
        &s.photos,
        4.0,
        0.5,
    );
}

#[test]
fn photo_touching_the_scan_edge() {
    let photos = vec![
        photo(500.0, 400.0, 560.0, 420.0, 2.0, Style::Colour, 8),
        // runs off the bottom edge of the scan
        photo(1100.0, 1000.0, 500.0, 360.0, -3.0, Style::Colour, 9),
    ];
    let s = Scene::new(photos);
    let found = detect(&s.render(), &DetectOptions::default());
    assert_eq!(found.len(), 2);
    let first = found.iter().find(|f| f.center.0 < 800.0).unwrap();
    assert!((first.width - 560.0).abs() < 4.0 && (first.height - 420.0).abs() < 4.0);
}

#[test]
fn bright_hole_inside_a_photo_does_not_shrink_it() {
    let photos = vec![photo(700.0, 500.0, 600.0, 420.0, 5.0, Style::SkyHole, 10)];
    let s = Scene::new(photos);
    assert_found(
        &detect(&s.render(), &DetectOptions::default()),
        &s.photos,
        4.0,
        0.5,
    );
}

#[test]
fn tiny_objects_are_not_photos() {
    let mut photos = three_photos();
    photos.push(photo(1400.0, 150.0, 40.0, 40.0, 0.0, Style::Colour, 11)); // a sticker
    let s = Scene::new(photos);
    let found = detect(&s.render(), &DetectOptions::default());
    assert_eq!(found.len(), 3);
}

#[test]
fn empty_scan_yields_nothing() {
    let img = RgbImage::from_pixel(800, 600, Rgb([255, 255, 255]));
    assert!(detect(&img, &DetectOptions::default()).is_empty());
    let noisy = Scene {
        noise: 2.0,
        ..Scene::new(vec![])
    }
    .render();
    assert!(detect(&noisy, &DetectOptions::default()).is_empty());
}

#[test]
fn dark_bed_with_light_photos() {
    let mut s = Scene::new(three_photos());
    s.bed = [20.0, 20.0, 22.0];
    assert_found(
        &detect(&s.render(), &DetectOptions::default()),
        &s.photos,
        3.0,
        0.5,
    );
}

#[test]
fn photos_overlapping_along_a_long_edge_are_flagged_not_lost() {
    // Known limitation: B covers a long strip of A, the union cannot be split by shape.
    // The merged blob must still be reported, with a low fill value so the GUI warns.
    let photos = vec![
        photo(420.0, 420.0, 480.0, 340.0, 8.0, Style::Colour, 6),
        photo(850.0, 520.0, 400.0, 500.0, -8.0, Style::Colour, 7),
    ];
    let found = detect(&Scene::new(photos).render(), &DetectOptions::default());
    assert_eq!(found.len(), 1);
    assert!(found[0].fill < 0.85, "fill {}", found[0].fill);
}
