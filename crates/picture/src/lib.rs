//! Raster pictures read and written with the Remade With Rust codecs: PNG with `rusty_png`, JPEG
//! with `rusty_jpeg`, GIF with `rusty_gif` and WebP with `rusty_webp`. Every size read, decode and
//! PNG, JPEG, GIF or WebP write in VectorCraft's own code comes through here.
//!
//! `image` stays as the pixel container (`DynamicImage`, `ImageBuffer`) and for the formats no
//! house codec covers yet (TIFF, BMP, TGA). Decoding returns what `image` 0.25's own decoders
//! returned (the same `DynamicImage` variant: 16-bit PNGs stay 16-bit, a WebP without alpha is
//! RGB, a GIF is its first frame on the full canvas, a JPEG is grey or RGB), honours the same
//! `image::Limits` and reports failures as the same kind of `image::ImageError`, so everything
//! downstream is unchanged. PNG is written with the settings `image` used (fast deflate, adaptive
//! filter), JPEG at 4:4:4 as `image`'s encoder wrote it.
//!
//! JPEG pixels differ from `image`'s (zune-jpeg) by a few levels: the two decoders round the IDCT
//! and the chroma upsampling differently. A JPEG with a bad Huffman code in its entropy-coded data,
//! which rusty_jpeg 0.4.7 refused and zune-jpeg conceals, still goes to `image` (and so does one
//! cut short that rusty_jpeg can't finish either), so it opens as it did before: rusty_jpeg 0.4.9
//! and later recover such a file themselves and say what they repaired, and `jpeg_damage` sends it
//! on. Other damage 0.4.7 refused (restart markers out of step, a bad arithmetic code, a component
//! with no scan) is still refused.

use std::io::Cursor;

use image::error::{
    DecodingError, EncodingError, ImageFormatHint, LimitError, LimitErrorKind, ParameterError, ParameterErrorKind, UnsupportedError,
    UnsupportedErrorKind,
};
use image::{
    ColorType, DynamicImage, EncodableLayout, ExtendedColorType, ImageBuffer, ImageError, ImageFormat, ImageResult, Limits, Luma, LumaA, Pixel,
    PixelWithColorType, Rgb, Rgba,
};

fn decoding(format: ImageFormat, e: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> ImageError {
    ImageError::Decoding(DecodingError::new(ImageFormatHint::Exact(format), e))
}

fn encoding(format: ImageFormat, e: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> ImageError {
    ImageError::Encoding(EncodingError::new(ImageFormatHint::Exact(format), e))
}

fn limit(kind: LimitErrorKind) -> ImageError {
    ImageError::Limits(LimitError::from_kind(kind))
}

fn unknown_format() -> ImageError {
    ImageError::Unsupported(UnsupportedError::from_format_and_kind(ImageFormatHint::Unknown, UnsupportedErrorKind::Format(ImageFormatHint::Unknown)))
}

fn bad_size() -> ImageError {
    ImageError::Parameter(ParameterError::from_kind(ParameterErrorKind::DimensionMismatch))
}

fn unsupported_color(format: ImageFormat, color: ExtendedColorType) -> ImageError {
    ImageError::Unsupported(UnsupportedError::from_format_and_kind(ImageFormatHint::Exact(format), UnsupportedErrorKind::Color(color)))
}

/// The format of encoded picture `data`, from its first bytes (`image::guess_format`).
pub fn format(data: &[u8]) -> Option<ImageFormat> {
    image::guess_format(data).ok()
}

/// A reader over `data` whose format is guessed from its first bytes, as
/// `image::ImageReader::new(..).with_guessed_format()` made one: for the formats `image` reads.
fn image_reader(data: &[u8]) -> ImageResult<image::ImageReader<Cursor<&[u8]>>> {
    Ok(image::ImageReader::new(Cursor::new(data)).with_guessed_format()?)
}

/// Width and height from the picture's header, without decoding its pixels: the replacement for
/// `ImageReader::new(..).with_guessed_format()?.into_dimensions()`.
pub fn dimensions(data: &[u8]) -> ImageResult<(u32, u32)> {
    match format(data) {
        Some(ImageFormat::Png) => {
            let reader = png_reader(data, &Limits::default())?;
            Ok((reader.info().width, reader.info().height))
        }
        Some(ImageFormat::Gif) => {
            let dec = rusty_gif::DecodeOptions::new().read_info(Cursor::new(data)).map_err(|e| decoding(ImageFormat::Gif, e))?;
            Ok((u32::from(dec.width()), u32::from(dec.height())))
        }
        Some(ImageFormat::WebP) => Ok(rusty_webp::WebPDecoder::new(Cursor::new(data)).map_err(|e| decoding(ImageFormat::WebP, e))?.dimensions()),
        Some(ImageFormat::Jpeg) => jpeg_info(data).map(|i| (u32::from(i.width), u32::from(i.height))),
        _ => image_reader(data)?.into_dimensions(),
    }
}

/// A PNG reader past the chunks before the pixel data (palette, transparency, ICC and the rest),
/// as `image` read it: samples below 8 bits expanded to 8, palette to RGB(A), transparency to
/// alpha, 16-bit samples kept.
fn png_reader<'a>(data: &'a [u8], limits: &Limits) -> ImageResult<rusty_png::Reader<Cursor<&'a [u8]>>> {
    let max_bytes = usize::try_from(limits.max_alloc.unwrap_or(u64::MAX)).unwrap_or(usize::MAX);
    let mut dec = rusty_png::Decoder::new_with_limits(Cursor::new(data), rusty_png::Limits { bytes: max_bytes });
    dec.set_transformations(rusty_png::Transformations::EXPAND);
    dec.read_info().map_err(png_error)
}

fn png_error(e: rusty_png::DecodingError) -> ImageError {
    match e {
        rusty_png::DecodingError::IoError(e) => ImageError::IoError(e),
        rusty_png::DecodingError::LimitsExceeded => limit(LimitErrorKind::InsufficientMemory),
        e => decoding(ImageFormat::Png, e),
    }
}

/// The colour type `image` 0.25's decoder reported for the picture (before any conversion).
pub fn color_type(data: &[u8]) -> ImageResult<ColorType> {
    use rusty_png::BitDepth;
    match format(data) {
        Some(ImageFormat::Png) => {
            let reader = png_reader(data, &Limits::default())?;
            let (color, depth) = reader.output_color_type();
            let sixteen = depth == BitDepth::Sixteen;
            Ok(match color {
                rusty_png::ColorType::Grayscale if sixteen => ColorType::L16,
                rusty_png::ColorType::Grayscale => ColorType::L8,
                rusty_png::ColorType::GrayscaleAlpha if sixteen => ColorType::La16,
                rusty_png::ColorType::GrayscaleAlpha => ColorType::La8,
                rusty_png::ColorType::Rgb if sixteen => ColorType::Rgb16,
                rusty_png::ColorType::Rgb => ColorType::Rgb8,
                rusty_png::ColorType::Rgba if sixteen => ColorType::Rgba16,
                rusty_png::ColorType::Rgba => ColorType::Rgba8,
                rusty_png::ColorType::Indexed => return Err(decoding(ImageFormat::Png, "palette left after expansion")),
            })
        }
        Some(ImageFormat::Gif) => {
            rusty_gif::DecodeOptions::new().read_info(Cursor::new(data)).map_err(|e| decoding(ImageFormat::Gif, e))?;
            Ok(ColorType::Rgba8)
        }
        Some(ImageFormat::WebP) => {
            let d = rusty_webp::WebPDecoder::new(Cursor::new(data)).map_err(|e| decoding(ImageFormat::WebP, e))?;
            Ok(if d.has_alpha() { ColorType::Rgba8 } else { ColorType::Rgb8 })
        }
        // Grey stays grey; YCbCr, RGB, CMYK and YCCK decode to RGB.
        Some(ImageFormat::Jpeg) => Ok(match jpeg_info(data)?.pixel_format {
            rusty_jpeg::decode::PixelFormat::L8 => ColorType::L8,
            rusty_jpeg::decode::PixelFormat::L16 => ColorType::L16,
            rusty_jpeg::decode::PixelFormat::RGB24 | rusty_jpeg::decode::PixelFormat::CMYK32 => ColorType::Rgb8,
        }),
        _ => {
            use image::ImageDecoder;
            Ok(image_reader(data)?.into_decoder()?.color_type())
        }
    }
}

/// The colour type `ImageDecoder::original_color_type` reported for the picture. `image`'s PNG,
/// GIF and WebP decoders report the decoded type there, as [`color_type`] does.
pub fn original_color_type(data: &[u8]) -> ImageResult<ExtendedColorType> {
    match format(data) {
        Some(ImageFormat::Png | ImageFormat::Gif | ImageFormat::WebP | ImageFormat::Jpeg) => color_type(data).map(Into::into),
        _ => {
            use image::ImageDecoder;
            Ok(image_reader(data)?.into_decoder()?.original_color_type())
        }
    }
}
/// The ICC profile a PNG carries (its `iCCP` chunk, inflated), as `image`'s PNG decoder gave it
/// from `icc_profile`. `None` for other formats, a PNG without one, or one that can't be read.
pub fn png_icc_profile(data: &[u8]) -> Option<Vec<u8>> {
    let reader = png_reader(data, &Limits::default()).ok()?;
    reader.info().icc_profile.as_deref().map(<[u8]>::to_vec)
}

/// The orientation the picture's EXIF data gives, as `ImageDecoder::orientation` read it: from a
/// PNG's `eXIf` chunk and a WebP's `EXIF` chunk here, from other formats through `image` (its JPEG
/// decoder is compiled in). `None` when there is none or the data can't be read.
pub fn orientation(data: &[u8]) -> Option<image::metadata::Orientation> {
    use image::metadata::Orientation;
    match format(data) {
        Some(ImageFormat::Png) => {
            let reader = png_reader(data, &Limits::default()).ok()?;
            Orientation::from_exif_chunk(reader.info().exif_metadata.as_deref()?)
        }
        Some(ImageFormat::WebP) => {
            let mut d = rusty_webp::WebPDecoder::new(Cursor::new(data)).ok()?;
            Orientation::from_exif_chunk(&d.exif_metadata().ok()??)
        }
        Some(ImageFormat::Gif) => None,
        _ => {
            use image::ImageDecoder;
            image_reader(data).ok()?.into_decoder().ok()?.orientation().ok()
        }
    }
}

/// Decodes a picture of any format `image` reads, guessed from its first bytes, within `limits`
/// (width, height and allocation caps, as `image::ImageReader::limits` applied them).
pub fn decode(data: &[u8], limits: &Limits) -> ImageResult<DynamicImage> {
    match format(data) {
        Some(f) => decode_as(data, f, limits),
        None => Err(unknown_format()),
    }
}

/// [`decode`] with `image`'s default limits: the replacement for `image::load_from_memory`.
pub fn load(data: &[u8]) -> ImageResult<DynamicImage> {
    decode(data, &Limits::default())
}

/// Decodes `data` as a picture of `format` within `limits`: the replacement for
/// `image::ImageReader::with_format` and `image::load_from_memory_with_format`.
pub fn decode_as(data: &[u8], format: ImageFormat, limits: &Limits) -> ImageResult<DynamicImage> {
    match format {
        ImageFormat::Png => decode_png(data, limits),
        ImageFormat::Gif => decode_gif(data, limits),
        ImageFormat::WebP => decode_webp(data, limits),
        ImageFormat::Jpeg => decode_jpeg(data, limits),
        f => {
            let mut reader = image::ImageReader::with_format(Cursor::new(data), f);
            reader.limits(limits.clone());
            reader.decode()
        }
    }
}

/// [`decode_as`] with `image`'s default limits.
pub fn load_as(data: &[u8], format: ImageFormat) -> ImageResult<DynamicImage> {
    decode_as(data, format, &Limits::default())
}

fn check_limits(limits: &Limits, width: u32, height: u32, bytes: u64) -> ImageResult<()> {
    limits.check_dimensions(width, height)?;
    if limits.max_alloc.is_some_and(|m| bytes > m) {
        return Err(limit(LimitErrorKind::InsufficientMemory));
    }
    Ok(())
}

fn buffer<P: Pixel>(width: u32, height: u32, data: Vec<P::Subpixel>) -> ImageResult<ImageBuffer<P, Vec<P::Subpixel>>> {
    ImageBuffer::from_raw(width, height, data).ok_or_else(bad_size)
}

/// A PNG (only) within `limits`, as `image` decoded it.
fn decode_png(data: &[u8], limits: &Limits) -> ImageResult<DynamicImage> {
    use rusty_png::{BitDepth, ColorType};
    let mut reader = png_reader(data, limits)?;
    let (color, depth) = reader.output_color_type();
    let (width, height) = (reader.info().width, reader.info().height);
    check_limits(limits, width, height, reader.output_buffer_size() as u64)?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let out = reader.next_frame(&mut buf).map_err(png_error)?;
    buf.truncate(out.buffer_size());
    Ok(match (color, depth) {
        (ColorType::Grayscale, BitDepth::Eight) => DynamicImage::ImageLuma8(buffer::<Luma<u8>>(width, height, buf)?),
        (ColorType::GrayscaleAlpha, BitDepth::Eight) => DynamicImage::ImageLumaA8(buffer::<LumaA<u8>>(width, height, buf)?),
        (ColorType::Rgb, BitDepth::Eight) => DynamicImage::ImageRgb8(buffer::<Rgb<u8>>(width, height, buf)?),
        (ColorType::Rgba, BitDepth::Eight) => DynamicImage::ImageRgba8(buffer::<Rgba<u8>>(width, height, buf)?),
        (color, BitDepth::Sixteen) => {
            // PNG samples are big-endian; image keeps them as native u16.
            let samples: Vec<u16> = buf.as_chunks::<2>().0.iter().map(|&c| u16::from_be_bytes(c)).collect();
            match color {
                ColorType::Grayscale => DynamicImage::ImageLuma16(buffer::<Luma<u16>>(width, height, samples)?),
                ColorType::GrayscaleAlpha => DynamicImage::ImageLumaA16(buffer::<LumaA<u16>>(width, height, samples)?),
                ColorType::Rgb => DynamicImage::ImageRgb16(buffer::<Rgb<u16>>(width, height, samples)?),
                ColorType::Rgba => DynamicImage::ImageRgba16(buffer::<Rgba<u16>>(width, height, samples)?),
                other => return Err(decoding(ImageFormat::Png, format!("unsupported colour type {other:?}"))),
            }
        }
        (other, depth) => return Err(decoding(ImageFormat::Png, format!("unsupported colour type {other:?} at {depth:?}"))),
    })
}

/// The first frame of a GIF on its full canvas as RGBA (what `image`'s GIF decoder returned):
/// the frame at its offset, transparent black around it, transparent pixels keeping their
/// palette colour with alpha 0.
fn decode_gif(data: &[u8], limits: &Limits) -> ImageResult<DynamicImage> {
    let gif = |e: rusty_gif::DecodingError| decoding(ImageFormat::Gif, e);
    let mut opts = rusty_gif::DecodeOptions::new();
    opts.set_color_output(rusty_gif::ColorOutput::RGBA);
    let mut dec = opts.read_info(Cursor::new(data)).map_err(gif)?;
    let (width, height) = (u32::from(dec.width()), u32::from(dec.height()));
    check_limits(limits, width, height, u64::from(width) * u64::from(height) * 4)?;
    let (cw, ch) = (width as usize, height as usize);
    let mut canvas = vec![0u8; cw * ch * 4];
    let frame = dec.read_next_frame().map_err(gif)?.ok_or_else(|| decoding(ImageFormat::Gif, "GIF without a frame"))?;
    let (fl, ft, fw) = (usize::from(frame.left), usize::from(frame.top), usize::from(frame.width));
    if fw > 0 {
        for (y, row) in frame.buffer.chunks_exact(fw * 4).enumerate() {
            let cy = ft + y;
            if cy >= ch {
                break;
            }
            let n = fw.min(cw.saturating_sub(fl));
            let at = (cy * cw + fl) * 4;
            if let (Some(dst), Some(src)) = (canvas.get_mut(at..at + n * 4), row.get(..n * 4)) {
                dst.copy_from_slice(src);
            }
        }
    }
    Ok(DynamicImage::ImageRgba8(buffer::<Rgba<u8>>(width, height, canvas)?))
}

/// A WebP (still, or an animation's first frame): RGBA with alpha, RGB without.
fn decode_webp(data: &[u8], limits: &Limits) -> ImageResult<DynamicImage> {
    let webp = |e: rusty_webp::DecodingError| decoding(ImageFormat::WebP, e);
    let mut dec = rusty_webp::WebPDecoder::new(Cursor::new(data)).map_err(webp)?;
    let (width, height) = dec.dimensions();
    let alpha = dec.has_alpha();
    let len = dec.output_buffer_size().ok_or_else(|| limit(LimitErrorKind::InsufficientMemory))?;
    check_limits(limits, width, height, len as u64)?;
    let mut buf = vec![0u8; len];
    dec.read_image(&mut buf).map_err(webp)?;
    Ok(if alpha {
        DynamicImage::ImageRgba8(buffer::<Rgba<u8>>(width, height, buf)?)
    } else {
        DynamicImage::ImageRgb8(buffer::<Rgb<u8>>(width, height, buf)?)
    })
}

/// Whether rusty_jpeg gave up on damaged data that zune-jpeg (`image`) conceals: a bad Huffman
/// code in the entropy-coded data (as [`jpeg_damage`] reports it), or data that ends before the
/// picture does.
fn damaged_jpeg(e: &rusty_jpeg::decode::Error) -> bool {
    match e {
        rusty_jpeg::decode::Error::UnexpectedEof => true,
        rusty_jpeg::decode::Error::Format(m) => m == "failed to decode huffman code",
        _ => false,
    }
}

/// The header of a JPEG decoded here, once `read_info` has succeeded: the layouts rusty_jpeg 0.4.7
/// decoded, plus arithmetic coding at 8 bits (zune-jpeg refuses it, so such a file couldn't open
/// before). Samples wider than 8 bits stay where 0.4.7 left them: lossless grey is read (`L16`,
/// as before); 12-bit DCT, wide lossless colour and two-component lossless are refused, as before.
/// rusty_jpeg 0.4.14 decodes those, but with two bytes a sample, which the 8-bit buffers here
/// would misread.
fn jpeg_takes(dec: &rusty_jpeg::decode::Decoder<&[u8]>) -> Result<rusty_jpeg::decode::ImageInfo, rusty_jpeg::decode::Error> {
    use rusty_jpeg::decode::{CodingProcess, Error, UnsupportedFeature};
    let frame = dec.frame_header().ok_or_else(|| Error::Format("JPEG without a frame".into()))?;
    if frame.precision > 8 && (frame.coding_process != CodingProcess::Lossless || frame.components != 1) {
        return Err(Error::Unsupported(UnsupportedFeature::SamplePrecision(frame.precision)));
    }
    dec.info().ok_or(Error::Unsupported(UnsupportedFeature::ComponentCount(frame.components)))
}

/// Whether a repair rusty_jpeg 0.4.9 and later make is one 0.4.7 made too: a file cut short (0.4.7
/// read it with the end-of-image retry in [`jpeg_pixels`]), a scan that ends early, stray bytes
/// between segments.
fn jpeg_repair_kept(w: &rusty_jpeg::decode::Warning) -> bool {
    use rusty_jpeg::decode::Warning;
    matches!(w, Warning::Truncated | Warning::SegmentEndedEarly | Warning::ExtraneousBytes)
}

/// rusty_jpeg 0.4.9 and later recover every damaged stream, as libjpeg-turbo does, and list what
/// they repaired. A picture keeps what it had with 0.4.7: the repairs of [`jpeg_repair_kept`] stay
/// with rusty_jpeg; a bad Huffman code is the error 0.4.7 stopped at, which [`damaged_jpeg`] sends
/// to `image` (zune-jpeg); anything else (a bad arithmetic code, restart markers out of step, a
/// component with no scan at all) refuses the picture, as 0.4.7 refused those.
fn jpeg_damage(dec: &rusty_jpeg::decode::Decoder<&[u8]>) -> Result<(), rusty_jpeg::decode::Error> {
    use rusty_jpeg::decode::{Error, Warning};
    let warnings = dec.warnings();
    if warnings.contains(&Warning::BadHuffmanCode) {
        // rusty_jpeg's own words for it in strict mode, and 0.4.7's.
        return Err(Error::Format("failed to decode huffman code".into()));
    }
    match warnings.iter().find(|w| !jpeg_repair_kept(w)) {
        Some(w) => Err(Error::Format(format!("damaged JPEG: {w}"))),
        None => Ok(()),
    }
}

fn jpeg_error(e: rusty_jpeg::decode::Error) -> ImageError {
    match e {
        rusty_jpeg::decode::Error::Io(e) => ImageError::IoError(e),
        e => decoding(ImageFormat::Jpeg, e),
    }
}

/// A JPEG's header: (width, height, pixel format), without decoding the pixels. Only the layouts
/// [`jpeg_takes`] decodes have one.
fn jpeg_info(data: &[u8]) -> ImageResult<rusty_jpeg::decode::ImageInfo> {
    let mut dec = rusty_jpeg::decode::Decoder::new(data);
    dec.read_info().map_err(jpeg_error)?;
    jpeg_takes(&dec).map_err(jpeg_error)
}

/// `data` decoded by rusty_jpeg with `transform`, retried with an end-of-image marker added when
/// it is cut short (often only that marker is missing), as zune-jpeg read such files.
fn jpeg_pixels(
    data: &[u8],
    limits: &Limits,
    transform: Option<rusty_jpeg::decode::ColorTransform>,
) -> Result<(Vec<u8>, rusty_jpeg::decode::ImageInfo), rusty_jpeg::decode::Error> {
    use rusty_jpeg::decode::{Decoder, Error, PixelFormat};
    let run = |bytes: &[u8]| -> Result<(Vec<u8>, rusty_jpeg::decode::ImageInfo), Error> {
        // Not strict: damage is decoded, then judged by `jpeg_damage`.
        let mut dec = Decoder::new(bytes);
        dec.read_info()?;
        let info = jpeg_takes(&dec)?;
        let per = match info.pixel_format {
            PixelFormat::L8 => 1,
            PixelFormat::L16 => 2,
            PixelFormat::RGB24 => 3,
            PixelFormat::CMYK32 => 4,
        };
        let bytes = u64::from(info.width) * u64::from(info.height) * per;
        if limits.check_dimensions(u32::from(info.width), u32::from(info.height)).is_err() || limits.max_alloc.is_some_and(|m| bytes > m) {
            return Err(Error::Format("JPEG over the decoding limits".into()));
        }
        if let Some(max) = limits.max_alloc {
            dec.set_max_decoding_buffer_size(usize::try_from(max).unwrap_or(usize::MAX));
        }
        if let Some(t) = transform {
            dec.set_color_transform(t);
        }
        let pixels = dec.decode()?;
        jpeg_damage(&dec)?;
        let info = dec.info().ok_or_else(|| Error::Format("JPEG without a frame".into()))?;
        Ok((pixels, info))
    };
    match run(data) {
        Err(Error::UnexpectedEof) => {
            let mut padded = Vec::with_capacity(data.len() + 2);
            padded.extend_from_slice(data);
            padded.extend_from_slice(&[0xFF, 0xD9]);
            run(&padded)
        }
        other => other,
    }
}

/// A JPEG as `image` 0.25 returned it: grey stays grey, colour (YCbCr, RGB, CMYK, YCCK) is RGB.
/// Like `image`, a file cut short still opens. A file with a bad Huffman code goes to `image`
/// (zune-jpeg), which conceals the damage, as it did before (see [`jpeg_damage`]); any other error
/// is the picture's.
fn decode_jpeg(data: &[u8], limits: &Limits) -> ImageResult<DynamicImage> {
    use rusty_jpeg::decode::PixelFormat;
    let info = jpeg_info(data)?;
    check_limits(limits, u32::from(info.width), u32::from(info.height), 0)?;
    let (pixels, info) = match jpeg_pixels(data, limits, None) {
        Ok(d) => d,
        Err(e) if damaged_jpeg(&e) => {
            let mut reader = image::ImageReader::with_format(Cursor::new(data), ImageFormat::Jpeg);
            reader.limits(limits.clone());
            return reader.decode();
        }
        Err(rusty_jpeg::decode::Error::Format(m)) if m == "JPEG over the decoding limits" => return Err(limit(LimitErrorKind::InsufficientMemory)),
        Err(e) => return Err(jpeg_error(e)),
    };
    let (width, height) = (u32::from(info.width), u32::from(info.height));
    Ok(match info.pixel_format {
        PixelFormat::L8 => DynamicImage::ImageLuma8(buffer::<Luma<u8>>(width, height, pixels)?),
        PixelFormat::L16 => {
            let samples: Vec<u16> = pixels.as_chunks::<2>().0.iter().map(|&c| u16::from_ne_bytes(c)).collect();
            DynamicImage::ImageLuma16(buffer::<Luma<u16>>(width, height, samples)?)
        }
        PixelFormat::RGB24 => DynamicImage::ImageRgb8(buffer::<Rgb<u8>>(width, height, pixels)?),
        PixelFormat::CMYK32 => {
            // Ink amounts (0 = no ink), converted to RGB without a profile as zune-jpeg did.
            let rgb = pixels
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|&[c, m, y, k]| {
                    let k = 255 - u32::from(k);
                    let f = |ink: u8| ((255 - u32::from(ink)) * k / 255) as u8;
                    [f(c), f(m), f(y)]
                })
                .collect();
            DynamicImage::ImageRgb8(buffer::<Rgb<u8>>(width, height, rgb)?)
        }
    })
}

/// The number of colour components of JPEG `data` (its frame header); `None` when it isn't a
/// JPEG whose header reads.
pub fn jpeg_components(data: &[u8]) -> Option<usize> {
    if !data.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    Some(match jpeg_info(data).ok()?.pixel_format {
        rusty_jpeg::decode::PixelFormat::L8 | rusty_jpeg::decode::PixelFormat::L16 => 1,
        rusty_jpeg::decode::PixelFormat::RGB24 => 3,
        rusty_jpeg::decode::PixelFormat::CMYK32 => 4,
    })
}

/// The identifier an APP14 colour-transform segment starts with (defined by the JPEG format).
const APP14_ID: &[u8] = b"Adobe"; // brand-ok

/// The colour transform of an APP14 segment before the image data, if there is one.
fn adobe_transform(bytes: &[u8]) -> Option<u8> {
    let mut i = 2;
    while let Some(&[0xFF, marker, hi, lo]) = bytes.get(i..i + 4).and_then(|s| <&[u8; 4]>::try_from(s).ok()) {
        // Start of scan or end of image: no more header segments.
        if marker == 0xDA || marker == 0xD9 {
            return None;
        }
        // Segment: length (2), "Adobe" (5), version (2), flags0 (2), flags1 (2), transform (1).
        if marker == 0xEE && bytes.get(i + 4..i + 9) == Some(APP14_ID) {
            return Some(bytes.get(i + 15).copied().unwrap_or(0));
        }
        i += 2 + usize::from(u16::from_be_bytes([hi, lo]));
    }
    None
}

/// A four-component JPEG's samples inverted (255 − the stored value: the ink amounts of Adobe's
/// inverted CMYK), with YCCK (Adobe transform 2) converted to CMYK first, as JPEG readers do:
/// (width, height, C M Y K bytes per pixel). A file cut short gives what was decoded. `None` for
/// other JPEGs, ones over `max_bytes` of samples and ones that don't decode.
pub fn jpeg_inks(data: &[u8], max_bytes: u64) -> Option<(u32, u32, Vec<u8>)> {
    let info = jpeg_info(data).ok()?;
    if info.pixel_format != rusty_jpeg::decode::PixelFormat::CMYK32 {
        return None;
    }
    let (w, h) = (u32::from(info.width), u32::from(info.height));
    let mut limits = Limits::default();
    limits.max_alloc = Some(max_bytes);
    // rusty_jpeg reads four components as YCCK under Adobe's transform 2 and as CMYK otherwise;
    // transform 1 is CMYK too, as zune-jpeg read it.
    let transform = (adobe_transform(data) == Some(1)).then_some(rusty_jpeg::decode::ColorTransform::CMYK);
    let (px, info) = jpeg_pixels(data, &limits, transform).ok()?;
    (info.pixel_format == rusty_jpeg::decode::PixelFormat::CMYK32 && px.len() as u64 == u64::from(w) * u64::from(h) * 4).then_some((w, h, px))
}

/// Writes 8-bit grey or RGB `pixels` as a baseline JPEG at `quality` (1-100), as `image` 0.25's
/// encoder wrote them: chroma at full resolution (4:4:4), a 1:1 JFIF density.
pub fn jpeg_bytes(width: u32, height: u32, color: ExtendedColorType, pixels: &[u8], quality: u8) -> ImageResult<Vec<u8>> {
    let ct = match color {
        ExtendedColorType::L8 => rusty_jpeg::encode::ColorType::Luma,
        ExtendedColorType::Rgb8 => rusty_jpeg::encode::ColorType::Rgb,
        other => return Err(unsupported_color(ImageFormat::Jpeg, other)),
    };
    let (Ok(w), Ok(h)) = (u16::try_from(width), u16::try_from(height)) else {
        return Err(limit(LimitErrorKind::DimensionError));
    };
    let expected = u64::from(width) * u64::from(height) * u64::from(color.bits_per_pixel()) / 8;
    if pixels.len() as u64 != expected {
        return Err(bad_size());
    }
    let mut out = Vec::new();
    let mut enc = rusty_jpeg::encode::Encoder::new(&mut out, quality.clamp(1, 100));
    enc.set_sampling_factor(rusty_jpeg::encode::SamplingFactor::R_4_4_4);
    enc.encode(pixels, w, h, ct).map_err(|e| encoding(ImageFormat::Jpeg, e))?;
    Ok(out)
}

/// Writes `pixels` (laid out as `image` lays out `color`: 16-bit samples native-endian) as a PNG
/// with the settings `image` 0.25 used by default (fast deflate, adaptive filter): 8- and 16-bit
/// grey, grey+alpha, RGB and RGBA, the colour types `image`'s PNG encoder accepted.
pub fn write_png(w: impl std::io::Write, width: u32, height: u32, color: ExtendedColorType, pixels: &[u8]) -> ImageResult<()> {
    write_png_with_icc(w, width, height, color, pixels, None)
}

/// [`write_png`], with `icc` written as the PNG's ICC profile (its `iCCP` chunk) when given: what
/// `image`'s `PngEncoder::set_icc_profile` wrote.
pub fn write_png_with_icc(w: impl std::io::Write, width: u32, height: u32, color: ExtendedColorType, pixels: &[u8], icc: Option<&[u8]>) -> ImageResult<()> {
    use rusty_png::{BitDepth, ColorType};
    let (ct, depth) = match color {
        ExtendedColorType::L8 => (ColorType::Grayscale, BitDepth::Eight),
        ExtendedColorType::La8 => (ColorType::GrayscaleAlpha, BitDepth::Eight),
        ExtendedColorType::Rgb8 => (ColorType::Rgb, BitDepth::Eight),
        ExtendedColorType::Rgba8 => (ColorType::Rgba, BitDepth::Eight),
        ExtendedColorType::L16 => (ColorType::Grayscale, BitDepth::Sixteen),
        ExtendedColorType::La16 => (ColorType::GrayscaleAlpha, BitDepth::Sixteen),
        ExtendedColorType::Rgb16 => (ColorType::Rgb, BitDepth::Sixteen),
        ExtendedColorType::Rgba16 => (ColorType::Rgba, BitDepth::Sixteen),
        other => return Err(unsupported_color(ImageFormat::Png, other)),
    };
    let expected = u64::from(width) * u64::from(height) * u64::from(color.bits_per_pixel()) / 8;
    if pixels.len() as u64 != expected {
        return Err(bad_size());
    }
    let png = |e: rusty_png::EncodingError| match e {
        rusty_png::EncodingError::IoError(e) => ImageError::IoError(e),
        e => encoding(ImageFormat::Png, e),
    };
    let mut info = rusty_png::Info::with_size(width, height);
    info.color_type = ct;
    info.bit_depth = depth;
    info.icc_profile = icc.map(|p| std::borrow::Cow::Owned(p.to_vec()));
    let mut enc = rusty_png::Encoder::with_info(w, info).map_err(png)?;
    enc.set_compression(rusty_png::Compression::Fast);
    enc.set_adaptive_filter(rusty_png::AdaptiveFilterType::Adaptive);
    let mut writer = enc.write_header().map_err(png)?;
    if depth == BitDepth::Sixteen {
        // PNG samples are big-endian.
        let be: Vec<u8> = pixels.as_chunks::<2>().0.iter().flat_map(|&c| u16::from_ne_bytes(c).to_be_bytes()).collect();
        writer.write_image_data(&be).map_err(png)?;
    } else {
        writer.write_image_data(pixels).map_err(png)?;
    }
    writer.finish().map_err(png)
}

/// PNG bytes of `width` × `height` pixels of `color`: [`write_png`] into a new buffer.
pub fn png_bytes(width: u32, height: u32, color: ExtendedColorType, pixels: &[u8]) -> ImageResult<Vec<u8>> {
    let mut out = Vec::new();
    write_png(&mut out, width, height, color, pixels)?;
    Ok(out)
}

/// An image that can be written as PNG: the replacement for `write_to(.., ImageFormat::Png)` on a
/// `DynamicImage` or an `ImageBuffer`.
pub trait ToPng {
    /// The image as PNG bytes, written as `image` 0.25 wrote them (fast deflate, adaptive filter).
    fn to_png(&self) -> ImageResult<Vec<u8>>;
}

impl ToPng for DynamicImage {
    fn to_png(&self) -> ImageResult<Vec<u8>> {
        png_bytes(self.width(), self.height(), self.color().into(), self.as_bytes())
    }
}

impl<P, C> ToPng for ImageBuffer<P, C>
where
    P: PixelWithColorType,
    [P::Subpixel]: EncodableLayout,
    C: std::ops::Deref<Target = [P::Subpixel]>,
{
    fn to_png(&self) -> ImageResult<Vec<u8>> {
        let samples: &[P::Subpixel] = self;
        png_bytes(self.width(), self.height(), P::COLOR_TYPE, samples.as_bytes())
    }
}

/// 8-bit grey, grey+alpha, RGB or RGBA as a lossless WebP (what `image`'s `WebPEncoder` wrote;
/// rusty_webp's encoder finds more redundancy, so the bytes differ and the pixels don't).
pub fn webp_bytes(width: u32, height: u32, color: ExtendedColorType, pixels: &[u8]) -> ImageResult<Vec<u8>> {
    let ct = match color {
        ExtendedColorType::L8 => rusty_webp::ColorType::L8,
        ExtendedColorType::La8 => rusty_webp::ColorType::La8,
        ExtendedColorType::Rgb8 => rusty_webp::ColorType::Rgb8,
        ExtendedColorType::Rgba8 => rusty_webp::ColorType::Rgba8,
        other => return Err(unsupported_color(ImageFormat::WebP, other)),
    };
    let expected = u64::from(width) * u64::from(height) * u64::from(color.bits_per_pixel()) / 8;
    if pixels.len() as u64 != expected {
        return Err(bad_size());
    }
    let mut out = Vec::new();
    rusty_webp::WebPEncoder::new(&mut out).encode(pixels, width, height, ct).map_err(|e| match e {
        rusty_webp::EncodingError::IoError(e) => ImageError::IoError(e),
        e => encoding(ImageFormat::WebP, e),
    })?;
    Ok(out)
}

/// 8-bit RGB or RGBA as a single-frame GIF, as `image` 0.25's `GifEncoder` wrote it: quantised
/// by `rusty_gif` at speed 1, disposed to the background.
pub fn gif_bytes(width: u32, height: u32, color: ExtendedColorType, pixels: &[u8]) -> ImageResult<Vec<u8>> {
    let (Ok(w), Ok(h)) = (u16::try_from(width), u16::try_from(height)) else {
        return Err(limit(LimitErrorKind::DimensionError));
    };
    let expected = u64::from(width) * u64::from(height) * u64::from(color.bits_per_pixel()) / 8;
    if pixels.len() as u64 != expected {
        return Err(bad_size());
    }
    let mut frame = match color {
        ExtendedColorType::Rgb8 => rusty_gif::Frame::from_rgb_speed(w, h, pixels, 1),
        ExtendedColorType::Rgba8 => rusty_gif::Frame::from_rgba_speed(w, h, &mut pixels.to_vec(), 1),
        other => return Err(unsupported_color(ImageFormat::Gif, other)),
    };
    frame.dispose = rusty_gif::DisposalMethod::Background;
    let gif = |e: rusty_gif::EncodingError| match e {
        rusty_gif::EncodingError::Io(e) => ImageError::IoError(e),
        e => encoding(ImageFormat::Gif, e),
    };
    let mut out = Vec::new();
    {
        let mut enc = rusty_gif::Encoder::new(&mut out, w, h, &[]).map_err(gif)?;
        enc.write_frame(&frame).map_err(gif)?;
    }
    Ok(out)
}

/// `img` encoded as `format`, converted first as `DynamicImage::write_to` converted it for that
/// format's encoder: the replacement for `write_to(.., format)`. PNG, GIF and WebP are written
/// here; other formats by `image`.
pub fn encode(img: &DynamicImage, format: ImageFormat) -> ImageResult<Vec<u8>> {
    match format {
        ImageFormat::Png => img.to_png(),
        ImageFormat::WebP => {
            let img = to_8bit(img);
            webp_bytes(img.width(), img.height(), img.color().into(), img.as_bytes())
        }
        ImageFormat::Gif => gif_bytes(img.width(), img.height(), img.color().into(), img.as_bytes()),
        ImageFormat::Jpeg => {
            // As image's JPEG encoder converted it: grey stays grey, everything else is RGB, at
            // image's default quality.
            let img: DynamicImage = match img.color() {
                ColorType::L8 | ColorType::Rgb8 => img.clone(),
                ColorType::La8 | ColorType::L16 | ColorType::La16 => img.to_luma8().into(),
                _ => img.to_rgb8().into(),
            };
            jpeg_bytes(img.width(), img.height(), img.color().into(), img.as_bytes(), 75)
        }
        f => {
            let mut out = Vec::new();
            img.write_to(&mut Cursor::new(&mut out), f)?;
            Ok(out)
        }
    }
}

/// `img` at 8 bits per sample, as `image`'s WebP encoder converted it before writing.
fn to_8bit(img: &DynamicImage) -> std::borrow::Cow<'_, DynamicImage> {
    use std::borrow::Cow;
    match img.color() {
        ColorType::L8 | ColorType::La8 | ColorType::Rgb8 | ColorType::Rgba8 => Cow::Borrowed(img),
        ColorType::L16 => Cow::Owned(img.to_luma8().into()),
        ColorType::La16 => Cow::Owned(img.to_luma_alpha8().into()),
        ColorType::Rgb16 | ColorType::Rgb32F => Cow::Owned(img.to_rgb8().into()),
        _ => Cow::Owned(img.to_rgba8().into()),
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
