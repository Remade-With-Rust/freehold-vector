//! HEIC and HEIF images for File › Open and File › Place, decoded with rff-format-heif (Remade
//! With Rust) when the engine's `heif` feature is on (the default). The image is bounded before
//! decoding and converted to RGBA for the common PNG storage path. A build without the feature still recognizes the files and
//! refuses them with a message.

#[cfg(all(test, feature = "heif"))]
pub(super) use decoder::bytes_per_pixel;
#[cfg(feature = "heif")]
pub(super) use decoder::{decode, quarter_turned, with_exif};

/// The brands of HEVC-coded images and image sequences (ISO/IEC 23008-12 annex B) and the general
/// image and sequence brands.
const BRANDS: [&[u8; 4]; 7] = [b"heic", b"heix", b"heim", b"heis", b"hevc", b"mif1", b"msf1"];

/// Recognize a HEIF file by its `ftyp` box: one of [`BRANDS`] as the major brand or a compatible
/// one, and no AVIF brand (`avif`, `avis`): such a file is an AVIF image. The box is
/// read as JP2 boxes are ([`super::jp2read::boxes`]): ISO BMFF sizes, the 64-bit one included.
pub(super) fn is_heif(bytes: &[u8]) -> bool {
    let Some((b"ftyp", ftyp)) = super::jp2read::boxes(bytes).next() else { return false };
    let Some(major) = ftyp.get(..4).and_then(|b| <&[u8; 4]>::try_from(b).ok()) else { return false };
    if ftyp.len() < 8 {
        return false;
    }
    let compatible = ftyp.get(8..).unwrap_or_default().as_chunks::<4>().0;
    let brands = || std::iter::once(major).chain(compatible);
    !brands().any(|brand| matches!(brand, b"avif" | b"avis")) && brands().any(|brand| BRANDS.contains(&brand))
}

/// Without the `heif` feature every HEIF file is refused.
#[cfg(not(feature = "heif"))]
pub(super) fn decode(_bytes: &[u8], _max_alloc: u64) -> Result<image::RgbaImage, String> {
    Err("HEIC and HEIF images can't be opened in this build".into())
}

/// Without the `heif` feature no image is decoded, so none is turned.
#[cfg(not(feature = "heif"))]
pub(super) fn quarter_turned(_bytes: &[u8]) -> bool {
    false
}

/// Without the `heif` feature no resolution is read.
#[cfg(not(feature = "heif"))]
pub(super) fn with_exif<T>(_bytes: &[u8], _read: impl FnOnce(&[u8]) -> Option<T>) -> Option<T> {
    None
}

#[cfg(feature = "heif")]
mod decoder {
    use rff_format_heif::{Chroma, ColourInfo, DecodeOptions, Heif, Limits, Nclx, Property};

    /// The message for a file that isn't a readable HEIF image.
    const UNREADABLE: &str = "the HEIC or HEIF file can't be read";
    /// The message for an image sequence, an overlay, an image that isn't HEVC-coded, or an HEVC
    /// coding tool the decoder doesn't implement.
    const UNSUPPORTED: &str = "the HEIC or HEIF file holds a kind of image that can't be read";

    /// Bytes a pixel of the primary image takes while it is decoded and converted, by chroma
    /// format: the decoded 16-bit planes (luma and the chroma planes), a second set while a
    /// grid is composed or the image turned, mirrored or cropped, and the RGBA output and its copy
    /// into the image.
    pub(in super::super) fn bytes_per_pixel(chroma: Chroma, alpha: bool) -> u64 {
        let planes = match chroma {
            Chroma::Monochrome => 2,
            Chroma::Yuv420 => 3,
            Chroma::Yuv422 => 4,
            Chroma::Yuv444 => 6,
        };
        // Two sets of planes, the alpha plane twice, the RGBA output and its copy.
        2 * planes + if alpha { 4 } else { 0 } + 8
    }

    /// The decoder's options within `max_alloc` bytes for an image whose pixels take `per_pixel`
    /// bytes ([`bytes_per_pixel`]): no image it decodes (a coded picture, a tile, the grid, the
    /// alpha plane) over the pixels the allowance holds.
    fn options(max_alloc: u64, per_pixel: u64) -> DecodeOptions {
        let mut limits = Limits::default();
        limits.max_pixels = limits.max_pixels.min(max_alloc / per_pixel.max(1));
        // Grid tiles decode on every core natively, on the calling thread in the web build.
        let threads = if cfg!(target_arch = "wasm32") { 1 } else { 0 };
        DecodeOptions { limits, threads, ..DecodeOptions::default() }
    }

    /// Decode the primary image within `max_alloc` bytes (rff-format-heif, Remade With Rust: its
    /// HEVC items, grid, alpha, and the container's crop, rotation and mirror), as RGBA. The colour
    /// description is the container's `nclx` (a grid's, else its first tile's), else the HEVC
    /// stream's; without either the samples are read as H.265 leaves them, BT.601 limited range,
    /// as libheif reads them. An embedded RGB ICC profile, or `nclx` Display P3 primaries with the
    /// sRGB curve, is converted to sRGB; other `nclx` values are read as sRGB. A panic inside the
    /// decoder is reported as an unreadable file.
    pub(in super::super) fn decode(bytes: &[u8], max_alloc: u64) -> Result<image::RgbaImage, String> {
        crate::guard::catch_panic(|| decode_unguarded(bytes, max_alloc)).unwrap_or_else(|_| Err(UNREADABLE.into()))
    }

    /// Whether the container's rotations of the primary image add up to an odd number of quarter
    /// turns, so its width and height swap. The decoder applies every `irot` the item lists.
    pub(in super::super) fn quarter_turned(bytes: &[u8]) -> bool {
        let turned = || {
            let heif = Heif::parse(bytes).ok()?;
            let primary = heif.primary_id().ok()?;
            let quarters = heif.file().properties_of(primary).filter(|(p, _)| matches!(p, Property::Irot(r) if r & 1 == 1)).count();
            Some(quarters % 2 == 1)
        };
        crate::guard::catch_panic(turned).ok().flatten().unwrap_or(false)
    }

    /// `read` of the primary image's EXIF block, a TIFF structure inside `bytes`, for its
    /// resolution tags.
    pub(in super::super) fn with_exif<T>(bytes: &[u8], read: impl FnOnce(&[u8]) -> Option<T>) -> Option<T> {
        let find = || Heif::parse(bytes).ok()?.exif_tiff().map(std::borrow::Cow::into_owned);
        crate::guard::catch_panic(find).ok().flatten().and_then(|exif| read(&exif))
    }

    /// Whether the `ftyp` box names image sequences (`msf1`, `hevc`, `hevx`) and no still-image
    /// brand: such a file holds a sequence (a `moov`), not a still image.
    fn only_sequences(bytes: &[u8]) -> bool {
        let Some((b"ftyp", ftyp)) = super::super::jp2read::boxes(bytes).next() else { return false };
        let brands: Vec<&[u8]> = ftyp.get(..4).into_iter().chain(ftyp.get(8..).unwrap_or_default().chunks_exact(4)).collect();
        let still = |b: &&[u8]| matches!(*b, b"mif1" | b"heic" | b"heix" | b"heim" | b"heis");
        let sequence = |b: &&[u8]| matches!(*b, b"msf1" | b"hevc" | b"hevx");
        brands.iter().any(sequence) && !brands.iter().any(still)
    }

    fn refused(e: rff_core::Error) -> String {
        match e {
            rff_core::Error::Unsupported(_) | rff_core::Error::Unimplemented(_) => UNSUPPORTED.to_string(),
            _ => UNREADABLE.to_string(),
        }
    }

    fn decode_unguarded(bytes: &[u8], max_alloc: u64) -> Result<image::RgbaImage, String> {
        if only_sequences(bytes) {
            return Err(UNSUPPORTED.into());
        }
        let probe = Heif::parse(bytes).map_err(refused)?;
        let info = probe.primary_info().map_err(refused)?;
        // The stored size before a crop or turn (`ispe`, or a grid's output size), when larger
        // than the size shown: what the decoder holds.
        let (sw, sh) = probe.file().ispe(info.item_id).unwrap_or((info.width, info.height));
        let (cw, ch) = if u64::from(sw) * u64::from(sh) > u64::from(info.width) * u64::from(info.height) { (sw, sh) } else { (info.width, info.height) };
        let too_large = || format!("an image of {cw} × {ch} pixels is too large to draw");
        let per_pixel = bytes_per_pixel(info.chroma, info.has_alpha);
        let pixels = u64::from(cw).checked_mul(u64::from(ch)).ok_or_else(too_large)?;
        if pixels == 0 || pixels.checked_mul(per_pixel).is_none_or(|n| n > max_alloc) {
            return Err(too_large());
        }
        // Parsed again with limits from the allowance, so that a coded picture or grid larger
        // than its `ispe` says is refused before it is decoded.
        let heif = Heif::parse_with(bytes, options(max_alloc, per_pixel)).map_err(refused)?;
        let mut decoded = heif.decode_primary().map_err(|e| match e {
            rff_core::Error::InvalidData(m) if m.contains("over the size limit") => too_large(),
            e => refused(e),
        })?;
        let (w, h) = (decoded.image.width, decoded.image.height);
        // No colour description at all: H.265's defaults (matrix unspecified, read as BT.601;
        // limited range), as libheif decodes such a file.
        if decoded.colour.nclx.is_none() {
            decoded.colour.nclx = Some(Nclx { primaries: 2, transfer: 2, matrix: 6, full_range: false });
        }
        let mut img = image::RgbaImage::from_raw(w, h, decoded.to_rgba8()).ok_or(UNREADABLE)?;
        if let Some(profile) = source_profile(&decoded.colour) {
            for pixel in img.pixels_mut() {
                let [r, g, b, a] = pixel.0;
                let device = [r, g, b].map(|v| f32::from(v) / 255.0);
                if let Some(rgb) = profile.to_srgb_into(&device, vectorcraft_color::cms::Intent::RelativeColorimetric) {
                    let [r, g, b] = rgb.map(|v| (v * 255.0).round() as u8);
                    pixel.0 = [r, g, b, a];
                }
            }
        }
        Ok(img)
    }

    /// `nclx` color primaries for Display P3 (SMPTE EG 432-1) and transfer characteristics for
    /// the sRGB curve (IEC 61966-2-1), ITU-T H.273.
    const P3_PRIMARIES: u16 = 12;
    const SRGB_TRANSFER: u16 = 13;

    /// The profile the decoded RGB values are in when it isn't sRGB: the image's RGB ICC profile,
    /// else Display P3 when its `nclx` names P3 primaries with the sRGB curve. (A grid without its
    /// own `colr` takes its first tile's, as cameras write it on the tiles; without any `colr`,
    /// the HEVC stream's color description: rff-format-heif's `ColourInfo`.) A profile that can't
    /// be read, or isn't RGB, is left out and the values are read as sRGB.
    fn source_profile(colour: &ColourInfo) -> Option<vectorcraft_color::cms::IccProfile> {
        use vectorcraft_color::cms::{self, IccProfile, ProfileKind};
        if let Some(icc) = &colour.icc {
            return IccProfile::from_bytes(None, icc).ok().filter(|p| p.kind == ProfileKind::Rgb);
        }
        let nclx = colour.nclx?;
        (nclx.primaries == P3_PRIMARIES && nclx.transfer == SRGB_TRANSFER).then(|| cms::icc::builtin_rgb(cms::DISPLAY_P3)).flatten()
    }
}
