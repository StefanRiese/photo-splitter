//! Cutting a (possibly tilted) photo out of the full-resolution scan.

use crate::detect::PhotoRect;
use image::{Rgb, RgbImage};

/// Extract `rect` from `src`, rotating it upright. `inset` pixels are trimmed
/// from every side to drop the thin scanner-bed fringe at the photo edge.
pub fn extract(src: &RgbImage, rect: &PhotoRect, inset: f32) -> RgbImage {
    let w = (rect.width - 2.0 * inset).round().max(1.0) as u32;
    let h = (rect.height - 2.0 * inset).round().max(1.0) as u32;
    let ox = rect.center.0 - rect.u.0 * w as f32 / 2.0 - rect.v.0 * h as f32 / 2.0;
    let oy = rect.center.1 - rect.u.1 * w as f32 / 2.0 - rect.v.1 * h as f32 / 2.0;
    RgbImage::from_fn(w, h, |x, y| {
        let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
        let sx = ox + rect.u.0 * fx + rect.v.0 * fy - 0.5;
        let sy = oy + rect.u.1 * fx + rect.v.1 * fy - 0.5;
        sample(src, sx, sy)
    })
}

fn sample(img: &RgbImage, x: f32, y: f32) -> Rgb<u8> {
    let (w, h) = (img.width() as i32, img.height() as i32);
    let (x0, y0) = (x.floor(), y.floor());
    let (tx, ty) = (x - x0, y - y0);
    let at = |xi: i32, yi: i32| {
        img.get_pixel(xi.clamp(0, w - 1) as u32, yi.clamp(0, h - 1) as u32)
            .0
    };
    let (x0, y0) = (x0 as i32, y0 as i32);
    let (a, b, c, d) = (
        at(x0, y0),
        at(x0 + 1, y0),
        at(x0, y0 + 1),
        at(x0 + 1, y0 + 1),
    );
    let mut out = [0u8; 3];
    for i in 0..3 {
        let top = a[i] as f32 * (1.0 - tx) + b[i] as f32 * tx;
        let bot = c[i] as f32 * (1.0 - tx) + d[i] as f32 * tx;
        out[i] = (top * (1.0 - ty) + bot * ty).round() as u8;
    }
    Rgb(out)
}
