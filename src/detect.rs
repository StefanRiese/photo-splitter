//! Locating photos inside a flatbed scan.
//!
//! Strategy: estimate the scanner-bed colour from the image border, mark every
//! pixel that differs from it, clean the mask up morphologically, label the
//! connected blobs and fit a minimum-area rotated rectangle around each blob.

use image::{GrayImage, Luma, RgbImage};
use imageproc::{
    distance_transform::Norm,
    filter::gaussian_blur_f32,
    geometry::{convex_hull, min_area_rect},
    morphology::{close, open},
    point::Point,
    region_labelling::{Connectivity, connected_components},
};

/// A rotated rectangle in full-resolution image coordinates.
#[derive(Debug, Clone, Copy)]
pub struct PhotoRect {
    /// Centre of the rectangle.
    pub center: (f32, f32),
    /// Unit vector along the "width" edge (angle to x axis within ±45°).
    pub u: (f32, f32),
    /// Unit vector along the "height" edge (perpendicular to `u`).
    pub v: (f32, f32),
    pub width: f32,
    pub height: f32,
    /// Blob area / rectangle area; low values hint at touching photos.
    pub fill: f32,
    /// Extra clockwise quarter turns (0..=3) applied to the extracted photo.
    pub quarters: u8,
}

impl PhotoRect {
    /// Rotation of the photo relative to the scan axes, in degrees.
    pub fn angle_deg(&self) -> f32 {
        self.u.1.atan2(self.u.0).to_degrees()
    }
}

#[derive(Debug, Clone)]
pub struct DetectOptions {
    /// Per-channel difference from the background that counts as "photo".
    pub threshold: u8,
    /// Minimum photo side as fraction of the shorter scan side.
    pub min_size: f32,
    /// Working resolution: longest side the scan is downscaled to for detection.
    pub work_size: u32,
    /// Explicit background colour; `None` = estimate from the border.
    pub background: Option<[u8; 3]>,
}

impl Default for DetectOptions {
    fn default() -> Self {
        Self {
            threshold: 28,
            min_size: 0.08,
            work_size: 1000,
            background: None,
        }
    }
}

/// Median colour of a thin frame around the image.
pub fn estimate_background(img: &RgbImage) -> [u8; 3] {
    let (w, h) = img.dimensions();
    let t = (w.min(h) / 100).max(1);
    let mut ch: [Vec<u8>; 3] = Default::default();
    let mut push = |x: u32, y: u32| {
        let p = img.get_pixel(x, y).0;
        for c in 0..3 {
            ch[c].push(p[c]);
        }
    };
    for y in 0..h {
        for x in 0..w {
            if x < t || y < t || x >= w - t || y >= h - t {
                push(x, y);
            }
        }
    }
    let mut out = [0u8; 3];
    for c in 0..3 {
        ch[c].sort_unstable();
        out[c] = ch[c][ch[c].len() / 2];
    }
    out
}

/// Foreground mask (255 = photo) at the given image's resolution.
pub fn foreground_mask(img: &RgbImage, bg: [u8; 3], threshold: u8) -> GrayImage {
    let blurred = image::DynamicImage::ImageRgb8(img.clone())
        .blur(1.5)
        .to_rgb8();
    GrayImage::from_fn(img.width(), img.height(), |x, y| {
        let p = blurred.get_pixel(x, y).0;
        let d = (0..3).map(|c| p[c].abs_diff(bg[c])).max().unwrap();
        Luma([if d > threshold { 255 } else { 0 }])
    })
}

pub fn detect(img: &RgbImage, opts: &DetectOptions) -> Vec<PhotoRect> {
    let (fw, fh) = img.dimensions();
    let scale = (opts.work_size as f32 / fw.max(fh) as f32).min(1.0);
    let small = if scale < 1.0 {
        image::imageops::resize(
            img,
            (fw as f32 * scale).round() as u32,
            (fh as f32 * scale).round() as u32,
            image::imageops::FilterType::Triangle,
        )
    } else {
        img.clone()
    };

    let bg = opts
        .background
        .unwrap_or_else(|| estimate_background(&small));
    let mut mask = foreground_mask(&small, bg, opts.threshold);
    // Remove dust/speckle, then bridge gaps inside photos (e.g. bright sky
    // matching the bed colour). Radii are relative to the working resolution.
    let r = |f: f32| {
        ((small.width().max(small.height()) as f32 * f).round() as u32).clamp(1, 255) as u8
    };
    mask = open(&mask, Norm::LInf, r(0.003));
    mask = close(&mask, Norm::LInf, r(0.007));
    mask = gaussian_blur_f32(&mask, 0.8);
    for p in mask.pixels_mut() {
        p.0[0] = if p.0[0] > 127 { 255 } else { 0 };
    }

    let labels = connected_components(&mask, Connectivity::Eight, Luma([0u8]));
    let n = labels.pixels().map(|p| p.0[0]).max().unwrap_or(0) as usize;
    let mut points: Vec<Vec<Point<i32>>> = vec![Vec::new(); n + 1];
    let mut areas = vec![0u32; n + 1];
    for (x, y, p) in labels.enumerate_pixels() {
        let l = p.0[0] as usize;
        if l == 0 {
            continue;
        }
        areas[l] += 1;
        // Only boundary-ish pixels matter for the hull; keep every 1px edge.
        let edge = x == 0
            || y == 0
            || x + 1 == labels.width()
            || y + 1 == labels.height()
            || [(x - 1, y), (x + 1, y), (x, y - 1), (x, y + 1)]
                .iter()
                .any(|&(nx, ny)| labels.get_pixel(nx, ny).0[0] as usize != l);
        if edge {
            points[l].push(Point::new(x as i32, y as i32));
        }
    }

    let min_side = opts.min_size * small.width().min(small.height()) as f32;
    let mut rects = Vec::new();
    for l in 1..=n {
        if points[l].len() < 4 {
            continue;
        }
        let hull = convex_hull(std::mem::take(&mut points[l]));
        if hull.len() < 3 {
            continue;
        }
        let rect = min_area_rect(&hull);
        let c: Vec<(f32, f32)> = rect.iter().map(|p| (p.x as f32, p.y as f32)).collect();
        let e1 = (c[1].0 - c[0].0, c[1].1 - c[0].1);
        let e2 = (c[2].0 - c[1].0, c[2].1 - c[1].1);
        let (l1, l2) = (e1.0.hypot(e1.1), e2.0.hypot(e2.1));
        if l1.min(l2) < min_side {
            continue;
        }
        // Pick the edge closest to horizontal as "width" so photos stay upright
        // as scanned (we only correct the slight tilt, never rotate by 90°).
        let (mut u, wlen, _, hlen) = if e1.0.abs() >= e1.1.abs() {
            (e1, l1, e2, l2)
        } else {
            (e2, l2, e1, l1)
        };
        u = (u.0 / wlen, u.1 / wlen);
        if u.0 < 0.0 {
            u = (-u.0, -u.1);
        }
        // v is exactly perpendicular to u and points down.
        let v = (-u.1, u.0);
        let cx = c.iter().map(|p| p.0).sum::<f32>() / 4.0;
        let cy = c.iter().map(|p| p.1).sum::<f32>() / 4.0;
        rects.push(PhotoRect {
            center: (cx / scale, cy / scale),
            u,
            v,
            width: wlen / scale,
            height: hlen / scale,
            fill: areas[l] as f32 / (l1 * l2).max(1.0),
            quarters: 0,
        });
    }
    // Reading order: top-to-bottom, then left-to-right.
    rects.sort_by(|a, b| {
        let band = a.height.min(b.height) / 2.0;
        if (a.center.1 - b.center.1).abs() > band {
            a.center.1.total_cmp(&b.center.1)
        } else {
            a.center.0.total_cmp(&b.center.0)
        }
    });
    rects
}

impl PhotoRect {
    /// A rectangle centred at `center` with the given size, rotated by `angle_deg`.
    pub fn new(center: (f32, f32), width: f32, height: f32, angle_deg: f32) -> Self {
        let mut r = PhotoRect {
            center,
            u: (1.0, 0.0),
            v: (0.0, 1.0),
            width,
            height,
            fill: 1.0,
            quarters: 0,
        };
        r.set_angle_deg(angle_deg);
        r
    }

    pub fn set_angle_deg(&mut self, deg: f32) {
        let (s, c) = deg.to_radians().sin_cos();
        self.u = (c, s);
        self.v = (-s, c);
    }

    /// Corners in the order top-left, top-right, bottom-right, bottom-left
    /// (relative to the photo's own orientation).
    pub fn corners(&self) -> [(f32, f32); 4] {
        let (hw, hh) = (self.width / 2.0, self.height / 2.0);
        [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].map(|(sx, sy)| {
            (
                self.center.0 + self.u.0 * hw * sx + self.v.0 * hh * sy,
                self.center.1 + self.u.1 * hw * sx + self.v.1 * hh * sy,
            )
        })
    }

    /// Coordinates of image point `p` in the photo's own frame, relative to its centre.
    pub fn to_local(&self, p: (f32, f32)) -> (f32, f32) {
        let d = (p.0 - self.center.0, p.1 - self.center.1);
        (
            d.0 * self.u.0 + d.1 * self.u.1,
            d.0 * self.v.0 + d.1 * self.v.1,
        )
    }

    pub fn contains(&self, p: (f32, f32)) -> bool {
        let (lx, ly) = self.to_local(p);
        lx.abs() <= self.width / 2.0 && ly.abs() <= self.height / 2.0
    }

    pub fn rotate_cw(&mut self) {
        self.quarters = (self.quarters + 1) % 4;
    }

    pub fn rotate_ccw(&mut self) {
        self.quarters = (self.quarters + 3) % 4;
    }

    /// The extraction frame after the quarter turns: `(u, v, width, height)` where `u` is the
    /// output's x axis and `v` its y axis, both expressed in scan coordinates.
    /// One clockwise turn maps `(u, v, w, h)` to `(-v, u, h, w)`.
    pub fn oriented(&self) -> ((f32, f32), (f32, f32), f32, f32) {
        let (mut u, mut v, mut w, mut h) = (self.u, self.v, self.width, self.height);
        for _ in 0..self.quarters % 4 {
            (u, v, w, h) = ((-v.0, -v.1), u, h, w);
        }
        (u, v, w, h)
    }

    /// The same rectangle for an image scaled by `s`.
    pub fn scaled(&self, s: f32) -> Self {
        PhotoRect {
            center: (self.center.0 * s, self.center.1 * s),
            width: self.width * s,
            height: self.height * s,
            ..*self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;

    /// White bed with filled, rotated, textured rectangles.
    fn synthetic(rects: &[PhotoRect]) -> RgbImage {
        let mut img = RgbImage::from_pixel(1600, 1100, Rgb([250, 250, 250]));
        for (n, r) in rects.iter().enumerate() {
            for y in 0..img.height() {
                for x in 0..img.width() {
                    let p = r.to_local((x as f32, y as f32));
                    if p.0.abs() < r.width / 2.0 && p.1.abs() < r.height / 2.0 {
                        let g = 60 + (n as u32 * 40) as u8 + ((p.0 / 20.0).sin() * 30.0) as u8;
                        img.put_pixel(x, y, Rgb([g, 90, 140]));
                    }
                }
            }
        }
        img
    }

    #[test]
    fn finds_tilted_photos() {
        let truth = [
            PhotoRect::new((420.0, 380.0), 500.0, 380.0, 4.0),
            PhotoRect::new((1100.0, 400.0), 420.0, 560.0, -6.0),
            PhotoRect::new((600.0, 910.0), 600.0, 330.0, 1.5),
        ];
        let found = detect(&synthetic(&truth), &DetectOptions::default());
        assert_eq!(found.len(), 3);
        for t in &truth {
            let m = found
                .iter()
                .find(|f| (f.center.0 - t.center.0).hypot(f.center.1 - t.center.1) < 15.0)
                .expect("photo not found");
            assert!(
                (m.width - t.width).abs() < 12.0,
                "{} vs {}",
                m.width,
                t.width
            );
            assert!(
                (m.height - t.height).abs() < 12.0,
                "h {} vs {} (w {} vs {}, ang {} vs {})",
                m.height,
                t.height,
                m.width,
                t.width,
                m.angle_deg(),
                t.angle_deg()
            );
            assert!((m.angle_deg() - t.angle_deg()).abs() < 1.0);
            assert!(m.fill > 0.9);
        }
    }

    #[test]
    fn empty_scan_yields_nothing() {
        let img = RgbImage::from_pixel(800, 600, Rgb([255, 255, 255]));
        assert!(detect(&img, &DetectOptions::default()).is_empty());
    }

    #[test]
    fn extraction_is_upright() {
        let truth = PhotoRect::new((400.0, 300.0), 300.0, 200.0, 7.0);
        let img = synthetic(&[truth]);
        let crop = crate::extract::extract(&img, &truth, 0.0);
        assert_eq!((crop.width(), crop.height()), (300, 200));
        // Interior is photo-coloured right up to the corners (blue channel 140).
        for (x, y) in [(3, 3), (296, 3), (3, 196), (296, 196)] {
            assert_eq!(crop.get_pixel(x, y).0[2], 140);
        }
    }
}
