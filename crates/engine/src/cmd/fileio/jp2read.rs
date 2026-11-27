//! JPEG 2000 JP2 and codestream images for File › Open and File › Place. The decoded image is
//! bounded before allocation and converted to RGBA for the common PNG storage path.

use vectorcraft_color::cms::{IccProfile, Intent};

/// Recognize a JP2 signature box or the start of a raw codestream. The decoder checks the rest.
pub(super) fn is_jpeg2000(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\0\0\0\x0cjP  \r\n\x87\n") || bytes.starts_with(b"\xff\x4f")
}

/// Boxes at one JP2 nesting level. Invalid lengths stop the walk at that level.
pub(super) fn boxes(b: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    let mut at = 0usize;
    std::iter::from_fn(move || {
        let header = b.get(at..at.checked_add(8)?)?;
        let size = u32::from_be_bytes(header.get(..4)?.try_into().ok()?);
        let (length, head) = match size {
            0 => (b.len().checked_sub(at)?, 8usize),
            1 => (usize::try_from(u64::from_be_bytes(b.get(at.checked_add(8)?..at.checked_add(16)?)?.try_into().ok()?)).ok()?, 16usize),
            n => (n as usize, 8usize),
        };
        if length < head {
            return None;
        }
        let end = at.checked_add(length)?;
        let data = b.get(at.checked_add(head)?..end)?;
        let ty = header.get(4..8)?;
        at = end;
        Some((ty, data))
    })
}

/// The decoder ignores JPX layers and composition and silently uses the last top-level jp2c.
fn unsupported_jpx_content(bytes: &[u8]) -> bool {
    fn association_has_content(data: &[u8], depth: usize) -> bool {
        if depth >= 16 {
            return true;
        }
        boxes(data).any(|(ty, child)| {
            matches!(ty, b"jp2c" | b"jpch" | b"jplh" | b"comp" | b"ftbl") || (ty == b"asoc" && association_has_content(child, depth + 1))
        })
    }
    let mut codestreams = 0u8;
    for (ty, data) in boxes(bytes) {
        match ty {
            b"jp2c" => {
                codestreams = codestreams.saturating_add(1);
                if codestreams > 1 {
                    return true;
                }
            }
            b"jpch" | b"jplh" | b"comp" | b"ftbl" => return true,
            b"asoc" if association_has_content(data, 0) => return true,
            _ => {}
        }
    }
    false
}

/// The largest embedded ICC profile read.
const MAX_PROFILE: usize = 4 * 1024 * 1024;
/// A codestream numbers its tiles 0 to 65,534 (Isot in SOT, ITU-T T.800 A.4.2).
const MAX_TILES: u64 = 65_535;
/// Bytes the decoder keeps for each component of each tile before decoding any of them.
const TILE_COMPONENT_BYTES: u64 = 256;

/// SIZ follows SOC in the codestream; Lsiz includes its two length bytes. Returns the component
/// count, the image size and the tile count.
fn codestream_size(bytes: &[u8]) -> Option<(u64, u32, u32, u64)> {
    let stream = if bytes.starts_with(b"\xff\x4f") { bytes } else { boxes(bytes).find_map(|(ty, data)| (ty == b"jp2c").then_some(data))? };
    if stream.get(..4)? != b"\xff\x4f\xff\x51" {
        return None;
    }
    let length = u16::from_be_bytes(stream.get(4..6)?.try_into().ok()?) as usize;
    let count = u16::from_be_bytes(stream.get(40..42)?.try_into().ok()?) as usize;
    if count == 0 || length != 38usize.checked_add(count.checked_mul(3)?)? || stream.get(4..4usize.checked_add(length)?)?.len() != length {
        return None;
    }
    let be32 = |range: std::ops::Range<usize>| stream.get(range).and_then(|v| v.try_into().ok()).map(u32::from_be_bytes);
    let width = be32(8..12)?.checked_sub(be32(16..20)?)?;
    let height = be32(12..16)?.checked_sub(be32(20..24)?)?;
    // Tiles across and down (T.800 B-5): the grid from the tile offset, in whole tiles.
    let tiles = |grid: u32, offset: u32, tile: u32| match (grid.checked_sub(offset), tile) {
        (Some(span), 1..) => Some(u64::from(span).div_ceil(u64::from(tile))),
        _ => None,
    };
    let across = tiles(be32(8..12)?, be32(32..36)?, be32(24..28)?)?;
    let down = tiles(be32(12..16)?, be32(36..40)?, be32(28..32)?)?;
    Some((count as u64, width, height, across.checked_mul(down)?))
}

/// One `jp2h` header with at most one palette, component mapping and channel definition box, so
/// the checks below read the boxes the decoder uses.
fn single_header_boxes(bytes: &[u8]) -> bool {
    let mut headers = boxes(bytes).filter(|(ty, _)| *ty == b"jp2h");
    let (Some((_, header)), None) = (headers.next(), headers.next()) else {
        return false;
    };
    [b"pclr", b"cmap", b"cdef"].iter().all(|kind| boxes(header).filter(|(ty, _)| ty == kind).count() <= 1)
}

/// The number of channel definitions in a JP2 `cdef` box, `None` without one. Only color channels
/// 1 to n, in any order, followed by at most one opacity channel for the whole image are read;
/// any other layout (premultiplied opacity, opacity before a color, an unassociated channel) gives
/// `Some(0)`, which no image matches.
fn channel_definitions(bytes: &[u8]) -> Option<u64> {
    if bytes.starts_with(b"\xff\x4f") {
        return None;
    }
    let header = boxes(bytes).find_map(|(ty, data)| (ty == b"jp2h").then_some(data))?;
    let cdef = boxes(header).find_map(|(ty, data)| (ty == b"cdef").then_some(data))?;
    let count = cdef.get(..2).and_then(|n| n.try_into().ok()).map_or(0, |n: [u8; 2]| usize::from(u16::from_be_bytes(n)));
    let Some(entries) = cdef.get(2..).filter(|rest| count > 0 && rest.len() == count * 6) else {
        return Some(0);
    };
    // (channel, type, association) by channel.
    let mut defs: Vec<[u16; 3]> =
        entries.as_chunks::<6>().0.iter().map(|&[a, b, c, d, e, f]| [[a, b], [c, d], [e, f]].map(u16::from_be_bytes)).collect();
    defs.sort_unstable();
    let opacity = defs.last().is_some_and(|&[_, kind, association]| kind == 1 && association == 0);
    let colors = defs.len() - usize::from(opacity);
    let mut seen = vec![false; colors];
    let layout_ok = defs.iter().enumerate().all(|(i, &[channel, kind, association])| {
        usize::from(channel) == i
            && (i >= colors
                || (kind == 0
                    && usize::from(association).checked_sub(1).and_then(|slot| seen.get_mut(slot)).is_some_and(|s| !std::mem::replace(s, true))))
    });
    Some(if layout_ok { defs.len() as u64 } else { 0 })
}

/// The column count of a JP2 palette (`pclr`), `Ok(None)` without one. A component mapping (`cmap`)
/// beside it needs one entry per column, each naming a codestream component and, when it maps
/// through the palette, a palette column; anything else is `Err`.
fn palette_columns(bytes: &[u8], components: u64) -> Result<Option<u64>, ()> {
    if bytes.starts_with(b"\xff\x4f") {
        return Ok(None);
    }
    let Some(header) = boxes(bytes).find_map(|(ty, data)| (ty == b"jp2h").then_some(data)) else {
        return Ok(None);
    };
    let Some(palette) = boxes(header).find_map(|(ty, data)| (ty == b"pclr").then_some(data)) else {
        return Ok(None);
    };
    let columns = palette.get(2).copied().ok_or(())?;
    // Each column's descriptor: unsigned, 1 to 31 bits, as codestream samples are.
    let depths = palette.get(3..3 + usize::from(columns)).ok_or(())?;
    if columns == 0 || depths.iter().any(|&d| d & 0x80 != 0 || (d & 0x7f) + 1 > 31) {
        return Err(());
    }
    // Without a mapping the decoder maps every column from the first component.
    let Some(mapping) = boxes(header).find_map(|(ty, data)| (ty == b"cmap").then_some(data)) else {
        return Ok(Some(u64::from(columns)));
    };
    if mapping.len() != usize::from(columns) * 4 {
        return Err(());
    }
    for &[c0, c1, kind, column] in mapping.as_chunks::<4>().0 {
        let valid = u64::from(u16::from_be_bytes([c0, c1])) < components
            && match kind {
                0 => true,
                1 => column < columns,
                _ => false,
            };
        if !valid {
            return Err(());
        }
    }
    Ok(Some(u64::from(columns)))
}

/// The color specification hayro-jpeg2000, VectorCraft's decoder before rusty_jpx, took from a
/// JP2 file: its header's first `colr` box. Read here so that the same files open in the same
/// colors (rusty_jpx reports the first box it understands, and reads method 3 profiles too).
enum Colr<'a> {
    /// No box (a raw codestream, or a header without one), or a method other than 1 and 2.
    Unspecified,
    /// An enumerated color space (method 1).
    Enumerated(u32),
    /// A restricted ICC profile (method 2).
    Icc(&'a [u8]),
}

/// The first `colr` box of `bytes` as hayro read it; `Err` for a box it couldn't read.
fn first_colr(bytes: &[u8]) -> Result<Colr<'_>, ()> {
    let Some(header) = boxes(bytes).find_map(|(ty, data)| (ty == b"jp2h").then_some(data)) else {
        return Ok(Colr::Unspecified);
    };
    let Some(colr) = boxes(header).find_map(|(ty, data)| (ty == b"colr").then_some(data)) else {
        return Ok(Colr::Unspecified);
    };
    let (&method, rest) = colr.split_first().ok_or(())?;
    let rest = rest.get(2..).ok_or(())?;
    Ok(match method {
        1 => {
            let value = u32::from_be_bytes(rest.get(..4).ok_or(())?.try_into().map_err(|_| ())?);
            // The enumerated spaces of ITU-T T.800 Table I.10 and T.801 Table M.25 hayro knew;
            // any other value made the box unreadable.
            if !matches!(value, 0 | 1 | 3 | 4 | 9 | 11..=26) {
                return Err(());
            }
            Colr::Enumerated(value)
        }
        2 => Colr::Icc(rest),
        _ => Colr::Unspecified,
    })
}

/// How the decoded channels are read as color.
enum Space {
    Gray,
    Rgb,
    Cmyk,
    /// An ICC profile and its channel count.
    Icc(Vec<u8>, u8),
    /// No color space for this many channels (refused, unless the count is repaired below).
    Unknown(u8),
}

impl Space {
    fn channels(&self) -> u8 {
        match self {
            Space::Gray => 1,
            Space::Rgb => 3,
            Space::Cmyk => 4,
            Space::Icc(_, n) | Space::Unknown(n) => *n,
        }
    }
}

/// The channels an ICC profile's color space has, from its header (hayro read the same field);
/// `None` for a profile whose header doesn't say.
fn icc_channels(profile: &[u8]) -> Option<u8> {
    Some(match profile.get(16..20)? {
        b"GRAY" | b"1CLR" => 1,
        b"XYZ " | b"Lab " | b"Luv " | b"YCbr" | b"Yxy " | b"LMS " | b"RGB " | b"HSV " | b"HLS " | b"CMY " | b"3CLR" => 3,
        b"CMYK" | b"4CLR" => 4,
        _ => return None,
    })
}

const UNSUPPORTED: &str = "the JPEG 2000 file has an unsupported color space or JPX content";
const UNREADABLE: &str = "the JPEG 2000 file can't be read";

/// Whether the last channel definition (`cdef`) is an opacity channel for the whole image.
fn last_definition_is_opacity(bytes: &[u8]) -> bool {
    let Some(header) = boxes(bytes).find_map(|(ty, data)| (ty == b"jp2h").then_some(data)) else {
        return false;
    };
    let Some(cdef) = boxes(header).find_map(|(ty, data)| (ty == b"cdef").then_some(data)) else {
        return false;
    };
    // (channel, type, association), two bytes each, after a two-byte count.
    cdef.len() >= 8 && cdef.len() % 6 == 2 && cdef[cdef.len() - 4..cdef.len() - 2] == [0, 1]
}

/// The color space and whether the last channel is opacity, decided as hayro-jpeg2000 decided them
/// (its `resolve_alpha_and_color_space`), so a file opens as it did before the move to rusty_jpx:
/// the `colr` box when there is one, else the channel count; one channel more than the space has
/// is opacity; a count that fits no space is repaired by the count alone.
fn space_and_alpha(bytes: &[u8], codestream_channels: u64, palette: Option<u64>) -> Result<(Space, bool), String> {
    let channels = palette.unwrap_or(codestream_channels);
    // A raw codestream has no boxes: hayro took it as grey below three channels, sRGB from three.
    let colr = if bytes.starts_with(b"\xff\x4f") {
        Colr::Enumerated(if codestream_channels < 3 { 17 } else { 16 })
    } else {
        first_colr(bytes).map_err(|()| UNREADABLE.to_string())?
    };
    let mut space = match colr {
        Colr::Enumerated(12) => Space::Cmyk,
        // sRGB, e-sRGB, and sYCC, which is converted to RGB.
        Colr::Enumerated(16 | 18 | 20) => Space::Rgb,
        Colr::Enumerated(17) => Space::Gray,
        // ROMM-RGB is ProPhoto RGB (hayro drew it through a ProPhoto profile).
        Colr::Enumerated(21) => {
            let profile = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::PROPHOTO_RGB).map_err(|_| UNSUPPORTED.to_string())?;
            Space::Icc(profile.to_vec(), 3)
        }
        // CIELab: hayro gave a Lab profile, which isn't drawn here.
        Colr::Enumerated(14) => return Err(UNSUPPORTED.into()),
        // Bi-level, YCbCr, PhotoYCC, CMY, YCCK, CIEJab, YPbPr, e-sYCC, scRGB: hayro refused them.
        Colr::Enumerated(_) => return Err(UNREADABLE.into()),
        Colr::Icc(profile) => match icc_channels(profile) {
            Some(n) => Space::Icc(profile.to_vec(), n),
            // A profile whose space hayro couldn't tell was read as RGB.
            None => Space::Rgb,
        },
        Colr::Unspecified => match channels {
            1 => Space::Gray,
            3 => Space::Rgb,
            4 => Space::Cmyk,
            n => Space::Unknown(u8::try_from(n).map_err(|_| UNSUPPORTED.to_string())?),
        },
    };
    // `channel_definitions` (checked by the caller) accepts only layouts whose opacity channel, if
    // any, is the last.
    let mut alpha = last_definition_is_opacity(bytes);
    let drawn = u64::from(space.channels()) + u64::from(alpha);
    if palette.is_none() && codestream_channels != drawn {
        if codestream_channels == u64::from(space.channels()) + 1 && !alpha {
            // One channel more than the color space has: opacity, as OpenJPEG reads such files.
            alpha = true;
        } else {
            space = match codestream_channels {
                1 => Space::Gray,
                2 if alpha => Space::Gray,
                3 => Space::Rgb,
                4 if alpha => Space::Rgb,
                4 => Space::Cmyk,
                _ => return Err(UNREADABLE.into()),
            };
        }
    }
    Ok((space, alpha))
}

/// The first `stride` decoded channels as 8-bit samples, interleaved, as hayro-jpeg2000 gave them:
/// each channel level-shifted to unsigned (signed ones too), sYCC converted to RGB at the first
/// channel's depth, then 8-bit channels rounded and deeper or shallower ones scaled to 8 bits.
/// The output is `size`: the image's, or, when every channel is subsampled alike, the channels'
/// own (hayro drew such an image at their size, not the reference grid's); other subsampled
/// channels are repeated to the image's size.
fn samples(image: &rusty_jpx::Jpx, sycc: bool, stride: usize, size: (u32, u32), too_large: &dyn Fn() -> String) -> Result<Vec<u8>, String> {
    let (ow, oh) = size;
    let pixels = ow as usize * oh as usize;
    if image.components.len() < stride {
        return Err(UNREADABLE.into());
    }
    let mut planes: Vec<(Vec<f32>, u8)> = Vec::with_capacity(stride);
    for (i, c) in image.components.iter().enumerate().take(stride) {
        let data: std::borrow::Cow<'_, [i32]> = if (c.width, c.height) == size {
            std::borrow::Cow::Borrowed(&c.data)
        } else if (image.width, image.height) == size {
            image.upsampled(i).ok_or(UNREADABLE)?
        } else if c.width > 0 && c.height > 0 && c.data.len() == c.width as usize * c.height as usize {
            // Shrunk to the channels' size, which the reference grid's offset can make one sample
            // larger or smaller than this channel's: the nearest sample.
            let mut v = Vec::new();
            v.try_reserve_exact(pixels).map_err(|_| too_large())?;
            for y in 0..oh {
                let row = y.min(c.height - 1) as usize * c.width as usize;
                v.extend((0..ow).map(|x| c.data[row + x.min(c.width - 1) as usize]));
            }
            std::borrow::Cow::Owned(v)
        } else {
            return Err(UNREADABLE.into());
        };
        if data.len() != pixels || !(1..=31).contains(&c.bits) {
            return Err(UNREADABLE.into());
        }
        let shift = if c.signed { (1u64 << (c.bits - 1)) as f32 } else { 0.0 };
        let mut plane = Vec::new();
        plane.try_reserve_exact(pixels).map_err(|_| too_large())?;
        plane.extend(data.iter().map(|&v| v as f32 + shift));
        planes.push((plane, c.bits));
    }
    if sycc && planes.len() >= 3 {
        let bits = planes[0].1;
        let offset = (1u64 << (bits - 1)) as f32;
        let max = ((1u64 << bits) - 1) as f32;
        let (head, _) = planes.split_at_mut(3);
        if let [y, cb, cr] = head {
            for ((y, cb), cr) in y.0.iter_mut().zip(cb.0.iter_mut()).zip(cr.0.iter_mut()) {
                let (l, b, r) = (*y, *cb - offset, *cr - offset);
                *y = r.mul_add(1.402, l).clamp(0.0, max);
                *cb = r.mul_add(-0.714_136, b.mul_add(-0.344_136, l)).clamp(0.0, max);
                *cr = b.mul_add(1.772, l).clamp(0.0, max);
            }
        }
    }
    let mut out = Vec::new();
    out.try_reserve_exact(pixels * stride).map_err(|_| too_large())?;
    // A float cast to u8 saturates, as hayro's did.
    for p in 0..pixels {
        for (plane, bits) in &planes {
            let v = plane[p];
            out.push(if *bits == 8 { v.round() as u8 } else { (v / ((1u64 << bits) - 1) as f32 * 255.0).round() as u8 });
        }
    }
    Ok(out)
}

/// Decode within the raster allocation allowance, counting source samples, RGBA output, and
/// decoder intermediates. rusty_jpx (Remade With Rust) decodes; the checks before it are the ones
/// VectorCraft made for hayro-jpeg2000, kept so that the same files open and the same are refused.
pub(super) fn decode(bytes: &[u8], max_alloc: u64) -> Result<image::RgbaImage, String> {
    if bytes.starts_with(b"\0\0\0\x0cjP  \r\n\x87\n") && unsupported_jpx_content(bytes) {
        return Err(UNSUPPORTED.into());
    }
    if bytes.starts_with(b"\0\0\0\x0cjP  \r\n\x87\n") && !single_header_boxes(bytes) {
        return Err(UNREADABLE.into());
    }
    let (codestream_channels, declared_w, declared_h, tile_count) = codestream_size(bytes).ok_or(UNREADABLE)?;
    if tile_count == 0 || tile_count > MAX_TILES {
        return Err(UNREADABLE.into());
    }
    let declared_pixels = u64::from(declared_w).checked_mul(u64::from(declared_h));
    if declared_w == 0
        || declared_h == 0
        || declared_pixels.and_then(|n| n.checked_mul(codestream_channels)).and_then(|n| n.checked_mul(4)).is_none_or(|n| n > max_alloc)
        || tile_count.checked_mul(codestream_channels).and_then(|n| n.checked_mul(TILE_COMPONENT_BYTES)).is_none_or(|n| n > max_alloc)
    {
        return Err(format!("an image of {declared_w} × {declared_h} pixels is too large to draw"));
    }
    let header = boxes(bytes).find_map(|(ty, data)| (ty == b"jp2h").then_some(data)).unwrap_or_default();
    if boxes(header).any(|(ty, data)| ty == b"colr" && data.len() > MAX_PROFILE + 3) {
        return Err(UNSUPPORTED.into());
    }
    let palette = palette_columns(bytes, codestream_channels).map_err(|()| UNREADABLE)?;
    // A palette's values, counted as 8 bytes each and a 24-byte list a row (hayro-jpeg2000's
    // layout, still the allowance's yardstick).
    let palette_rows = boxes(header).find_map(|(ty, data)| (ty == b"pclr").then(|| data.get(..2)).flatten());
    if let (Some(columns), Some(&[r0, r1])) = (palette, palette_rows)
        && u64::from(u16::from_be_bytes([r0, r1])) * (columns * 8 + 24) > max_alloc
    {
        return Err(format!("an image of {declared_w} × {declared_h} pixels is too large to draw"));
    }
    let (space, has_alpha) = space_and_alpha(bytes, codestream_channels, palette)?;
    let channels = match &space {
        Space::Icc(profile, 1 | 3 | 4) if profile.len() <= MAX_PROFILE => space.channels(),
        Space::Icc(..) | Space::Unknown(_) => return Err(UNSUPPORTED.into()),
        _ => space.channels(),
    };
    let stride = u64::from(channels) + u64::from(has_alpha);
    // One palette column for each channel drawn.
    if palette.is_some_and(|columns| columns != stride) {
        return Err(UNREADABLE.into());
    }
    // A definition for every channel drawn.
    if channel_definitions(bytes).is_some_and(|count| count != stride || count != palette.unwrap_or(codestream_channels)) {
        return Err(UNREADABLE.into());
    }
    let (w, h) = (declared_w, declared_h);
    let plane_channels = codestream_channels.max(stride).max(palette.unwrap_or(0));
    let too_large = || format!("an image of {w} × {h} pixels is too large to draw");
    let pixels = u64::from(w).checked_mul(u64::from(h)).ok_or_else(too_large)?;
    let size = pixels.checked_mul(stride).ok_or_else(too_large)?;
    let rgba_size = pixels.checked_mul(4).ok_or_else(too_large)?;
    // rusty_jpx returns an i32 plane per channel and keeps up to another 4 bytes a sample while
    // decoding; palette expansion and repeating a subsampled channel make more planes, and the
    // f32 planes here one more each. The allowance counts what it counted for hayro-jpeg2000
    // (two f32 planes per channel and 8 bytes a pixel of scratch, beside the samples and RGBA).
    let plane_bytes = pixels.checked_mul(plane_channels).and_then(|n| n.checked_mul(4)).ok_or_else(too_large)?;
    let scratch_bytes = plane_bytes.checked_mul(2).and_then(|n| n.checked_add(pixels.checked_mul(8)?)).ok_or_else(too_large)?;
    let working =
        size.checked_add(rgba_size).and_then(|n| n.checked_add(plane_bytes)).and_then(|n| n.checked_add(scratch_bytes)).ok_or_else(too_large)?;
    if w == 0 || h == 0 || working > max_alloc {
        return Err(too_large());
    }
    let mut limits = rusty_jpx::Limits::default();
    limits.max_samples = pixels.checked_mul(plane_channels).ok_or_else(too_large)?;
    let options = rusty_jpx::DecodeOptions::new().with_limits(limits);
    let image = match rusty_jpx::decode_jpx_with(bytes, &options) {
        Ok(image) => image,
        Err(rusty_jpx::JpxError::Limit(_)) => return Err(too_large()),
        // Data rusty_jpx refuses (cut short or damaged packets, a header it reads more strictly,
        // HTJ2K) goes to hayro-jpeg2000, VectorCraft's decoder before, which drew some such files
        // in part: they open as they did.
        Err(_) => return decode_hayro(bytes, max_alloc),
    };
    if (image.width, image.height) != (w, h) {
        return Err(UNREADABLE.into());
    }
    // Every channel subsampled alike: drawn at the channels' size, as hayro drew it.
    let (dx, dy) = image.components.first().map_or((1, 1), |c| (c.dx, c.dy));
    let (w, h) = if image.components.iter().all(|c| (c.dx, c.dy) == (dx, dy)) && dx > 0 && dy > 0 {
        let (x0, y0, x1, y1) = codestream_origin(bytes).ok_or(UNREADABLE)?;
        ((x1 - x0).div_ceil(dx), (y1 - y0).div_ceil(dy))
    } else {
        (w, h)
    };
    let rgba_size = u64::from(w) * u64::from(h) * 4;
    let sycc = matches!(first_colr(bytes), Ok(Colr::Enumerated(18)));
    let samples = samples(&image, sycc, stride as usize, (w, h), &too_large)?;
    let profile = match &space {
        Space::Icc(profile, _) => Some(IccProfile::from_bytes(None, profile).map_err(|_| UNSUPPORTED)?),
        _ => None,
    };
    let cms = vectorcraft_color::cms::active();
    let mut rgba = Vec::with_capacity(usize::try_from(rgba_size).map_err(|_| too_large())?);
    for sample in samples.chunks_exact(stride as usize) {
        let at = |i: usize| sample.get(i).copied().unwrap_or(0);
        let rgb = match (&space, profile.as_ref()) {
            (Space::Gray, _) => [at(0); 3],
            (Space::Rgb, _) => [at(0), at(1), at(2)],
            (Space::Cmyk, _) => {
                cms.cmyk_to_srgb([at(0), at(1), at(2), at(3)].map(|v| f32::from(v) / 255.0), false).map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
            }
            (Space::Icc(..), Some(profile)) => {
                let mut values = [0.0f32; 4];
                for (dst, src) in values.iter_mut().zip(sample.iter().take(usize::from(channels))) {
                    *dst = f32::from(*src) / 255.0;
                }
                profile
                    .to_srgb_into(&values[..usize::from(channels)], Intent::RelativeColorimetric)
                    .ok_or(UNSUPPORTED)?
                    .map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
            }
            _ => return Err(UNSUPPORTED.into()),
        };
        let [r, g, b] = rgb;
        rgba.extend_from_slice(&[r, g, b, if has_alpha { at(usize::from(channels)) } else { 255 }]);
    }
    image::RgbaImage::from_raw(w, h, rgba).ok_or_else(|| UNREADABLE.into())
}

/// The reference grid's image area (XOsiz, YOsiz, Xsiz, Ysiz) from the codestream's SIZ marker.
fn codestream_origin(bytes: &[u8]) -> Option<(u32, u32, u32, u32)> {
    let stream = if bytes.starts_with(b"\xff\x4f") { bytes } else { boxes(bytes).find_map(|(ty, data)| (ty == b"jp2c").then_some(data))? };
    let be32 = |at: usize| stream.get(at..at + 4).and_then(|v| v.try_into().ok()).map(u32::from_be_bytes);
    let (x1, y1, x0, y0) = (be32(8)?, be32(12)?, be32(16)?, be32(20)?);
    (x1 > x0 && y1 > y0).then_some((x0, y0, x1, y1))
}

/// [`decode`] as it was before the move to rusty_jpx, with hayro-jpeg2000 (unchanged): for the
/// files rusty_jpx refuses, so that what opened before still opens the same.
fn decode_hayro(bytes: &[u8], max_alloc: u64) -> Result<image::RgbaImage, String> {
    use hayro_jpeg2000::{ColorSpace, DecodeSettings, DecoderContext, Image};
    if bytes.starts_with(b"\0\0\0\x0cjP  \r\n\x87\n") && unsupported_jpx_content(bytes) {
        return Err("the JPEG 2000 file has an unsupported color space or JPX content".into());
    }
    if bytes.starts_with(b"\0\0\0\x0cjP  \r\n\x87\n") && !single_header_boxes(bytes) {
        return Err("the JPEG 2000 file can't be read".into());
    }
    let (codestream_channels, declared_w, declared_h, tile_count) = codestream_size(bytes).ok_or("the JPEG 2000 file can't be read")?;
    if tile_count == 0 || tile_count > MAX_TILES {
        return Err("the JPEG 2000 file can't be read".into());
    }
    let declared_pixels = u64::from(declared_w).checked_mul(u64::from(declared_h));
    if declared_w == 0
        || declared_h == 0
        || declared_pixels.and_then(|n| n.checked_mul(codestream_channels)).and_then(|n| n.checked_mul(4)).is_none_or(|n| n > max_alloc)
        || tile_count.checked_mul(codestream_channels).and_then(|n| n.checked_mul(TILE_COMPONENT_BYTES)).is_none_or(|n| n > max_alloc)
    {
        return Err(format!("an image of {declared_w} × {declared_h} pixels is too large to draw"));
    }
    // The decoder copies an embedded profile (after a 3-byte `colr` header) when it reads the file.
    let header = boxes(bytes).find_map(|(ty, data)| (ty == b"jp2h").then_some(data)).unwrap_or_default();
    if boxes(header).any(|(ty, data)| ty == b"colr" && data.len() > MAX_PROFILE + 3) {
        return Err("the JPEG 2000 file has an unsupported color space or JPX content".into());
    }
    let palette = palette_columns(bytes, codestream_channels).map_err(|()| "the JPEG 2000 file can't be read")?;
    // The decoder keeps each palette value in 8 bytes and each row in its own list.
    let palette_rows = boxes(header).find_map(|(ty, data)| (ty == b"pclr").then(|| data.get(..2)).flatten());
    if let (Some(columns), Some(&[r0, r1])) = (palette, palette_rows)
        && u64::from(u16::from_be_bytes([r0, r1])) * (columns * 8 + 24) > max_alloc
    {
        return Err(format!("an image of {declared_w} × {declared_h} pixels is too large to draw"));
    }
    let image = Image::new(bytes, &DecodeSettings::default()).map_err(|_| "the JPEG 2000 file can't be read")?;
    let (w, h) = (image.width(), image.height());
    let color = image.color_space();
    let channels = match color {
        ColorSpace::Gray => 1,
        ColorSpace::RGB => 3,
        ColorSpace::CMYK => 4,
        ColorSpace::Icc { num_channels: 1 | 3 | 4, profile } if profile.len() <= MAX_PROFILE => color.num_channels(),
        _ => return Err("the JPEG 2000 file has an unsupported color space or JPX content".into()),
    };
    let stride = u64::from(channels) + u64::from(image.has_alpha());
    // The decoder sizes its output by the palette's columns and writes one channel per mapping
    // entry, so the columns, the entries and the output channels must all match.
    if palette.is_some_and(|columns| columns != stride) {
        return Err("the JPEG 2000 file can't be read".into());
    }
    // The decoder reorders the channels by their definitions (`cdef`) and drops any channel without
    // one, so a definition is needed for every channel it writes.
    if channel_definitions(bytes).is_some_and(|count| count != stride || count != palette.unwrap_or(codestream_channels)) {
        return Err("the JPEG 2000 file can't be read".into());
    }
    let plane_channels = codestream_channels.max(stride).max(palette.unwrap_or(0));
    let too_large = || format!("an image of {w} × {h} pixels is too large to draw");
    let pixels = u64::from(w).checked_mul(u64::from(h)).ok_or_else(too_large)?;
    let size = pixels.checked_mul(stride).ok_or_else(too_large)?;
    let rgba_size = pixels.checked_mul(4).ok_or_else(too_large)?;
    // hayro 0.3.5 keeps a f32 plane per component, including alpha, and a second
    // f32 coefficient plane per component. Palette mapping or channel definitions
    // can temporarily clone the component planes. Reserve another 8 bytes per
    // pixel for IDWT and code-block scratch while samples and RGBA coexist.
    let plane_bytes = pixels.checked_mul(plane_channels).and_then(|n| n.checked_mul(4)).ok_or_else(too_large)?;
    let scratch_bytes = plane_bytes.checked_mul(2).and_then(|n| n.checked_add(pixels.checked_mul(8)?)).ok_or_else(too_large)?;
    let working =
        size.checked_add(rgba_size).and_then(|n| n.checked_add(plane_bytes)).and_then(|n| n.checked_add(scratch_bytes)).ok_or_else(too_large)?;
    if w == 0 || h == 0 || working > max_alloc {
        return Err(too_large());
    }
    let len = usize::try_from(size).map_err(|_| too_large())?;
    let mut samples = vec![0; len];
    image.decode_into(&mut samples, &mut DecoderContext::default()).map_err(|_| "the JPEG 2000 file can't be read")?;
    let profile = match color {
        ColorSpace::Icc { profile, .. } => {
            Some(IccProfile::from_bytes(None, profile).map_err(|_| "the JPEG 2000 file has an unsupported color space or JPX content")?)
        }
        _ => None,
    };
    let cms = vectorcraft_color::cms::active();
    let mut rgba = Vec::with_capacity(usize::try_from(rgba_size).map_err(|_| too_large())?);
    for sample in samples.chunks_exact(stride as usize) {
        let at = |i: usize| sample.get(i).copied().unwrap_or(0);
        let rgb = match (color, profile.as_ref()) {
            (ColorSpace::Gray, _) => [at(0); 3],
            (ColorSpace::RGB, _) => [at(0), at(1), at(2)],
            (ColorSpace::CMYK, _) => {
                cms.cmyk_to_srgb([at(0), at(1), at(2), at(3)].map(|v| f32::from(v) / 255.0), false).map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
            }
            (ColorSpace::Icc { .. }, Some(profile)) => {
                let mut values = [0.0f32; 4];
                for (dst, src) in values.iter_mut().zip(sample.iter().take(usize::from(channels))) {
                    *dst = f32::from(*src) / 255.0;
                }
                profile
                    .to_srgb_into(&values[..usize::from(channels)], Intent::RelativeColorimetric)
                    .ok_or("the JPEG 2000 file has an unsupported color space or JPX content")?
                    .map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
            }
            _ => return Err("the JPEG 2000 file has an unsupported color space or JPX content".into()),
        };
        let [r, g, b] = rgb;
        rgba.extend_from_slice(&[r, g, b, if image.has_alpha() { at(usize::from(channels)) } else { 255 }]);
    }
    image::RgbaImage::from_raw(w, h, rgba).ok_or_else(|| "the JPEG 2000 file can't be read".into())
}
