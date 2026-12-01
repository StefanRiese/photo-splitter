//! Separating photos that touch: the blob is eroded (distance transform) until it falls apart
//! into several cores, which are then grown back inside the blob.

use image::{GrayImage, Luma};
use imageproc::{
    distance_transform::{Norm, distance_transform},
    region_labelling::{Connectivity, connected_components},
};
use std::collections::VecDeque;

/// Split `mask` (255 = blob, tightly cropped) into likely single photos.
/// `fill_of` rates how rectangular a piece is (1 = perfect rectangle).
pub fn split(
    mask: &GrayImage,
    min_area: u32,
    depth: u8,
    fill_of: &dyn Fn(&GrayImage) -> f32,
) -> Vec<GrayImage> {
    let whole = || vec![mask.clone()];
    let fill = fill_of(mask);
    if depth == 0 || fill >= 0.93 {
        return whole();
    }
    let Some(pieces) = split_once(mask, min_area) else {
        return whole();
    };
    let fills: Vec<f32> = pieces.iter().map(fill_of).collect();
    let mean = fills.iter().sum::<f32>() / fills.len() as f32;
    if pieces.iter().any(|p| area(p) < min_area) || mean < fill + 0.03 {
        return whole();
    }
    pieces
        .iter()
        .flat_map(|p| split(p, min_area, depth - 1, fill_of))
        .collect()
}

pub fn area(m: &GrayImage) -> u32 {
    m.pixels().filter(|p| p.0[0] != 0).count() as u32
}

fn split_once(mask: &GrayImage, min_area: u32) -> Option<Vec<GrayImage>> {
    let (w, h) = mask.dimensions();
    // distance_transform measures the distance to the nearest non-zero pixel, so feed it the
    // background (padded, so the crop border counts as background).
    let mut inv = GrayImage::from_pixel(w + 2, h + 2, Luma([255]));
    for (x, y, p) in mask.enumerate_pixels() {
        if p.0[0] != 0 {
            inv.put_pixel(x + 1, y + 1, Luma([0]));
        }
    }
    let dt = distance_transform(&inv, Norm::L2);
    let maxd = dt.pixels().map(|p| p.0[0]).max()? as f32;
    if maxd < 4.0 {
        return None;
    }
    let min_core = (min_area / 60).max(12);
    let mut t = maxd * 0.85;
    while t >= (maxd * 0.3).max(2.0) {
        let cores = GrayImage::from_fn(w, h, |x, y| {
            Luma([if dt.get_pixel(x + 1, y + 1).0[0] as f32 >= t {
                255
            } else {
                0
            }])
        });
        let labels = connected_components(&cores, Connectivity::Eight, Luma([0u8]));
        let n = labels.pixels().map(|p| p.0[0]).max().unwrap_or(0) as usize;
        let mut sizes = vec![0u32; n + 1];
        labels.pixels().for_each(|p| sizes[p.0[0] as usize] += 1);
        let keep: Vec<usize> = (1..=n).filter(|&l| sizes[l] >= min_core).collect();
        if keep.len() >= 2 {
            return Some(grow(mask, &labels, &keep));
        }
        t -= maxd * 0.05;
    }
    None
}

/// Grow the seed regions `keep` over all blob pixels (nearest seed wins).
fn grow(
    mask: &GrayImage,
    seeds: &image::ImageBuffer<Luma<u32>, Vec<u32>>,
    keep: &[usize],
) -> Vec<GrayImage> {
    let (w, h) = mask.dimensions();
    let mut owner = vec![0usize; (w * h) as usize];
    let mut queue = VecDeque::new();
    for (x, y, p) in seeds.enumerate_pixels() {
        if let Some(k) = keep.iter().position(|&l| l == p.0[0] as usize) {
            owner[(y * w + x) as usize] = k + 1;
            queue.push_back((x, y));
        }
    }
    while let Some((x, y)) = queue.pop_front() {
        let o = owner[(y * w + x) as usize];
        let neighbours = [
            (x.wrapping_sub(1), y),
            (x + 1, y),
            (x, y.wrapping_sub(1)),
            (x, y + 1),
        ];
        for (nx, ny) in neighbours {
            if nx < w
                && ny < h
                && mask.get_pixel(nx, ny).0[0] != 0
                && owner[(ny * w + nx) as usize] == 0
            {
                owner[(ny * w + nx) as usize] = o;
                queue.push_back((nx, ny));
            }
        }
    }
    (1..=keep.len())
        .map(|k| {
            GrayImage::from_fn(w, h, |x, y| {
                Luma([if owner[(y * w + x) as usize] == k {
                    255
                } else {
                    0
                }])
            })
        })
        .collect()
}
