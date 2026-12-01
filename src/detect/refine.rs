//! Sub-pixel refinement of a rectangle found on the downscaled mask, using the full-resolution
//! scan: each side is located by the strongest bed-to-photo transition and the four sides
//! are re-fitted (also correcting the tilt).

use super::PhotoRect;
use super::bed::Bed;
use image::RgbImage;

const SEGMENTS: usize = 8;
const STEP: f32 = 0.5;

/// How far the bed colour is from the pixel at (x, y), bilinearly interpolated.
fn score(img: &RgbImage, bed: &Bed, x: f32, y: f32) -> f32 {
    let (w, h) = img.dimensions();
    let (xf, yf) = (x.floor(), y.floor());
    let (tx, ty) = (x - xf, y - yf);
    let at = |xi: i32, yi: i32| -> f32 {
        let (xc, yc) = (
            xi.clamp(0, w as i32 - 1) as u32,
            yi.clamp(0, h as i32 - 1) as u32,
        );
        let p = img.get_pixel(xc, yc).0;
        let b = bed.at(
            xc as f32 / (w - 1).max(1) as f32,
            yc as f32 / (h - 1).max(1) as f32,
        );
        (0..3)
            .map(|c| (p[c] as f32 - b[c]).abs())
            .fold(0.0, f32::max)
    };
    let (x0, y0) = (xf as i32, yf as i32);
    let top = at(x0, y0) * (1.0 - tx) + at(x0 + 1, y0) * tx;
    let bot = at(x0, y0 + 1) * (1.0 - tx) + at(x0 + 1, y0 + 1) * tx;
    top * (1.0 - ty) + bot * ty
}

struct Edge {
    /// Inward unit normal.
    n: (f32, f32),
    /// Unit tangent along the edge.
    t: (f32, f32),
    /// Midpoint of the edge.
    mid: (f32, f32),
    len: f32,
}

/// Points on the true edge, one per segment (empty if the edge cannot be found).
fn locate(img: &RgbImage, bed: &Bed, e: &Edge, window: f32) -> Vec<(f32, f32)> {
    let (w, h) = (img.width() as f32, img.height() as f32);
    let offsets: Vec<f32> = (0..=((2.0 * window / STEP) as usize))
        .map(|i| -window + i as f32 * STEP)
        .collect();
    let mut points = Vec::new();
    for j in 0..SEGMENTS {
        let s = (-0.42 + 0.84 * (j as f32 + 0.5) / SEGMENTS as f32) * e.len;
        let half = 0.84 * e.len / (2.0 * SEGMENTS as f32);
        let samples = ((2.0 * half / 1.5) as usize).max(3);
        let mut profile = vec![0.0f32; offsets.len()];
        let mut used = 0;
        for k in 0..samples {
            let tt = s - half + 2.0 * half * (k as f32 + 0.5) / samples as f32;
            let base = (e.mid.0 + e.t.0 * tt, e.mid.1 + e.t.1 * tt);
            if base.0 < 0.0 || base.1 < 0.0 || base.0 >= w || base.1 >= h {
                continue;
            }
            used += 1;
            for (i, o) in offsets.iter().enumerate() {
                profile[i] += score(img, bed, base.0 + e.n.0 * o, base.1 + e.n.1 * o);
            }
        }
        if used < 3 {
            continue;
        }
        profile.iter_mut().for_each(|v| *v /= used as f32);
        // Light smoothing, then the steepest rise going inward.
        let sm: Vec<f32> = (0..profile.len())
            .map(|i| {
                let (a, b, c) = (
                    profile[i.saturating_sub(1)],
                    profile[i],
                    profile[(i + 1).min(profile.len() - 1)],
                );
                0.25 * a + 0.5 * b + 0.25 * c
            })
            .collect();
        let d: Vec<f32> = (0..sm.len())
            .map(|i| {
                if i == 0 || i + 1 == sm.len() {
                    0.0
                } else {
                    sm[i + 1] - sm[i - 1]
                }
            })
            .collect();
        let (imax, dmax) = d
            .iter()
            .copied()
            .enumerate()
            .fold((0, f32::MIN), |m, (i, v)| if v > m.1 { (i, v) } else { m });
        if dmax < 1.5 || imax == 0 || imax + 1 >= d.len() {
            continue; // no clear edge here (or it is at the search limit)
        }
        let (a, b, c) = (d[imax - 1], d[imax], d[imax + 1]);
        let denom = a - 2.0 * b + c;
        let shift = if denom.abs() > 1e-6 {
            0.5 * (a - c) / denom
        } else {
            0.0
        };
        let o = offsets[imax] + shift.clamp(-1.0, 1.0) * STEP;
        points.push((
            e.mid.0 + e.t.0 * s + e.n.0 * o,
            e.mid.1 + e.t.1 * s + e.n.1 * o,
        ));
    }
    points
}

fn median(v: &mut [f32]) -> f32 {
    v.sort_by(|a, b| a.total_cmp(b));
    v[v.len() / 2]
}

fn slope(pts: &[(f32, f32)]) -> f32 {
    // least squares y = a + b*x
    let n = pts.len() as f32;
    let (mx, my) = (
        pts.iter().map(|p| p.0).sum::<f32>() / n,
        pts.iter().map(|p| p.1).sum::<f32>() / n,
    );
    let (sxy, sxx) = pts.iter().fold((0.0, 0.0), |(a, b), p| {
        (a + (p.0 - mx) * (p.1 - my), b + (p.0 - mx) * (p.0 - mx))
    });
    if sxx < 1e-6 { 0.0 } else { sxy / sxx }
}

/// Refine `r` (full-resolution coordinates). Returns `r` unchanged when the evidence is weak
/// or the result would move implausibly far.
pub fn refine(img: &RgbImage, bed: &Bed, r: &PhotoRect, window: f32) -> PhotoRect {
    let (c, u, v) = (r.center, r.u, r.v);
    let (hw, hh) = (r.width / 2.0, r.height / 2.0);
    let edge = |n: (f32, f32), t: (f32, f32), dist: f32, len: f32| Edge {
        n,
        t,
        mid: (c.0 - n.0 * dist, c.1 - n.1 * dist),
        len,
    };
    let left = locate(img, bed, &edge(u, v, hw, r.height), window);
    let right = locate(img, bed, &edge((-u.0, -u.1), v, hw, r.height), window);
    let top = locate(img, bed, &edge(v, u, hh, r.width), window);
    let bottom = locate(img, bed, &edge((-v.0, -v.1), u, hh, r.width), window);

    let local = |p: &(f32, f32), a: (f32, f32)| (p.0 - c.0) * a.0 + (p.1 - c.1) * a.1;
    let enough = |e: &Vec<(f32, f32)>| e.len() >= 4;

    // Tilt correction from the slopes of the four sides, in the initial frame.
    let mut deltas = Vec::new();
    for e in [&top, &bottom] {
        if enough(e) {
            let pts: Vec<(f32, f32)> = e.iter().map(|p| (local(p, u), local(p, v))).collect();
            deltas.push(slope(&pts).atan());
        }
    }
    for e in [&left, &right] {
        if enough(e) {
            let pts: Vec<(f32, f32)> = e.iter().map(|p| (local(p, v), local(p, u))).collect();
            deltas.push((-slope(&pts)).atan());
        }
    }
    let delta = if deltas.is_empty() {
        0.0
    } else {
        deltas.iter().sum::<f32>() / deltas.len() as f32
    };
    if delta.abs() > 2.0f32.to_radians() {
        return *r;
    }
    let (s, co) = delta.sin_cos();
    let nu = (u.0 * co + v.0 * s, u.1 * co + v.1 * s);
    let nv = (-nu.1, nu.0);

    let side = |e: &Vec<(f32, f32)>, axis: (f32, f32), fallback: f32| {
        if enough(e) {
            median(&mut e.iter().map(|p| local(p, axis)).collect::<Vec<_>>())
        } else {
            fallback
        }
    };
    let xl = side(&left, nu, -hw);
    let xr = side(&right, nu, hw);
    let yt = side(&top, nv, -hh);
    let yb = side(&bottom, nv, hh);
    let (nw, nh) = (xr - xl, yb - yt);
    let center = (
        c.0 + nu.0 * (xl + xr) / 2.0 + nv.0 * (yt + yb) / 2.0,
        c.1 + nu.1 * (xl + xr) / 2.0 + nv.1 * (yt + yb) / 2.0,
    );
    let moved = (center.0 - c.0).hypot(center.1 - c.1);
    if nw < 0.8 * r.width
        || nh < 0.8 * r.height
        || nw > 1.1 * r.width + 2.0 * window
        || nh > 1.1 * r.height + 2.0 * window
        || moved > 2.0 * window
    {
        return *r;
    }
    PhotoRect {
        center,
        u: nu,
        v: nv,
        width: nw,
        height: nh,
        ..*r
    }
}
