//! Locating photos inside a flatbed scan.
//!
//! Pipeline (on a downscaled copy of the scan): estimate the bed colour as a smooth plane,
//! mark photo pixels by colour difference and by edge lines, close/fill/clean the mask,
//! label blobs, split blobs that look like several touching photos, fit a rotated rectangle to
//! every blob, drop implausible ones, and finally refine every rectangle on the full-resolution
//! scan.

mod bed;
mod mask;
mod refine;
mod split;

use image::{GrayImage, Luma, RgbImage};
use imageproc::{
    geometry::{convex_hull, min_area_rect},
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
    /// Colour difference (0-255) from the bed that counts as "photo".
    pub threshold: u8,
    /// Minimum photo side as fraction of the shorter scan side.
    pub min_size: f32,
    /// Working resolution: longest side the scan is downscaled to for detection.
    pub work_size: u32,
    /// Explicit background colour; `None` = fit from the scan border.
    pub background: Option<[u8; 3]>,
    /// Also use brightness edges, which finds light photos on a light bed.
    pub edges: bool,
    /// Try to separate photos that touch each other.
    pub split: bool,
    /// Refine the rectangles on the full-resolution scan.
    pub refine: bool,
    /// Blobs that fill less of their rectangle than this are dropped as junk. Lower values keep
    /// merged photo clusters (reported with a low `fill`) instead of losing them.
    pub min_fill: f32,
    /// Blobs more elongated than this (long/short side) are dropped (rulers, lid edges).
    pub max_aspect: f32,
}

impl Default for DetectOptions {
    fn default() -> Self {
        Self {
            threshold: 28,
            min_size: 0.08,
            work_size: 1000,
            background: None,
            edges: true,
            split: true,
            refine: true,
            min_fill: 0.35,
            max_aspect: 12.0,
        }
    }
}

/// Rectangle fitted to a blob, in downscaled coordinates.
struct Fit {
    rect: PhotoRect,
    /// Blob pixels / rectangle area.
    fill: f32,
}

/// Fit a rotated rectangle around the foreground of `mask`; `origin` is its position in the
/// full mask.
fn fit_blob(mask: &GrayImage, origin: (u32, u32)) -> Option<Fit> {
    let (w, h) = mask.dimensions();
    let on = |x: i64, y: i64| {
        x >= 0
            && y >= 0
            && x < w as i64
            && y < h as i64
            && mask.get_pixel(x as u32, y as u32).0[0] != 0
    };
    let mut pts = Vec::new();
    let mut count = 0u32;
    for (x, y, p) in mask.enumerate_pixels() {
        if p.0[0] == 0 {
            continue;
        }
        count += 1;
        let (xi, yi) = (x as i64, y as i64);
        if !(on(xi - 1, yi) && on(xi + 1, yi) && on(xi, yi - 1) && on(xi, yi + 1)) {
            pts.push(Point::new((x + origin.0) as i32, (y + origin.1) as i32));
        }
    }
    if pts.len() < 4 {
        return None;
    }
    let hull = convex_hull(pts);
    if hull.len() < 3 {
        return None;
    }
    let corners = min_area_rect(&hull).map(|p| (p.x as f32, p.y as f32));
    let e1 = (corners[1].0 - corners[0].0, corners[1].1 - corners[0].1);
    let e2 = (corners[2].0 - corners[1].0, corners[2].1 - corners[1].1);
    let (l1, l2) = (e1.0.hypot(e1.1), e2.0.hypot(e2.1));
    // The edge closest to horizontal is the "width": photos stay upright as scanned, only
    // the slight tilt is corrected, never a 90-degree turn.
    let (mut u, wlen, hlen) = if e1.0.abs() >= e1.1.abs() {
        (e1, l1, l2)
    } else {
        (e2, l2, l1)
    };
    let ulen = u.0.hypot(u.1).max(1e-6);
    u = (u.0 / ulen, u.1 / ulen);
    if u.0 < 0.0 {
        u = (-u.0, -u.1);
    }
    // Hull corners are pixel centres; the photo covers half a pixel more on every side.
    let (wlen, hlen) = (wlen + 1.0, hlen + 1.0);
    let cx = corners.iter().map(|p| p.0).sum::<f32>() / 4.0;
    let cy = corners.iter().map(|p| p.1).sum::<f32>() / 4.0;
    Some(Fit {
        rect: PhotoRect {
            center: (cx, cy),
            u,
            v: (-u.1, u.0),
            width: wlen,
            height: hlen,
            fill: 1.0,
            quarters: 0,
        },
        fill: (count as f32 / (wlen * hlen).max(1.0)).min(1.0),
    })
}

pub fn detect(img: &RgbImage, opts: &DetectOptions) -> Vec<PhotoRect> {
    let (fw, fh) = img.dimensions();
    if fw < 8 || fh < 8 {
        return vec![];
    }
    let scale = (opts.work_size as f32 / fw.max(fh) as f32).min(1.0);
    let small = if scale < 1.0 {
        image::imageops::resize(
            img,
            (fw as f32 * scale).round().max(8.0) as u32,
            (fh as f32 * scale).round().max(8.0) as u32,
            image::imageops::FilterType::Triangle,
        )
    } else {
        img.clone()
    };
    let (sw, sh) = small.dimensions();

    let bed = match opts.background {
        Some(c) => bed::Bed::flat(c),
        None => bed::Bed::estimate(&small, opts.threshold as f32),
    };
    let mask = mask::build(&small, &bed, opts);

    // Label blobs and gather their bounding boxes.
    let labels = connected_components(&mask, Connectivity::Eight, Luma([0u8]));
    let n = labels.pixels().map(|p| p.0[0]).max().unwrap_or(0) as usize;
    let mut bbox = vec![(u32::MAX, u32::MAX, 0u32, 0u32); n + 1];
    let mut area = vec![0u32; n + 1];
    for (x, y, p) in labels.enumerate_pixels() {
        let l = p.0[0] as usize;
        if l == 0 {
            continue;
        }
        area[l] += 1;
        let b = &mut bbox[l];
        *b = (b.0.min(x), b.1.min(y), b.2.max(x), b.3.max(y));
    }

    let min_side = opts.min_size * sw.min(sh) as f32;
    let min_area = (min_side * min_side * 0.5) as u32;
    let mut fits: Vec<Fit> = Vec::new();
    for l in 1..=n {
        if area[l] < min_area {
            continue;
        }
        let (x0, y0, x1, y1) = bbox[l];
        let blob = GrayImage::from_fn(x1 - x0 + 1, y1 - y0 + 1, |x, y| {
            Luma([if labels.get_pixel(x + x0, y + y0).0[0] as usize == l {
                255
            } else {
                0
            }])
        });
        let pieces = if opts.split {
            let fill_of = |m: &GrayImage| fit_blob(m, (0, 0)).map_or(0.0, |f| f.fill);
            split::split(&blob, min_area, 3, &fill_of)
        } else {
            vec![blob]
        };
        for piece in pieces {
            if split::area(&piece) >= min_area
                && let Some(f) = fit_blob(&piece, (x0, y0))
            {
                fits.push(f);
            }
        }
    }

    // Plausibility filter: size, shape, and "the whole scan is one blob" (bed estimate failed).
    fits.retain(|f| {
        let (a, b) = (
            f.rect.width.max(f.rect.height),
            f.rect.width.min(f.rect.height),
        );
        b >= min_side
            && a / b <= opts.max_aspect
            && f.fill >= opts.min_fill
            && a * b < 0.97 * (sw * sh) as f32
    });
    // Nested duplicates: drop a small rectangle that sits inside a bigger one.
    let keep: Vec<bool> = (0..fits.len())
        .map(|i| {
            !(0..fits.len()).any(|j| {
                j != i
                    && fits[j].rect.width * fits[j].rect.height
                        > 1.3 * fits[i].rect.width * fits[i].rect.height
                    && fits[j].rect.contains(fits[i].rect.center)
            })
        })
        .collect();
    let mut fits: Vec<Fit> = fits
        .into_iter()
        .zip(keep)
        .filter_map(|(f, k)| k.then_some(f))
        .collect();

    // Back to full resolution, then refine against the original pixels.
    let window = (6.0 / scale).max(6.0);
    let mut rects: Vec<PhotoRect> = fits
        .drain(..)
        .map(|f| {
            let mut r = f.rect.scaled(1.0 / scale);
            r.fill = f.fill;
            if opts.refine {
                refine::refine(img, &bed, &r, window)
            } else {
                r
            }
        })
        .collect();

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
