//! Model of the scanner bed colour: a plane `a + b*x + c*y` per channel, fitted robustly to the
//! border of the scan. Handles lid vignetting/gradients and ignores photos that touch the edge.

use image::RgbImage;

#[derive(Clone, Debug)]
pub struct Bed {
    /// Per channel: `[offset, slope in x, slope in y]` with x, y normalised to 0..1.
    coef: [[f32; 3]; 3],
}

impl Bed {
    pub fn flat(c: [u8; 3]) -> Self {
        Bed {
            coef: c.map(|v| [v as f32, 0.0, 0.0]),
        }
    }

    /// Expected bed colour at normalised position (0..1, 0..1).
    #[inline]
    pub fn at(&self, x: f32, y: f32) -> [f32; 3] {
        std::array::from_fn(|c| self.coef[c][0] + self.coef[c][1] * x + self.coef[c][2] * y)
    }

    /// Fit the bed from a frame around the image. `threshold` is the colour difference that
    /// separates photo from bed; border pixels further off than that are treated as photos.
    pub fn estimate(img: &RgbImage, threshold: f32) -> Self {
        let (w, h) = img.dimensions();
        let t = (w.min(h) / 60).max(2);
        let (nx, ny) = ((w - 1).max(1) as f32, (h - 1).max(1) as f32);
        let mut samples: Vec<(f32, f32, [f32; 3])> = Vec::new();
        for y in 0..h {
            for x in 0..w {
                if (x < t || y < t || x >= w - t || y >= h - t) && (x + y) % 2 == 0 {
                    let p = img.get_pixel(x, y).0;
                    samples.push((x as f32 / nx, y as f32 / ny, p.map(|v| v as f32)));
                }
            }
        }
        let median = |vals: &mut Vec<f32>| {
            vals.sort_by(|a, b| a.total_cmp(b));
            vals[vals.len() / 2]
        };
        let med: [f32; 3] =
            std::array::from_fn(|c| median(&mut samples.iter().map(|s| s.2[c]).collect()));
        let flat = Bed {
            coef: med.map(|v| [v, 0.0, 0.0]),
        };

        let diff = |bed: &Bed, s: &(f32, f32, [f32; 3])| {
            let b = bed.at(s.0, s.1);
            (0..3).map(|c| (s.2[c] - b[c]).abs()).fold(0.0, f32::max)
        };
        let mut inliers: Vec<&(f32, f32, [f32; 3])> = samples
            .iter()
            .filter(|s| diff(&flat, s) <= threshold)
            .collect();
        let mut bed = flat.clone();
        let cut = (threshold * 0.6).max(6.0);
        for _ in 0..3 {
            if inliers.len() < 30 {
                return flat;
            }
            let Some(fit) = fit_planes(&inliers) else {
                return flat;
            };
            bed = fit;
            inliers = samples.iter().filter(|s| diff(&bed, s) <= cut).collect();
        }
        // Distrust wild extrapolations or a border that is mostly photo.
        let steep = bed.coef.iter().any(|c| c[1].abs() + c[2].abs() > 80.0);
        if steep || inliers.len() * 3 < samples.len() {
            return flat;
        }
        bed
    }
}

fn fit_planes(samples: &[&(f32, f32, [f32; 3])]) -> Option<Bed> {
    // Normal equations for v = a + b*x + c*y.
    let n = samples.len() as f64;
    let (mut sx, mut sy, mut sxx, mut sxy, mut syy) = (0.0f64, 0.0f64, 0.0f64, 0.0f64, 0.0f64);
    for s in samples {
        let (x, y) = (s.0 as f64, s.1 as f64);
        sx += x;
        sy += y;
        sxx += x * x;
        sxy += x * y;
        syy += y * y;
    }
    let m = [[n, sx, sy], [sx, sxx, sxy], [sy, sxy, syy]];
    let det = det3(&m);
    if det.abs() < 1e-9 * n * n * n {
        return None;
    }
    let mut coef = [[0.0f32; 3]; 3];
    for (c, out) in coef.iter_mut().enumerate() {
        let (mut sv, mut sxv, mut syv) = (0.0f64, 0.0f64, 0.0f64);
        for s in samples {
            let v = s.2[c] as f64;
            sv += v;
            sxv += s.0 as f64 * v;
            syv += s.1 as f64 * v;
        }
        let rhs = [sv, sxv, syv];
        for (k, o) in out.iter_mut().enumerate() {
            let mut mk = m;
            for r in 0..3 {
                mk[r][k] = rhs[r];
            }
            *o = (det3(&mk) / det) as f32;
        }
    }
    Some(Bed { coef })
}

fn det3(m: &[[f64; 3]; 3]) -> f64 {
    m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;

    #[test]
    fn recovers_a_gradient_and_ignores_a_photo_on_the_border() {
        let mut img = RgbImage::from_fn(400, 300, |x, y| {
            let v = 230.0 + 20.0 * x as f32 / 399.0 - 10.0 * y as f32 / 299.0;
            Rgb([v as u8, v as u8, v as u8])
        });
        // a dark photo touching the left edge
        for y in 100..200 {
            for x in 0..120 {
                img.put_pixel(x, y, Rgb([40, 60, 90]));
            }
        }
        let bed = Bed::estimate(&img, 28.0);
        for (x, y) in [(0.1f32, 0.1f32), (0.9, 0.9), (0.5, 0.5), (0.05, 0.5)] {
            let want = 230.0 + 20.0 * x - 10.0 * y;
            let got = bed.at(x, y)[0];
            assert!((got - want).abs() < 2.0, "({x},{y}): {got} vs {want}");
        }
    }

    #[test]
    fn flat_bed_is_flat() {
        let img = RgbImage::from_pixel(200, 100, Rgb([240, 241, 239]));
        let b = Bed::estimate(&img, 28.0).at(0.5, 0.5);
        assert_eq!(
            (b[0].round(), b[1].round(), b[2].round()),
            (240.0, 241.0, 239.0)
        );
    }
}
