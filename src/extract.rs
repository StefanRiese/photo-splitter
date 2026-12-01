//! Cutting a (possibly tilted) photo out of the full-resolution scan.
//!
//! Resampling is done once, directly from the scan, with a Catmull-Rom bicubic filter.
//! Photos that are not tilted are copied pixel-exactly. Works for 8- and 16-bit scans.

use crate::detect::PhotoRect;
use image::{ImageBuffer, Primitive, Rgb};
use num_traits::{Bounded, NumCast};
use rayon::prelude::*;

type Buf<T> = ImageBuffer<Rgb<T>, Vec<T>>;

/// Extract `rect` from `src`, rotated upright (plus the rect's quarter turns).
/// `inset` pixels are trimmed from every side to drop the thin scanner-bed fringe.
pub fn extract<T>(src: &Buf<T>, rect: &PhotoRect, inset: f32) -> Buf<T>
where
    T: Primitive + Send + Sync + 'static,
    Rgb<T>: image::Pixel<Subpixel = T>,
{
    let (u, v, fw, fh) = rect.oriented();
    let w = (fw - 2.0 * inset).round().max(1.0) as u32;
    let h = (fh - 2.0 * inset).round().max(1.0) as u32;
    // Scan position of the output pixel grid origin (corner of output pixel 0,0).
    let ox = rect.center.0 - u.0 * w as f32 / 2.0 - v.0 * h as f32 / 2.0;
    let oy = rect.center.1 - u.1 * w as f32 / 2.0 - v.1 * h as f32 / 2.0;
    // Position of output pixel (0,0)'s centre in sample-index coordinates.
    let mut sx0 = ox + (u.0 + v.0) * 0.5 - 0.5;
    let mut sy0 = oy + (u.1 + v.1) * 0.5 - 0.5;

    // Axis-aligned: snap to whole pixels and copy, no resampling at all.
    let aligned = (u.0.abs() < 1e-5 || u.1.abs() < 1e-5) && (v.0.abs() < 1e-5 || v.1.abs() < 1e-5);
    if aligned {
        sx0 = sx0.round();
        sy0 = sy0.round();
    }

    let (sw, sh) = (src.width() as i32, src.height() as i32);
    let max = <T as Bounded>::max_value().to_f32().unwrap();
    let raw = src.as_raw();
    let at = |x: i32, y: i32, c: usize| -> f32 {
        let (x, y) = (x.clamp(0, sw - 1) as usize, y.clamp(0, sh - 1) as usize);
        raw[(y * sw as usize + x) * 3 + c].to_f32().unwrap()
    };

    let mut out = vec![<T as NumCast>::from(0).unwrap(); (w * h * 3) as usize];
    out.par_chunks_mut(w as usize * 3)
        .enumerate()
        .for_each(|(y, row)| {
            for x in 0..w as usize {
                let sx = sx0 + u.0 * x as f32 + v.0 * y as f32;
                let sy = sy0 + u.1 * x as f32 + v.1 * y as f32;
                for c in 0..3 {
                    let val = if aligned {
                        at(sx.round() as i32, sy.round() as i32, c)
                    } else {
                        bicubic(&at, sx, sy, c)
                    };
                    row[x * 3 + c] = <T as NumCast>::from(val.clamp(0.0, max).round()).unwrap();
                }
            }
        });
    ImageBuffer::from_raw(w, h, out).expect("buffer size")
}

fn weights(t: f32) -> [f32; 4] {
    // Catmull-Rom spline.
    let (t2, t3) = (t * t, t * t * t);
    [
        -0.5 * t3 + t2 - 0.5 * t,
        1.5 * t3 - 2.5 * t2 + 1.0,
        -1.5 * t3 + 2.0 * t2 + 0.5 * t,
        0.5 * t3 - 0.5 * t2,
    ]
}

fn bicubic(at: &impl Fn(i32, i32, usize) -> f32, x: f32, y: f32, c: usize) -> f32 {
    let (x0, y0) = (x.floor(), y.floor());
    let (wx, wy) = (weights(x - x0), weights(y - y0));
    let (x0, y0) = (x0 as i32, y0 as i32);
    let mut sum = 0.0;
    for (j, wyj) in wy.iter().enumerate() {
        let mut row = 0.0;
        for (i, wxi) in wx.iter().enumerate() {
            row += wxi * at(x0 - 1 + i as i32, y0 - 1 + j as i32, c);
        }
        sum += wyj * row;
    }
    sum
}
