use image::{ImageBuffer, Rgb, RgbImage};
use photo_splitter::detect::PhotoRect;
use photo_splitter::extract::extract;
use photo_splitter::io::Format;
use photo_splitter::scan::{Pixels, Rgb16Image, Scan, save};
use std::path::PathBuf;

fn tmp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("photo-splitter-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

/// Asymmetric image so any flip/rotation mistake is visible.
fn pattern8(w: u32, h: u32) -> RgbImage {
    RgbImage::from_fn(w, h, |x, y| {
        Rgb([
            (x * 255 / w) as u8,
            (y * 255 / h) as u8,
            ((x + 2 * y) % 251) as u8,
        ])
    })
}

fn pattern16(w: u32, h: u32) -> Rgb16Image {
    ImageBuffer::from_fn(w, h, |x, y| {
        Rgb([
            (x * 65535 / w) as u16,
            (y * 65535 / h) as u16,
            ((x * 7 + y * 13) % 65521) as u16,
        ])
    })
}

#[test]
fn untilted_crop_is_pixel_exact() {
    let img = pattern8(300, 200);
    let rect = PhotoRect::new((150.5, 100.5), 101.0, 61.0, 0.0);
    let crop = extract(&img, &rect, 0.0);
    assert_eq!(crop.dimensions(), (101, 61));
    for y in 0..61 {
        for x in 0..101 {
            assert_eq!(
                crop.get_pixel(x, y),
                img.get_pixel(100 + x, 70 + y),
                "at {x},{y}"
            );
        }
    }
}

#[test]
fn quarter_turns_match_image_rotation() {
    let img = pattern8(300, 200);
    let base = PhotoRect::new((150.0, 100.0), 120.0, 80.0, 0.0);
    let plain = extract(&img, &base, 0.0);
    let expected = [
        plain.clone(),
        image::imageops::rotate90(&plain),
        image::imageops::rotate180(&plain),
        image::imageops::rotate270(&plain),
    ];
    for (q, want) in expected.iter().enumerate() {
        let mut r = base;
        r.quarters = q as u8;
        assert_eq!(&extract(&img, &r, 0.0), want, "quarter {q}");
    }
    let mut r = base;
    r.rotate_cw();
    r.rotate_ccw();
    assert_eq!(r.quarters, 0);
    r.rotate_ccw();
    assert_eq!(r.quarters, 3);
}

#[test]
fn sixteen_bit_data_is_kept() {
    let img = pattern16(300, 200);
    let rect = PhotoRect::new((150.0, 100.0), 100.0, 60.0, 0.0);
    let crop = extract(&img, &rect, 0.0);
    assert_eq!(crop.get_pixel(5, 5), img.get_pixel(100 + 5, 70 + 5));
    assert!(
        crop.pixels().any(|p| p.0[0] % 256 != p.0[0] / 256),
        "values use the full 16 bit range"
    );
}

#[test]
fn tilted_crop_of_smooth_gradient_is_accurate() {
    // A smooth ramp stays smooth under bicubic resampling; error should be tiny.
    let img = RgbImage::from_fn(400, 400, |x, y| Rgb([(x / 2) as u8, (y / 2) as u8, 100]));
    let rect = PhotoRect::new((200.0, 200.0), 200.0, 120.0, 12.0);
    let crop = extract(&img, &rect, 0.0);
    let (u, v, _, _) = rect.oriented();
    let mut worst = 0.0f32;
    for y in (10..110).step_by(7) {
        for x in (10..190).step_by(7) {
            let sx = 200.0 + u.0 * (x as f32 + 0.5 - 100.0) + v.0 * (y as f32 + 0.5 - 60.0);
            let sy = 200.0 + u.1 * (x as f32 + 0.5 - 100.0) + v.1 * (y as f32 + 0.5 - 60.0);
            let p = crop.get_pixel(x, y).0;
            worst = worst
                .max((p[0] as f32 - (sx - 0.5) / 2.0).abs())
                .max((p[1] as f32 - (sy - 0.5) / 2.0).abs());
        }
    }
    assert!(worst < 1.5, "worst deviation {worst}");
}

fn icc() -> Vec<u8> {
    (0..300u32).map(|i| (i * 7 % 256) as u8).collect()
}

#[test]
fn dpi_and_icc_survive_every_format() {
    let photo = Pixels::Rgb8(pattern8(64, 48));
    for (fmt, name) in [
        (Format::Jpg, "a.jpg"),
        (Format::Png, "a.png"),
        (Format::Tiff, "a.tif"),
    ] {
        let path = tmp(name);
        save(&photo, &path, fmt, 95, Some(&icc()), Some((600.0, 600.0))).unwrap();
        let back = Scan::open(&path).unwrap();
        let (x, y) = back.dpi.unwrap_or_else(|| panic!("{name}: dpi lost"));
        assert!(
            (x - 600.0).abs() < 1.0 && (y - 600.0).abs() < 1.0,
            "{name}: dpi {x}x{y}"
        );
        assert_eq!(
            back.icc.as_deref(),
            Some(&icc()[..]),
            "{name}: icc profile changed"
        );
    }
}

#[test]
fn lossless_formats_roundtrip_16bit_exactly() {
    let photo = Pixels::Rgb16(pattern16(64, 48));
    for (fmt, name) in [(Format::Png, "b.png"), (Format::Tiff, "b.tif")] {
        let path = tmp(name);
        save(&photo, &path, fmt, 95, None, None).unwrap();
        let back = Scan::open(&path).unwrap();
        match (&photo, &back.pixels) {
            (Pixels::Rgb16(a), Pixels::Rgb16(b)) => assert_eq!(a, b, "{name}"),
            _ => panic!("{name}: not read back as 16-bit"),
        }
    }
}

#[test]
fn jpeg_keeps_colour_detail() {
    // Alternating saturated columns: 4:2:0/4:2:2 subsampling would smear them.
    let img = RgbImage::from_fn(64, 64, |x, _| {
        if x % 2 == 0 {
            Rgb([255, 0, 0])
        } else {
            Rgb([0, 0, 255])
        }
    });
    let path = tmp("c.jpg");
    save(&Pixels::Rgb8(img), &path, Format::Jpg, 98, None, None).unwrap();
    let back = Scan::open(&path).unwrap().into_rgb8();
    let p = back.get_pixel(30, 30).0;
    let q = back.get_pixel(31, 30).0;
    assert!(
        p[0] > 200 && p[2] < 60 && q[2] > 200 && q[0] < 60,
        "{p:?} {q:?}"
    );
}

#[test]
fn opens_ycbcr_tiff() {
    use tiff::encoder::{TiffEncoder, colortype::YCbCr8};
    let dir = std::env::temp_dir().join("ps_ycbcr_test");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("ycc.tif");
    // Neutral grey: Y=128, Cb=Cr=128 -> RGB 128.
    let data = vec![128u8; 8 * 6 * 3];
    let mut f = std::io::BufWriter::new(std::fs::File::create(&path).unwrap());
    TiffEncoder::new(&mut f)
        .unwrap()
        .write_image::<YCbCr8>(8, 6, &data)
        .unwrap();
    drop(f);
    let scan = photo_splitter::scan::Scan::open(&path).unwrap();
    let rgb = scan.rgb8();
    assert_eq!(rgb.dimensions(), (8, 6));
    assert!(
        rgb.pixels()
            .all(|p| p.0.iter().all(|&c| c.abs_diff(128) <= 1))
    );
}
