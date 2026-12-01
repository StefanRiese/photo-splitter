//! Foreground mask: what on the scan is photo and not bed.
//!
//! Two cues are combined: colour difference from the bed model, and (for photos whose
//! border is as light as the bed) a thin edge line found from the image gradient. Edge loops
//! are closed and filled, then dust and loose lines are removed.

use super::DetectOptions;
use super::bed::Bed;
use image::{GrayImage, Luma, RgbImage};
use imageproc::{
    distance_transform::Norm,
    gradients::sobel_gradients,
    morphology::{close, erode, open},
};

pub fn build(small: &RgbImage, bed: &Bed, opts: &DetectOptions) -> GrayImage {
    let (w, h) = small.dimensions();
    let blurred = image::imageops::blur(small, 1.2);
    let (nx, ny) = ((w - 1).max(1) as f32, (h - 1).max(1) as f32);
    let thr = opts.threshold as f32;

    let colour = GrayImage::from_fn(w, h, |x, y| {
        let p = blurred.get_pixel(x, y).0;
        let b = bed.at(x as f32 / nx, y as f32 / ny);
        let d = (0..3)
            .map(|c| (p[c] as f32 - b[c]).abs())
            .fold(0.0, f32::max);
        Luma([if d > thr { 255 } else { 0 }])
    });

    let r = |f: f32| ((w.max(h) as f32 * f).round() as u32).clamp(1, 255) as u8;
    let mut mask = colour.clone();
    if opts.edges
        && let Some(edges) = edge_lines(small, &colour)
    {
        // Bridge breaks in the edge outline and fill what it encloses. The gradient band is a
        // few pixels wider than the real edge, so shrink the filled region back before joining.
        let mut region = close(&edges, Norm::LInf, r(0.004));
        fill_holes(&mut region);
        let region = erode(&region, Norm::LInf, r(0.003));
        for (x, y, p) in region.enumerate_pixels() {
            if p.0[0] != 0 {
                mask.put_pixel(x, y, Luma([255]));
            }
        }
    }

    // Bridge small gaps, fill enclosed holes (e.g. bright sky), drop dust and loose lines.
    let mut mask = close(&mask, Norm::LInf, r(0.004));
    fill_holes(&mut mask);
    open(&mask, Norm::LInf, r(0.004))
}

/// Pixels with a clear brightness edge (relative to the noise measured on the bed), or `None`
/// if the bed is too small to measure noise on.
fn edge_lines(small: &RgbImage, colour: &GrayImage) -> Option<GrayImage> {
    let (w, h) = small.dimensions();
    let blurred = image::imageops::blur(small, 1.6);
    let gray = GrayImage::from_fn(w, h, |x, y| {
        let p = blurred.get_pixel(x, y).0;
        Luma([(0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32).round() as u8])
    });
    let grad = sobel_gradients(&gray);

    // Noise level: gradient statistics of border pixels that are clearly bed.
    let t = (w.min(h) / 60).max(2);
    let mut vals: Vec<f32> = Vec::new();
    for y in 0..h {
        for x in 0..w {
            if (x < t || y < t || x >= w - t || y >= h - t) && colour.get_pixel(x, y).0[0] == 0 {
                vals.push(grad.get_pixel(x, y).0[0] as f32);
            }
        }
    }
    if vals.len() < 50 {
        return None;
    }
    vals.sort_by(|a, b| a.total_cmp(b));
    let med = vals[vals.len() / 2];
    let mut dev: Vec<f32> = vals.iter().map(|v| (v - med).abs()).collect();
    dev.sort_by(|a, b| a.total_cmp(b));
    let mad = dev[dev.len() / 2] * 1.4826;
    let edge_thr = (med + 6.0 * mad).max(5.0);

    Some(GrayImage::from_fn(w, h, |x, y| {
        Luma([if grad.get_pixel(x, y).0[0] as f32 > edge_thr {
            255
        } else {
            0
        }])
    }))
}

/// Set every background pixel that cannot be reached from the image border to foreground.
pub fn fill_holes(mask: &mut GrayImage) {
    let (w, h) = mask.dimensions();
    let (w, h) = (w as usize, h as usize);
    let mut outside = vec![false; w * h];
    let mut stack: Vec<usize> = Vec::new();
    let raw = mask.as_raw();
    let seed = |i: usize, stack: &mut Vec<usize>, outside: &mut Vec<bool>| {
        if raw[i] == 0 && !outside[i] {
            outside[i] = true;
            stack.push(i);
        }
    };
    for x in 0..w {
        seed(x, &mut stack, &mut outside);
        seed((h - 1) * w + x, &mut stack, &mut outside);
    }
    for y in 0..h {
        seed(y * w, &mut stack, &mut outside);
        seed(y * w + w - 1, &mut stack, &mut outside);
    }
    while let Some(i) = stack.pop() {
        let (x, y) = (i % w, i / w);
        if x > 0 {
            seed(i - 1, &mut stack, &mut outside);
        }
        if x + 1 < w {
            seed(i + 1, &mut stack, &mut outside);
        }
        if y > 0 {
            seed(i - w, &mut stack, &mut outside);
        }
        if y + 1 < h {
            seed(i + w, &mut stack, &mut outside);
        }
    }
    for (i, p) in mask.as_mut().iter_mut().enumerate() {
        if !outside[i] {
            *p = 255;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_enclosed_holes_only() {
        let mut m = GrayImage::new(20, 20);
        for y in 4..16 {
            for x in 4..16 {
                m.put_pixel(x, y, Luma([255]));
            }
        }
        m.put_pixel(10, 10, Luma([0])); // hole
        for y in 0..3 {
            m.put_pixel(10, y, Luma([255])); // line touching the border does not enclose anything
        }
        fill_holes(&mut m);
        assert_eq!(m.get_pixel(10, 10).0[0], 255);
        assert_eq!(m.get_pixel(1, 1).0[0], 0);
        assert_eq!(m.get_pixel(10, 3).0[0], 0);
    }
}
