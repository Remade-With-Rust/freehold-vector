#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::*;
use image::RgbaImage;

fn rgba(w: u32, h: u32) -> RgbaImage {
    RgbaImage::from_fn(w, h, |x, y| Rgba([(x * 13) as u8, (y * 29) as u8, (x * y) as u8, (255 - x) as u8]))
}

fn every_png_colour_type() -> Vec<DynamicImage> {
    let base = DynamicImage::ImageRgba8(rgba(37, 21));
    vec![
        DynamicImage::ImageLuma8(base.to_luma8()),
        DynamicImage::ImageLumaA8(base.to_luma_alpha8()),
        DynamicImage::ImageRgb8(base.to_rgb8()),
        base.clone(),
        DynamicImage::ImageLuma16(base.to_luma16()),
        DynamicImage::ImageLumaA16(base.to_luma_alpha16()),
        DynamicImage::ImageRgb16(base.to_rgb16()),
        DynamicImage::ImageRgba16(base.to_rgba16()),
    ]
}

#[test]
fn png_round_trips_every_colour_type() {
    for img in every_png_colour_type() {
        let png = img.to_png().unwrap();
        assert_eq!(dimensions(&png).unwrap(), (37, 21));
        assert_eq!(color_type(&png).unwrap(), img.color());
        assert_eq!(load(&png).unwrap(), img, "{:?}", img.color());
        assert_eq!(encode(&img, ImageFormat::Png).unwrap(), png);
    }
    // An ImageBuffer writes what the DynamicImage holding it writes.
    let px = rgba(5, 3);
    assert_eq!(px.to_png().unwrap(), DynamicImage::ImageRgba8(px.clone()).to_png().unwrap());
    let grey = DynamicImage::ImageRgba8(px).to_luma16();
    assert_eq!(grey.to_png().unwrap(), DynamicImage::ImageLuma16(grey.clone()).to_png().unwrap());
}

/// The PNG decoder gives what `image`'s own decoder (png 0.18) gave, and `image` reads ours back
/// unchanged.
#[test]
fn png_decodes_like_image() {
    for img in every_png_colour_type() {
        let mut theirs = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut theirs), ImageFormat::Png).unwrap();
        assert_eq!(load(&theirs).unwrap(), image::load_from_memory(&theirs).unwrap());
        assert_eq!(dimensions(&theirs).unwrap(), image_reader(&theirs).unwrap().into_dimensions().unwrap());
        assert_eq!(image::load_from_memory(&img.to_png().unwrap()).unwrap(), img);
    }
}

#[test]
fn png_limits_are_honoured() {
    let png = rgba(40, 30).to_png().unwrap();
    let mut limits = Limits::default();
    limits.max_image_width = Some(39);
    assert!(matches!(decode(&png, &limits), Err(ImageError::Limits(_))));
    let mut limits = Limits::default();
    limits.max_alloc = Some(40 * 30 * 4 - 1);
    assert!(matches!(decode(&png, &limits), Err(ImageError::Limits(_))));
    assert!(decode(&png, &Limits::default()).is_ok());
}

#[test]
fn a_png_damaged_before_its_pixels_has_no_size() {
    // A 2×1 palette PNG; then its PLTE chunk is damaged (CRC mismatch). `image` read every chunk
    // before the pixel data to report a size, so such a file had none; it still has none.
    let mut png = Vec::new();
    {
        let mut enc = rusty_png::Encoder::new(&mut png, 2, 1);
        enc.set_color(rusty_png::ColorType::Indexed);
        enc.set_depth(rusty_png::BitDepth::Eight);
        enc.set_palette(vec![255, 0, 0, 0, 0, 255]);
        enc.write_header().unwrap().write_image_data(&[0, 1]).unwrap();
    }
    assert_eq!(dimensions(&png).unwrap(), (2, 1));
    assert_eq!(color_type(&png).unwrap(), ColorType::Rgb8);
    assert_eq!(load(&png).unwrap().to_rgba8().get_pixel(1, 0).0, [0, 0, 255, 255]);
    let plte = png.windows(4).position(|w| w == b"PLTE").unwrap();
    png[plte + 4] ^= 0x40;
    assert!(dimensions(&png).is_err());
    assert!(load(&png).is_err());
}

#[test]
fn wrong_sizes_and_float_pictures_are_errors_not_panics() {
    assert!(png_bytes(4, 4, ExtendedColorType::Rgba8, &[0; 15]).is_err());
    assert!(DynamicImage::ImageRgb32F(image::Rgb32FImage::new(2, 2)).to_png().is_err());
    assert!(gif_bytes(2, 2, ExtendedColorType::Rgba8, &[0; 15]).is_err());
    assert!(webp_bytes(2, 2, ExtendedColorType::Rgb8, &[0; 11]).is_err());
    assert!(load(b"\x89PNG\r\n\x1a\n garbage").is_err());
    assert!(load(b"GIF89a garbage").is_err());
    assert!(load(b"RIFF\0\0\0\0WEBPVP8 garbage").is_err());
    assert!(load(b"not a picture").is_err());
    assert!(dimensions(b"not a picture").is_err());
    assert!(color_type(b"GIF89a").is_err());
}

/// A 4×3 GIF: frame 1 is 2×2 at (1, 1), palette red/green with index 1 transparent; frame 2
/// covers the canvas in blue.
fn two_frame_gif() -> Vec<u8> {
    let mut gif = Vec::new();
    {
        let mut enc = rusty_gif::Encoder::new(&mut gif, 4, 3, &[]).unwrap();
        let frame = rusty_gif::Frame {
            left: 1,
            top: 1,
            width: 2,
            height: 2,
            buffer: std::borrow::Cow::Borrowed(&[0, 1, 1, 0]),
            palette: Some(vec![255, 0, 0, 0, 255, 0]),
            transparent: Some(1),
            ..rusty_gif::Frame::default()
        };
        enc.write_frame(&frame).unwrap();
        let frame = rusty_gif::Frame {
            width: 4,
            height: 3,
            buffer: std::borrow::Cow::Owned(vec![0u8; 12]),
            palette: Some(vec![0, 0, 255]),
            ..rusty_gif::Frame::default()
        };
        enc.write_frame(&frame).unwrap();
    }
    gif
}

/// A GIF is its first frame placed on the canvas, as `image` decoded it: transparent black
/// around it, and transparent pixels keeping their palette colour with alpha 0.
#[test]
fn gif_first_frame_lands_on_its_canvas() {
    let gif = two_frame_gif();
    assert_eq!(dimensions(&gif).unwrap(), (4, 3));
    assert_eq!(color_type(&gif).unwrap(), ColorType::Rgba8);
    let img = load(&gif).unwrap();
    assert_eq!(img, image::load_from_memory(&gif).unwrap(), "as image decoded it");
    let img = img.into_rgba8();
    assert_eq!(img.dimensions(), (4, 3));
    assert_eq!(img.get_pixel(0, 0).0, [0, 0, 0, 0]);
    assert_eq!(img.get_pixel(1, 1).0, [255, 0, 0, 255]);
    assert_eq!(img.get_pixel(2, 1).0, [0, 255, 0, 0]);
    assert_eq!(img.get_pixel(2, 2).0, [255, 0, 0, 255]);
}

#[test]
fn gif_and_webp_round_trip() {
    let px = rgba(9, 5);
    let opaque = DynamicImage::ImageRgba8(px.clone()).to_rgb8();
    // Few colours: the GIF palette holds them exactly.
    let few = RgbaImage::from_fn(9, 5, |x, _| if x % 2 == 0 { Rgba([255, 0, 0, 255]) } else { Rgba([0, 0, 255, 255]) });
    let gif = encode(&DynamicImage::ImageRgba8(few.clone()), ImageFormat::Gif).unwrap();
    assert_eq!(load(&gif).unwrap().into_rgba8(), few);
    let webp = encode(&DynamicImage::ImageRgba8(px.clone()), ImageFormat::WebP).unwrap();
    assert_eq!(dimensions(&webp).unwrap(), (9, 5));
    assert_eq!(color_type(&webp).unwrap(), ColorType::Rgba8);
    assert_eq!(load(&webp).unwrap(), DynamicImage::ImageRgba8(px.clone()));
    assert_eq!(load(&webp).unwrap(), image::load_from_memory(&webp).unwrap(), "as image decodes it");
    let webp = encode(&DynamicImage::ImageRgb8(opaque.clone()), ImageFormat::WebP).unwrap();
    assert_eq!(color_type(&webp).unwrap(), ColorType::Rgb8);
    assert_eq!(load(&webp).unwrap(), DynamicImage::ImageRgb8(opaque));
    // 16-bit pictures are written as WebP at 8 bits, as image converted them.
    let deep = DynamicImage::ImageRgba16(DynamicImage::ImageRgba8(px.clone()).to_rgba16());
    assert_eq!(load(&encode(&deep, ImageFormat::WebP).unwrap()).unwrap(), DynamicImage::ImageRgba8(px));
}

/// Formats without a house codec still go through `image`.
#[test]
fn other_formats_go_through_image() {
    let px = DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(rgba(6, 4)).to_rgb8());
    let bmp = encode(&px, ImageFormat::Bmp).unwrap();
    assert_eq!(format(&bmp), Some(ImageFormat::Bmp));
    assert_eq!(dimensions(&bmp).unwrap(), (6, 4));
    assert_eq!(load(&bmp).unwrap().to_rgb8(), px.to_rgb8());
}

/// JPEG decodes within a few levels of `image`'s own decoder (zune-jpeg), with the same variant.
#[test]
fn jpeg_decodes_like_image_within_a_few_levels() {
    let rgb = DynamicImage::ImageRgba8(rgba(48, 32)).to_rgb8();
    for (img, color) in [
        (DynamicImage::ImageRgb8(rgb.clone()), ExtendedColorType::Rgb8),
        (DynamicImage::ImageLuma8(DynamicImage::ImageRgb8(rgb).to_luma8()), ExtendedColorType::L8),
    ] {
        let jpg = jpeg_bytes(img.width(), img.height(), color, img.as_bytes(), 90).unwrap();
        assert_eq!(format(&jpg), Some(ImageFormat::Jpeg));
        assert_eq!(dimensions(&jpg).unwrap(), (48, 32));
        let ours = load(&jpg).unwrap();
        let theirs = image::load_from_memory(&jpg).unwrap();
        assert_eq!(ours.color(), theirs.color());
        assert_eq!(color_type(&jpg).unwrap(), theirs.color());
        let worst = ours.as_bytes().iter().zip(theirs.as_bytes()).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(worst <= 3, "{worst}");
        // encode() writes it as image did: grey stays grey.
        assert_eq!(load(&encode(&img, ImageFormat::Jpeg).unwrap()).unwrap().color(), img.color());
    }
}

/// A JPEG cut short opens (only its end-of-image marker is missing here); one whose entropy-coded
/// data is damaged opens through `image` (zune-jpeg), exactly as before.
#[test]
fn damaged_jpegs_still_open() {
    let rgb = DynamicImage::ImageRgba8(rgba(64, 64)).to_rgb8();
    let jpg = jpeg_bytes(64, 64, ExtendedColorType::Rgb8, rgb.as_raw(), 90).unwrap();
    let whole = load(&jpg).unwrap();
    assert_eq!(load(&jpg[..jpg.len() - 2]).unwrap(), whole, "missing EOI");
    let mut flipped = jpg.clone();
    let at = flipped.len() / 2;
    for b in &mut flipped[at..at + 32] {
        *b = 0xFF ^ *b & 0x7F;
    }
    if let Ok(theirs) = image::load_from_memory(&flipped) {
        let ours = load(&flipped).unwrap();
        assert_eq!((ours.width(), ours.height()), (theirs.width(), theirs.height()));
    }
}

/// A 64×64 colour gradient as JPEG, with a restart marker after every MCU when `restart`.
fn gradient_jpeg(restart: bool) -> Vec<u8> {
    let rgb: Vec<u8> = (0..64u32).flat_map(|y| (0..64u32).flat_map(move |x| [(x * 4) as u8, (y * 4) as u8, ((x + y) * 2) as u8])).collect();
    let mut out = Vec::new();
    let mut enc = rusty_jpeg::encode::Encoder::new(&mut out, 90);
    if restart {
        enc.set_restart_interval(1);
    }
    enc.encode(&rgb, 64, 64, rusty_jpeg::encode::ColorType::Rgb).unwrap();
    out
}

/// Offsets of the first SOS marker and of the first byte of its entropy-coded data.
fn first_scan(j: &[u8]) -> (usize, usize) {
    let sos = j.windows(2).position(|w| w == [0xFF, 0xDA]).unwrap();
    (sos, sos + 2 + usize::from(u16::from_be_bytes([j[sos + 2], j[sos + 3]])))
}

/// rusty_jpeg 0.4.14 on its own (it recovers by default): its pixels and what it repaired.
fn rusty_alone(data: &[u8]) -> (Vec<u8>, Vec<rusty_jpeg::decode::Warning>) {
    let mut dec = rusty_jpeg::decode::Decoder::new(data);
    let px = dec.decode().expect("rusty_jpeg recovers it");
    (px, dec.warnings().to_vec())
}

/// rusty_jpeg 0.4.7 refused entropy-coded data with a bad Huffman code, which zune-jpeg (`image`)
/// conceals: such a file still opens, through `image`, as zune-jpeg draws it, though rusty_jpeg
/// 0.4.9 and later recover it themselves. A size limit is not bypassed by that fallback.
#[test]
fn a_jpeg_with_a_bad_huffman_code_opens_through_image_as_with_0_4_7() {
    use rusty_jpeg::decode::{Decoder, Warning};
    let whole = gradient_jpeg(false);
    let (_, data) = first_scan(&whole);
    let damaged = (data + 4..whole.len() - 2)
        .map(|i| {
            let mut d = whole.clone();
            d[i] ^= 0x10;
            d
        })
        .find(|d| {
            let mut dec = Decoder::new(&d[..]);
            let bad_code = dec.decode().is_ok() && dec.warnings().contains(&Warning::BadHuffmanCode);
            bad_code && image::load_from_memory_with_format(d, ImageFormat::Jpeg).is_ok()
        })
        .expect("a copy with a bad Huffman code that zune-jpeg reads");
    let mut dec = Decoder::new(&damaged[..]);
    dec.decode().unwrap();
    assert!(damaged_jpeg(&jpeg_damage(&dec).unwrap_err()));
    let img = load(&damaged).unwrap();
    assert_eq!((img.width(), img.height()), (64, 64));
    // zune-jpeg's picture, not rusty_jpeg's repair of it.
    assert_eq!(img, image::load_from_memory_with_format(&damaged, ImageFormat::Jpeg).unwrap());
    let mut limits = Limits::default();
    limits.max_image_height = Some(63);
    assert!(decode(&damaged, &limits).is_err());
}

/// What rusty_jpeg 0.4.7 read past (a file cut short, through the end-of-image retry; stray bytes
/// between segments, silently) stays with rusty_jpeg: not refused, not sent to zune-jpeg.
#[test]
fn a_jpeg_cut_short_or_with_stray_bytes_stays_with_rusty_jpeg_as_with_0_4_7() {
    use rusty_jpeg::decode::Warning;
    let whole = gradient_jpeg(false);
    let image = load(&whole).unwrap();
    // Only the end-of-image marker missing: the same picture.
    let no_eoi = &whole[..whole.len() - 2];
    assert!(rusty_alone(no_eoi).1.contains(&Warning::Truncated));
    assert_eq!(load(no_eoi).unwrap(), image);
    // Cut in the middle of the scan: opens at full size, as rusty_jpeg decodes it.
    let (sos, data) = first_scan(&whole);
    let cut = &whole[..data + (whole.len() - data) / 2];
    let (px, warnings) = rusty_alone(cut);
    assert!(warnings.contains(&Warning::Truncated));
    let picture = load(cut).unwrap();
    assert_eq!((picture.width(), picture.height()), (64, 64));
    assert_eq!(picture.as_bytes(), &px[..]);
    // Bytes between two segments: skipped, the same picture.
    let stray = [&whole[..sos], &[0x5A; 16][..], &whole[sos..]].concat();
    assert!(rusty_alone(&stray).1.contains(&Warning::ExtraneousBytes));
    assert_eq!(load(&stray).unwrap(), image);
}

/// Restart markers out of step: rusty_jpeg 0.4.14 resynchronises, 0.4.7 refused the picture, and
/// so does VectorCraft still (only a bad Huffman code goes to zune-jpeg).
#[test]
fn a_jpeg_with_restart_markers_out_of_step_is_refused_as_with_0_4_7() {
    let mut swapped = gradient_jpeg(true);
    let (_, data) = first_scan(&swapped);
    let rst: Vec<usize> = (data..swapped.len() - 1).filter(|&i| swapped[i] == 0xFF && (0xD0..=0xD7).contains(&swapped[i + 1])).take(2).collect();
    assert_eq!(rst.len(), 2);
    swapped.swap(rst[0] + 1, rst[1] + 1);
    assert!(rusty_alone(&swapped).1.contains(&rusty_jpeg::decode::Warning::RestartMarkerMismatch));
    assert!(load(&swapped).is_err());
}

/// A 12-bit DCT frame stays refused, with no size, colour type or component count (rusty_jpeg
/// 0.4.14 decodes such a file with two bytes a sample, which the 8-bit pictures here would
/// misread), as with 0.4.7.
#[test]
fn a_twelve_bit_jpeg_is_refused_as_with_0_4_7() {
    // The gradient's frame header as extended sequential (SOF1) at 12 bits a sample.
    let mut twelve = gradient_jpeg(false);
    let sof = twelve.windows(2).position(|w| w == [0xFF, 0xC0]).unwrap();
    twelve[sof + 1] = 0xC1;
    twelve[sof + 4] = 12;
    let mut dec = rusty_jpeg::decode::Decoder::new(&twelve[..]);
    if dec.read_info().is_ok() {
        assert_eq!(dec.frame_header().map(|f| f.precision), Some(12));
        assert!(jpeg_takes(&dec).is_err());
    }
    assert!(dimensions(&twelve).is_err());
    assert!(color_type(&twelve).is_err());
    assert!(load(&twelve).is_err());
    assert_eq!(jpeg_components(&twelve), None);
}

/// A four-channel JPEG whose data has a bad Huffman code gives no inks (0.4.7 refused it there
/// too); an intact one and one only missing its end-of-image marker give the same inks.
#[test]
fn a_damaged_cmyk_jpeg_gives_no_inks_as_with_0_4_7() {
    use rusty_jpeg::decode::{Decoder, Warning};
    let cmyk: Vec<u8> = (0..48u32).flat_map(|y| (0..64u32).flat_map(move |x| [(x * 4) as u8, (y * 5) as u8, ((x ^ y) * 3) as u8, 40])).collect();
    let mut whole = Vec::new();
    rusty_jpeg::encode::Encoder::new(&mut whole, 85).encode(&cmyk, 64, 48, rusty_jpeg::encode::ColorType::Cmyk).unwrap();
    let inks = jpeg_inks(&whole, u64::MAX).expect("an intact CMYK JPEG gives inks");
    assert_eq!((inks.0, inks.1), (64, 48));
    assert_eq!(jpeg_inks(&whole[..whole.len() - 2], u64::MAX), Some(inks), "missing EOI");
    let (sos, _) = first_scan(&whole);
    let damaged = (sos + 20..whole.len() - 2)
        .map(|i| {
            let mut d = whole.clone();
            d[i] ^= 0x10;
            d
        })
        .find(|d| {
            let mut dec = Decoder::new(&d[..]);
            dec.decode().is_ok() && dec.warnings().contains(&Warning::BadHuffmanCode)
        })
        .unwrap();
    assert_eq!(jpeg_inks(&damaged, u64::MAX), None);
}

/// CMYK inks come back as written (Adobe's inverted storage undone), and a CMYK JPEG decodes to
/// RGB like image's.
#[test]
fn cmyk_jpeg_inks_round_trip() {
    let flat = [10u8, 40, 100, 20];
    let px: Vec<u8> = (0..16 * 16).flat_map(|_| flat).collect();
    let mut jpg = Vec::new();
    rusty_jpeg::encode::Encoder::new(&mut jpg, 100).encode(&px, 16, 16, rusty_jpeg::encode::ColorType::Cmyk).unwrap();
    assert_eq!(jpeg_components(&jpg), Some(4));
    let (w, h, inks) = jpeg_inks(&jpg, u64::MAX).unwrap();
    assert_eq!((w, h), (16, 16));
    assert!(inks.as_chunks::<4>().0.iter().all(|p| p.iter().zip(flat).all(|(a, b)| a.abs_diff(b) <= 2)));
    assert_eq!(jpeg_inks(&jpg, 16 * 16 * 4 - 1), None, "over the limit");
    let ours = load(&jpg).unwrap();
    let theirs = image::load_from_memory(&jpg).unwrap();
    assert_eq!(ours.color(), theirs.color());
    assert!(ours.as_bytes().iter().zip(theirs.as_bytes()).all(|(a, b)| a.abs_diff(*b) <= 3));
    let rgb = jpeg_bytes(2, 2, ExtendedColorType::Rgb8, &[0; 12], 90).unwrap();
    assert_eq!(jpeg_components(&rgb), Some(3));
    assert_eq!(jpeg_inks(&rgb, u64::MAX), None);
}
