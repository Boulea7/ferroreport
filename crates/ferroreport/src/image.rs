//! Image loading and decoding.
//!
//! Images come from template resources (paths relative to the resource directories) or from
//! bytes produced by an expression (base64 data from the data source). Network locations are
//! never fetched, and paths cannot escape the resource directories, so a template from an
//! untrusted source cannot read arbitrary files.

use crate::error::{Error, Result};
use base64::Engine;
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

/// Pixel data ready to be embedded in a PDF.
#[derive(Debug)]
pub enum Pixels {
    /// A JPEG file, embedded as is.
    Jpeg { data: Vec<u8>, components: u8 },
    /// Decoded 8-bit samples (gray or RGB) with an optional 8-bit alpha channel.
    Raw { samples: Vec<u8>, gray: bool, alpha: Option<Vec<u8>> },
    /// An SVG drawing (its size in points, one SVG pixel to a point).
    Svg(Arc<crate::svg::SvgImage>),
}

/// Image ids from here up belong to the bitmaps of charts drawn as SVG
/// (`chart::bitmap`): the PDF masks their transparent pixels, which are black, with a color
/// key, as JasperReports' PDFs do, rather than with a soft mask.
pub(crate) const KEYED_IDS: usize = usize::MAX / 2;

#[derive(Debug)]
pub struct ImageData {
    /// Stable identifier within a render (used to share one PDF object between uses).
    pub id: usize,
    pub width: u32,
    pub height: u32,
    pub pixels: Pixels,
}

/// Loads and caches the resources of one render: decoded images and parsed subreports.
#[derive(Debug, Default)]
pub struct ImageStore {
    roots: Vec<PathBuf>,
    /// Resources given in memory, by relative path (looked up before the directories).
    files: HashMap<String, Arc<[u8]>>,
    by_key: HashMap<String, Arc<ImageData>>,
    next_id: usize,
    /// Parsed subreport templates by location.
    reports: HashMap<String, Arc<crate::model::Report>>,
    /// Subreports being filled right now (guards against runaway recursion).
    pub(crate) depth: usize,
    /// Subreports, tables and lists filled in the current render (guards against templates
    /// that multiply their subreports at every level).
    pub(crate) runs: usize,
    /// Texts are filled without the data only spreadsheet and text exporters use.
    pub(crate) skip_cells: bool,
    /// When the current render must be done, and the time it was given.
    pub(crate) deadline: Option<(std::time::Instant, std::time::Duration)>,
    /// Most rows the current render may read, all its subreports and datasets together.
    pub(crate) max_rows: Option<usize>,
    /// Rows the current render has read so far.
    pub(crate) rows_read: usize,
    /// The database subreports and datasets with a connection get their rows from.
    pub(crate) connection: Option<crate::sql::Shared>,
    /// Filled subreport and table content that is filled again where it is cut (its
    /// page and column variables start over), while it is in use.
    pub(crate) refills: Vec<(std::sync::Weak<Vec<crate::print::Segment>>, crate::fill::Refillable)>,
    /// What is left of filled content cut on a page, by the stand-in an element holds for it,
    /// while it is in use.
    pub(crate) rests: Vec<(std::sync::Weak<Vec<crate::print::Segment>>, crate::fill::ContentRest)>,
    /// Filled subreport content filled again a page at a time as it is cut, while it is in use.
    pub(crate) paged: Vec<(std::sync::Weak<Vec<crate::print::Segment>>, crate::fill::Paged)>,
}

impl ImageStore {
    pub fn new() -> ImageStore {
        ImageStore::default()
    }

    /// Adds a directory relative image paths are resolved against.
    pub fn add_root(&mut self, dir: impl Into<PathBuf>) {
        self.roots.push(dir.into());
    }

    /// Adds a resource held in memory under a relative path (`"logo.png"`, `"sub/lines.jrxml"`).
    pub fn add_file(&mut self, name: &str, data: impl Into<Arc<[u8]>>) {
        self.files.insert(normalize_name(name), data.into());
    }

    /// The texts of a report's resource bundle: `<base>.properties` and the more specific
    /// `<base>_<language>.properties` and `<base>_<language>_<COUNTRY>.properties` for the
    /// locale, the more specific winning. None when no such file is found.
    pub fn load_bundle(&self, base: &str, locale_tag: &str) -> Option<std::collections::HashMap<String, String>> {
        // A bundle is named like a Java class (`com.acme.texts`) or like a file (`texts`).
        let (language, country) = locale_tag.split_once('_').unwrap_or((locale_tag, ""));
        let mut names = vec![String::new(), format!("_{language}")];
        if !country.is_empty() {
            names.push(format!("_{language}_{country}"));
        }
        let mut texts = None;
        for base in [base.to_string(), base.replace('.', "/")] {
            for suffix in &names {
                if let Ok(bytes) = self.read(&format!("{base}{suffix}.properties")) {
                    texts
                        .get_or_insert_with(std::collections::HashMap::new)
                        .extend(crate::format::message::parse_properties(&bytes));
                }
            }
            if texts.is_some() {
                break;
            }
        }
        texts
    }

    /// A resource by relative location, when there is one.
    pub(crate) fn read_resource(&self, location: &str) -> Option<Vec<u8>> {
        self.read(location).ok()
    }

    /// Every copy of a resource: the one in memory and the one in each directory that has it,
    /// as a Java class path gives every `jasperreports_extension.properties` on it.
    pub(crate) fn read_every(&self, location: &str) -> Vec<Vec<u8>> {
        if check_relative(location).is_err() {
            return Vec::new();
        }
        let mut out: Vec<Vec<u8>> = self.files.get(&normalize_name(location)).map(|d| d.to_vec()).into_iter().collect();
        for root in &self.roots {
            let path = root.join(location);
            let inside = match (path.canonicalize(), root.canonicalize()) {
                (Ok(real), Ok(real_root)) => path.is_file() && real.starts_with(&real_root),
                _ => false,
            };
            if let Some(bytes) = inside.then(|| std::fs::read(&path).ok()).flatten() {
                out.push(bytes);
            }
        }
        out
    }

    /// Reads a resource by relative location: in-memory files first, then the directories.
    fn read(&self, location: &str) -> Result<Vec<u8>> {
        check_relative(location)?;
        if let Some(data) = self.files.get(&normalize_name(location)) {
            return Ok(data.to_vec());
        }
        let path = self.resolve(location)?;
        std::fs::read(&path).map_err(|e| Error::Data(format!("`{location}`: {e}")))
    }

    /// Resolves a location string (a relative path, or a `data:` URI) to an image.
    pub fn load_location(&mut self, location: &str) -> Result<Arc<ImageData>> {
        if let Some(img) = self.by_key.get(location) {
            return Ok(img.clone());
        }
        let bytes = if let Some(data) = location.strip_prefix("data:") {
            let (_, b64) =
                data.split_once(";base64,").ok_or_else(|| Error::Data("only base64 data URIs are supported".into()))?;
            decode_base64(b64)?
        } else if location.contains("://") {
            return Err(Error::Unsupported(format!("image `{location}`: remote images are not fetched")));
        } else {
            self.read(location)?
        };
        let img = self.decode(&bytes)?;
        self.by_key.insert(location.to_string(), img.clone());
        Ok(img)
    }

    /// Loads a subreport template. A compiled `.jasper` location is resolved to the `.jrxml`
    /// source next to it (or a `.ferro` one): compiled templates are never deserialized.
    pub fn load_report(&mut self, location: &str) -> Result<Arc<crate::model::Report>> {
        if let Some(r) = self.reports.get(location) {
            return Ok(r.clone());
        }
        if location.contains("://") {
            return Err(Error::Unsupported(format!("subreport `{location}`: remote templates are not fetched")));
        }
        let (source, bytes) = match location.strip_suffix(".jasper") {
            Some(stem) => {
                let jrxml = format!("{stem}.jrxml");
                match self.read(&jrxml) {
                    Ok(b) => (jrxml, b),
                    Err(e) => {
                        let ferro = format!("{stem}.ferro");
                        match self.read(&ferro) {
                            Ok(b) => (ferro, b),
                            Err(_) => return Err(e),
                        }
                    }
                }
            }
            None => (location.to_string(), self.read(location)?),
        };
        let text = String::from_utf8(bytes).map_err(|_| Error::Data(format!("subreport `{source}` is not UTF-8")))?;
        let report = Arc::new(crate::jrxml::parse_report_with(&text, &|l| self.read(l).ok())?);
        self.reports.insert(location.to_string(), report.clone());
        Ok(report)
    }

    /// Decodes image bytes (PNG, JPEG, GIF, TIFF, WebP or SVG).
    pub fn load_bytes(&mut self, bytes: &[u8]) -> Result<Arc<ImageData>> {
        let key = format!("bytes:{:016x}:{}", fnv(bytes), bytes.len());
        if let Some(img) = self.by_key.get(&key) {
            return Ok(img.clone());
        }
        let img = self.decode(bytes)?;
        self.by_key.insert(key, img.clone());
        Ok(img)
    }

    fn resolve(&self, location: &str) -> Result<PathBuf> {
        let rel = Path::new(location);
        // Without resource directories nothing is read from disk (not even the working
        // directory): only in-memory resources are available.
        // The file must really be inside the directory: a symbolic link pointing elsewhere
        // is refused.
        for root in &self.roots {
            let path = root.join(rel);
            if !path.is_file() {
                continue;
            }
            let (Ok(real), Ok(real_root)) = (path.canonicalize(), root.canonicalize()) else { continue };
            if !real.starts_with(&real_root) {
                return Err(Error::Unsupported(format!("`{location}` links outside the resource directory and is not read")));
            }
            return Ok(path);
        }
        Err(Error::Data(format!("`{location}` not found in the resource directories")))
    }

    fn decode(&mut self, bytes: &[u8]) -> Result<Arc<ImageData>> {
        let id = self.next_id;
        self.next_id += 1;
        let img = if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
            decode_png(bytes, id)?
        } else if bytes.starts_with(&[0xFF, 0xD8]) {
            decode_jpeg(bytes, id)?
        } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            decode_gif(bytes, id)?
        } else if is_tiff(bytes) {
            decode_tiff(bytes, id)?
        } else if is_webp(bytes) {
            decode_webp(bytes, id)?
        } else if crate::svg::sniff(bytes) {
            decode_svg(bytes, id)?
        } else {
            return Err(Error::Unsupported("image format (only PNG, JPEG, GIF, TIFF, WebP and SVG are supported)".into()));
        };
        Ok(Arc::new(img))
    }
}

fn decode_svg(bytes: &[u8], id: usize) -> Result<ImageData> {
    let svg = crate::svg::parse(bytes)?;
    let size = svg.tree.size();
    // JasperReports sizes an SVG in whole points, dropping the fraction.
    Ok(ImageData {
        id,
        width: (size.width() as u32).max(1),
        height: (size.height() as u32).max(1),
        pixels: Pixels::Svg(Arc::new(svg)),
    })
}

/// A picture inside an SVG (PNG, JPEG or GIF), with an identifier no store hands out.
pub(crate) fn decode_embedded(bytes: &[u8]) -> Result<Arc<ImageData>> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    // Half the range up: far from the ones a store counts from 0, on 32-bit targets too.
    static NEXT: AtomicUsize = AtomicUsize::new(usize::MAX / 2 + 1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let img = if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        decode_png(bytes, id)?
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        decode_jpeg(bytes, id)?
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        decode_gif(bytes, id)?
    } else {
        return Err(Error::Unsupported("picture inside an SVG".into()));
    };
    Ok(Arc::new(img))
}

pub fn decode_base64(s: &str) -> Result<Vec<u8>> {
    let clean: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    base64::engine::general_purpose::STANDARD
        .decode(clean.as_bytes())
        .map_err(|e| Error::Data(format!("invalid base64 data: {e}")))
}

fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ *b as u64).wrapping_mul(0x0100_0000_01b3))
}

/// Largest image decoded, in pixels (about 16000 × 4000; 400 MB at most while decoding).
const MAX_PIXELS: u64 = 64_000_000;

fn decode_png(bytes: &[u8], id: usize) -> Result<ImageData> {
    let mut decoder = png::Decoder::new(bytes);
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(|e| Error::Data(format!("PNG: {e}")))?;
    // The header says how big the image is before anything is decoded: refuse sizes that
    // would take more memory than any report image needs (a small file can claim billions
    // of pixels).
    let (w, h) = (reader.info().width as u64, reader.info().height as u64);
    if w * h > MAX_PIXELS || reader.output_buffer_size() as u64 > MAX_PIXELS * 8 {
        return Err(Error::Data(format!("PNG: {w}×{h} pixels is larger than the {MAX_PIXELS} pixels allowed")));
    }
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).map_err(|e| Error::Data(format!("PNG: {e}")))?;
    let buf = &buf[..info.buffer_size()];
    let (gray, has_alpha, channels) = match info.color_type {
        png::ColorType::Grayscale => (true, false, 1),
        png::ColorType::GrayscaleAlpha => (true, true, 2),
        png::ColorType::Rgb => (false, false, 3),
        png::ColorType::Rgba => (false, true, 4),
        png::ColorType::Indexed => return Err(Error::Data("PNG: unexpanded palette".into())),
    };
    let color_channels = if gray { 1 } else { 3 };
    let pixels = (info.width * info.height) as usize;
    let mut samples = Vec::with_capacity(pixels * color_channels);
    let mut alpha = if has_alpha { Some(Vec::with_capacity(pixels)) } else { None };
    for px in buf.chunks_exact(channels) {
        samples.extend_from_slice(&px[..color_channels]);
        if let Some(a) = &mut alpha {
            a.push(px[channels - 1]);
        }
    }
    // Java's ImageIO decodes gray PNGs into a linear gray color space and JasperReports
    // embeds them converted to sRGB, which brightens mid tones; do the same.
    let (samples, gray) = if gray { (linear_gray_to_srgb(&samples), false) } else { (samples, gray) };
    // A fully opaque alpha channel is dropped.
    if alpha.as_ref().is_some_and(|a| a.iter().all(|&v| v == 255)) {
        alpha = None;
    }
    Ok(ImageData { id, width: info.width, height: info.height, pixels: Pixels::Raw { samples, gray, alpha } })
}

/// The sRGB encoding of a linear value from 0 to 1, as a byte.
fn srgb_byte(l: f64) -> u8 {
    let l = l.clamp(0.0, 1.0);
    let s = if l <= 0.003_130_8 { 12.92 * l } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0).round().clamp(0.0, 255.0) as u8
}

/// The sRGB encoding of every 8-bit linear value.
fn linear_to_srgb_lut() -> Vec<u8> {
    (0..=255u32).map(|v| srgb_byte(v as f64 / 255.0)).collect()
}

/// Gray samples read as linear light, as RGB samples in sRGB.
fn linear_gray_to_srgb(gray: &[u8]) -> Vec<u8> {
    let lut = linear_to_srgb_lut();
    gray.iter()
        .flat_map(|&v| {
            let c = lut[v as usize];
            [c, c, c]
        })
        .collect()
}

/// The first picture of a GIF file, as JasperReports takes it (its other frames, for
/// animations, are not drawn). The transparent color, if there is one, becomes transparent.
fn decode_gif(bytes: &[u8], id: usize) -> Result<ImageData> {
    let bad = |what: &str| Error::Data(format!("GIF: {what}"));
    let byte = |i: usize| bytes.get(i).copied().ok_or_else(|| bad("the file ends too soon"));
    let word = |i: usize| -> Result<usize> { Ok(byte(i)? as usize | (byte(i + 1)? as usize) << 8) };
    let table = |at: usize, packed: u8| -> Result<Vec<[u8; 3]>> {
        let n = 2usize << (packed & 7);
        let raw = bytes.get(at..at + 3 * n).ok_or_else(|| bad("the color table is cut short"))?;
        Ok(raw.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect())
    };
    let screen_packed = byte(10)?;
    let mut at = 13;
    let global = if screen_packed & 0x80 != 0 {
        let t = table(at, screen_packed)?;
        at += 3 * t.len();
        Some(t)
    } else {
        None
    };
    let mut transparent = None;
    loop {
        match byte(at)? {
            // An extension: a graphic control block may name the transparent color.
            0x21 => {
                if byte(at + 1)? == 0xF9 && byte(at + 2)? >= 4 && byte(at + 3)? & 1 != 0 {
                    transparent = Some(byte(at + 6)?);
                }
                at += 2;
                loop {
                    let n = byte(at)? as usize;
                    at += 1 + n;
                    if n == 0 {
                        break;
                    }
                }
            }
            0x2C => break,
            0x3B => return Err(bad("there is no picture in it")),
            other => return Err(bad(&format!("unknown block {other:#04x}"))),
        }
    }
    let (width, height, packed) = (word(at + 5)?, word(at + 7)?, byte(at + 9)?);
    if width == 0 || height == 0 || width as u64 * height as u64 > MAX_PIXELS {
        return Err(bad(&format!("{width}×{height} pixels is not an image size that is allowed")));
    }
    at += 10;
    let local;
    let colors = if packed & 0x80 != 0 {
        local = table(at, packed)?;
        at += 3 * local.len();
        &local
    } else {
        global.as_ref().ok_or_else(|| bad("there is no color table"))?
    };
    let min_size = byte(at)?;
    if !(1..=11).contains(&min_size) {
        return Err(bad("the compressed data is not valid"));
    }
    at += 1;
    let mut data = Vec::new();
    loop {
        let n = byte(at)? as usize;
        if n == 0 {
            break;
        }
        data.extend_from_slice(bytes.get(at + 1..at + 1 + n).ok_or_else(|| bad("the compressed data is cut short"))?);
        at += 1 + n;
    }
    let indexes = lzw(&data, min_size, width * height).ok_or_else(|| bad("the compressed data is not valid"))?;
    // Interlaced rows come in four passes: every 8th from 0, every 8th from 4, every 4th
    // from 2, every 2nd from 1.
    let order: Vec<usize> = if packed & 0x40 != 0 {
        [(0, 8), (4, 8), (2, 4), (1, 2)].iter().flat_map(|&(start, step)| (start..height).step_by(step)).collect()
    } else {
        (0..height).collect()
    };
    let mut samples = vec![0u8; width * height * 3];
    let mut alpha = transparent.map(|_| vec![255u8; width * height]);
    for (source, &row) in order.iter().enumerate() {
        for x in 0..width {
            let index = indexes.get(source * width + x).copied().unwrap_or(0);
            let at = row * width + x;
            let color = colors.get(index as usize).copied().unwrap_or([0, 0, 0]);
            samples[at * 3..at * 3 + 3].copy_from_slice(&color);
            if let (Some(a), Some(t)) = (&mut alpha, transparent) {
                if index == t {
                    a[at] = 0;
                }
            }
        }
    }
    Ok(ImageData { id, width: width as u32, height: height as u32, pixels: Pixels::Raw { samples, gray: false, alpha } })
}

/// Decodes GIF's variable-length LZW into at most `limit` color indexes.
fn lzw(data: &[u8], min_size: u8, limit: usize) -> Option<Vec<u8>> {
    let clear = 1usize << min_size;
    let end = clear + 1;
    // Each code: the code before it (or none) and its last index; its length.
    let mut prefix: Vec<u16> = Vec::with_capacity(4096);
    let mut last: Vec<u8> = Vec::with_capacity(4096);
    let mut length: Vec<u16> = Vec::with_capacity(4096);
    let reset = |prefix: &mut Vec<u16>, last: &mut Vec<u8>, length: &mut Vec<u16>| {
        prefix.clear();
        last.clear();
        length.clear();
        for i in 0..clear + 2 {
            prefix.push(u16::MAX);
            last.push(i as u8);
            length.push(1);
        }
    };
    reset(&mut prefix, &mut last, &mut length);
    let mut out: Vec<u8> = Vec::with_capacity(limit);
    let (mut size, mut bits, mut held, mut pos) = (min_size as u32 + 1, 0u32, 0u32, 0usize);
    let mut previous: Option<usize> = None;
    let first_of = |code: usize, prefix: &[u16], last: &[u8]| {
        let mut c = code;
        while prefix[c] != u16::MAX {
            c = prefix[c] as usize;
        }
        last[c]
    };
    while out.len() < limit {
        while bits < size {
            let Some(&b) = data.get(pos) else { return Some(out) };
            held |= (b as u32) << bits;
            bits += 8;
            pos += 1;
        }
        let code = (held & ((1 << size) - 1)) as usize;
        held >>= size;
        bits -= size;
        if code == clear {
            reset(&mut prefix, &mut last, &mut length);
            size = min_size as u32 + 1;
            previous = None;
            continue;
        }
        if code == end {
            break;
        }
        let known = code < prefix.len();
        if let Some(p) = previous {
            if !known && code != prefix.len() {
                return None;
            }
            if prefix.len() < 4096 {
                let first = if known { first_of(code, &prefix, &last) } else { first_of(p, &prefix, &last) };
                prefix.push(p as u16);
                last.push(first);
                length.push(length[p] + 1);
                if prefix.len() == 1 << size && size < 12 {
                    size += 1;
                }
            }
        } else if !known {
            return None;
        }
        // Write the code's indexes, last first, into their place.
        let n = length[code] as usize;
        let start = out.len();
        out.resize(start + n, 0);
        let mut c = code;
        for i in (0..n).rev() {
            out[start + i] = last[c];
            c = if prefix[c] == u16::MAX { c } else { prefix[c] as usize };
        }
        previous = Some(code);
    }
    out.truncate(limit);
    Some(out)
}

/// A TIFF file: little-endian (`II`) or big-endian (`MM`), classic or BigTIFF.
fn is_tiff(bytes: &[u8]) -> bool {
    [b"II*\0", b"MM\0*", b"II+\0", b"MM\0+"].iter().any(|magic| bytes.starts_with(&magic[..]))
}

fn tiff_error(e: tiff::TiffError) -> Error {
    match e {
        tiff::TiffError::UnsupportedError(e) => Error::Unsupported(format!("TIFF: {e}")),
        tiff::TiffError::LimitsExceeded => Error::Data(format!("TIFF: the image is larger than the {MAX_PIXELS} pixels allowed")),
        e => Error::Data(format!("TIFF: {e}")),
    }
}

/// No buffer bigger than an image of the largest size allowed, in 8-bit RGBA, and the
/// decoder's own small limits on the directory's values.
fn tiff_limits() -> tiff::decoder::Limits {
    let mut limits = tiff::decoder::Limits::default();
    limits.decoding_buffer_size = (MAX_PIXELS * 4) as usize;
    limits.intermediate_buffer_size = limits.intermediate_buffer_size.min(limits.decoding_buffer_size);
    limits
}

type TiffDecoder<'a> = tiff::decoder::Decoder<std::io::Cursor<&'a [u8]>>;

fn tiff_decoder(bytes: &[u8]) -> Result<TiffDecoder<'_>> {
    Ok(tiff::decoder::Decoder::new(std::io::Cursor::new(bytes)).map_err(tiff_error)?.with_limits(tiff_limits()))
}

/// The first image of a TIFF file, as JasperReports (Java's image I/O) shows it: gray, RGB,
/// palette, CMYK or YCbCr pixels, 1 to 16 bits per sample (32 and 64-bit floating point too),
/// with the first sample after the color ones as alpha. The other images of a multi-page file
/// are not drawn.
fn decode_tiff(bytes: &[u8], id: usize) -> Result<ImageData> {
    // The decoder checks some of what it reads with assertions: a hostile file that gets past
    // the checks here must still give an error, not end the program (where panics unwind).
    std::panic::catch_unwind(|| read_tiff(bytes, id)).unwrap_or_else(|_| Err(Error::Data("TIFF: the file is not valid".into())))
}

fn read_tiff(bytes: &[u8], id: usize) -> Result<ImageData> {
    use tiff::decoder::DecodingResult;
    use tiff::tags::Tag;
    use tiff::ColorType;
    let mut decoder = tiff_decoder(bytes)?;
    match decoder.find_tag_unsigned::<u16>(Tag::Compression).map_err(tiff_error)? {
        Some(compression @ (2 | 3)) => return read_fax_tiff(&mut decoder, bytes, id, compression),
        Some(6) => return read_old_jpeg_tiff(&mut decoder, bytes, id),
        _ => {}
    }
    let photometric = decoder.find_tag_unsigned::<u16>(Tag::PhotometricInterpretation).map_err(tiff_error)?;
    // What the samples after the color ones are: 1 premultiplied alpha, 2 alpha, 0 unknown.
    let extra = decoder.find_tag_unsigned_vec::<u16>(Tag::ExtraSamples).map_err(tiff_error)?.unwrap_or_default();
    // The decoder does not read palette images, nor the extra sample of a file that does not
    // say what it is: it reads them from a copy of the file that says they are gray levels (the
    // palette's indexes) and alpha.
    let mut changes = Vec::new();
    let map = if photometric == Some(3) {
        changes.push((Tag::PhotometricInterpretation, 1));
        Some(decoder.get_tag_u16_vec(Tag::ColorMap).map_err(tiff_error)?)
    } else {
        None
    };
    if extra.first() == Some(&0) {
        changes.push((Tag::ExtraSamples, 2));
    }
    let mut copy: Option<Vec<u8>> = None;
    for (tag, value) in changes {
        match with_tag(copy.as_deref().unwrap_or(bytes), tag.to_u16(), value) {
            Some(changed) => copy = Some(changed),
            // Without the change a palette image cannot be read; the extra sample is left out.
            None if tag == Tag::PhotometricInterpretation => {
                return Err(Error::Data("TIFF: the image directory is cut short".into()))
            }
            None => {}
        }
    }
    if let Some(copy) = &copy {
        decoder = tiff_decoder(copy)?;
    }
    let unpacked = lzw_unpacked(&mut decoder, copy.as_deref().unwrap_or(bytes))?;
    if let Some(unpacked) = &unpacked {
        decoder = tiff_decoder(unpacked)?;
    }
    let (width, height) = decoder.dimensions().map_err(tiff_error)?;
    if width == 0 || height == 0 || width as u64 * height as u64 > MAX_PIXELS {
        return Err(Error::Data(format!("TIFF: {width}×{height} pixels is not an image size that is allowed")));
    }
    let color = decoder.colortype().map_err(tiff_error)?;
    let (bits, n) = (color.bit_depth(), color.num_samples() as usize);
    if !matches!(bits, 1 | 2 | 4 | 8 | 16 | 32 | 64) {
        return Err(Error::Unsupported(format!("TIFF: {bits}-bit samples")));
    }
    let planar = decoder.find_tag_unsigned::<u16>(Tag::PlanarConfiguration).map_err(tiff_error)? == Some(2);
    let mut buf = DecodingResult::U8(Vec::new());
    let layout = if planar && decoder.get_chunk_type() == tiff::decoder::ChunkType::Tile {
        read_planar_tiles(&mut decoder, &mut buf, (width, height), n, bits)?
    } else {
        decoder.read_image_to_buffer(&mut buf).map_err(tiff_error)?
    };
    let (w, h) = (width as usize, height as usize);
    let px = w * h;
    // Every sample in 8 bits; samples of fewer bits keep their level (0 to 2^bits - 1).
    let unit = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let mut values: Vec<u8> = match &buf {
        DecodingResult::U8(v) if bits < 8 => {
            if layout.planes > 1 {
                return Err(Error::Unsupported(format!("TIFF: {bits}-bit samples in separate planes")));
            }
            unpack_bits(v, w, h, n, bits).ok_or_else(|| Error::Data("TIFF: the image data is cut short".into()))?
        }
        DecodingResult::U8(v) => v.clone(),
        DecodingResult::U16(v) => v.iter().map(|&s| ((s as u32 * 255 + 32_767) / 65_535) as u8).collect(),
        DecodingResult::U32(v) => v.iter().map(|&s| (s >> 24) as u8).collect(),
        DecodingResult::F16(v) => v.iter().map(|&s| unit(f64::from(s.to_f32()))).collect(),
        DecodingResult::F32(v) => v.iter().map(|&s| unit(s as f64)).collect(),
        DecodingResult::F64(v) => v.iter().map(|&s| unit(s)).collect(),
        _ => return Err(Error::Unsupported(format!("TIFF: {bits}-bit samples of this kind"))),
    };
    if values.len() < px * n {
        return Err(Error::Data("TIFF: the image data is cut short".into()));
    }
    // Samples in separate planes (RRR… GGG… BBB…) are put back together pixel by pixel.
    if layout.planes > 1 {
        let planes = values;
        values = vec![0; px * n];
        for (p, plane) in planes.chunks_exact(px).take(n).enumerate() {
            for (i, &v) in plane.iter().enumerate() {
                values[i * n + p] = v;
            }
        }
    }
    let at = |i: usize, c: usize| values[i * n + c];
    // The first sample after the color ones is alpha, even when the file does not say what it
    // is (as Java's image I/O takes it).
    let alpha_of = |c: usize| -> Option<Vec<u8>> { Some((0..px).map(|i| at(i, c)).collect()) };
    let level = |v: u8| if bits < 8 { (v as u32 * 255 / ((1u32 << bits) - 1)) as u8 } else { v };
    // Java's image I/O reads gray samples of 8 bits and more as linear light (as it does a gray
    // PNG's), and JasperReports draws them in sRGB, which brightens mid tones; samples of fewer
    // bits come as a palette of grays and are drawn as they are.
    let gray_levels = || -> Vec<u8> {
        match &buf {
            DecodingResult::U16(v) if layout.planes == 1 => {
                let lut: Vec<u8> = (0..=65_535u32).map(|s| srgb_byte(s as f64 / 65_535.0)).collect();
                (0..px).map(|i| lut[v[i * n] as usize]).collect()
            }
            _ if bits >= 8 => {
                let lut = linear_to_srgb_lut();
                (0..px).map(|i| lut[at(i, 0) as usize]).collect()
            }
            _ => (0..px).map(|i| level(at(i, 0))).collect(),
        }
    };
    let (mut samples, gray, alpha) = match (color, &map) {
        (ColorType::Gray(_), Some(map)) => {
            let size = 1usize << bits;
            if map.len() < 3 * size {
                return Err(Error::Data("TIFF: the color map is cut short".into()));
            }
            // As Java's image I/O scales the map's 16-bit values down to 8 bits.
            let entry = |k: usize| (map[k] as u32 * 255 / 65_535) as u8;
            let mut rgb = Vec::with_capacity(px * 3);
            for &index in &values[..px] {
                let k = index as usize % size;
                rgb.extend_from_slice(&[entry(k), entry(size + k), entry(2 * size + k)]);
            }
            (rgb, false, None)
        }
        (ColorType::Gray(_) | ColorType::GrayA(_), _) => (gray_levels(), true, if n > 1 { alpha_of(1) } else { None }),
        (ColorType::Multiband { .. }, _) if matches!(photometric, Some(0 | 1)) => (gray_levels(), true, alpha_of(1)),
        (ColorType::RGB(_) | ColorType::RGBA(_), _) => {
            let rgb = (0..px).flat_map(|i| [level(at(i, 0)), level(at(i, 1)), level(at(i, 2))]).collect();
            (rgb, false, if n > 3 { alpha_of(3) } else { None })
        }
        (ColorType::CMYK(_) | ColorType::CMYKA(_), _) => {
            // As Java's image I/O turns CMYK into RGB: (1 - C)(1 - K) as linear light, in sRGB.
            let lut: Vec<u8> = (0..=65_025u32).map(|v| srgb_byte(v as f64 / 65_025.0)).collect();
            let rgb = (0..px)
                .flat_map(|i| {
                    let k = 255 - level(at(i, 3)) as usize;
                    [0, 1, 2].map(|c| lut[(255 - level(at(i, c)) as usize) * k])
                })
                .collect();
            (rgb, false, if n > 4 { alpha_of(4) } else { None })
        }
        (ColorType::YCbCr(8), _) => {
            // The JPEG (ITU-R BT.601, full range) conversion, the TIFF default.
            let rgb = (0..px)
                .flat_map(|i| {
                    let (y, cb, cr) = (at(i, 0) as f64, at(i, 1) as f64 - 128.0, at(i, 2) as f64 - 128.0);
                    [y + 1.402 * cr, y - 0.344_136 * cb - 0.714_136 * cr, y + 1.772 * cb]
                        .map(|v| v.round().clamp(0.0, 255.0) as u8)
                })
                .collect();
            (rgb, false, None)
        }
        (other, _) => return Err(Error::Unsupported(format!("TIFF: {other:?} pixels"))),
    };
    // Premultiplied color is divided back by its alpha; a fully opaque alpha is dropped.
    let alpha = alpha.filter(|a| a.iter().any(|&v| v != 255));
    if let (Some(a), Some(1)) = (&alpha, extra.first()) {
        let channels = if gray { 1 } else { 3 };
        for (px, &a) in samples.chunks_exact_mut(channels).zip(a) {
            for c in px {
                *c = if a == 0 { 0 } else { ((*c as u32 * 255 + a as u32 / 2) / a as u32).min(255) as u8 };
            }
        }
    }
    Ok(ImageData { id, width, height, pixels: Pixels::Raw { samples, gray, alpha } })
}

/// A copy of an LZW-compressed TIFF file whose strips or tiles are decompressed here, each in
/// one piece, and stored uncompressed (the decoder still undoes the predictor, of differences
/// or of floating point). The decoder (tiff 0.11.3) decompresses LZW data in pieces as it reads
/// it: a row at a time where tiles overhang the image's right edge or the image is more than
/// one tile wide. Near the end of a strip or tile, where the codes left are all read already,
/// its LZW decoder (weezl 0.1.12) can answer a call for such a piece that it made no progress
/// even when it decoded some, and the crate gives up: the file was refused with "no lzw end
/// code found". None when the image is not LZW-compressed, or when a strip or tile is not where
/// the directory says, would take more than the decoder's buffer limit decompressed, or does
/// not decompress to the size it should have: the decoder then reads the file itself, as before
/// (and refuses what is broken with its own error).
fn lzw_unpacked(decoder: &mut TiffDecoder<'_>, bytes: &[u8]) -> Result<Option<Vec<u8>>> {
    use tiff::decoder::ChunkType;
    use tiff::tags::Tag;
    if decoder.find_tag_unsigned::<u16>(Tag::Compression).map_err(tiff_error)? != Some(5) {
        return Ok(None);
    }
    let tiled = decoder.get_chunk_type() == ChunkType::Tile;
    let (offsets_tag, counts_tag) =
        if tiled { (Tag::TileOffsets, Tag::TileByteCounts) } else { (Tag::StripOffsets, Tag::StripByteCounts) };
    // The decoder checked that there are as many offsets and counts as strips or tiles.
    let offsets = decoder.get_tag_u64_vec(offsets_tag).map_err(tiff_error)?;
    let counts = decoder.get_tag_u64_vec(counts_tag).map_err(tiff_error)?;
    let bits = decoder.find_tag_unsigned_vec::<u16>(Tag::BitsPerSample).map_err(tiff_error)?;
    let bits = bits.and_then(|b| b.first().copied()).unwrap_or(1) as u64;
    let samples = decoder.find_tag_unsigned::<u16>(Tag::SamplesPerPixel).map_err(tiff_error)?.unwrap_or(1) as u64;
    let planar = decoder.find_tag_unsigned::<u16>(Tag::PlanarConfiguration).map_err(tiff_error)? == Some(2);
    let (width, height) = decoder.dimensions().map_err(tiff_error)?;
    let (cw, ch) = decoder.chunk_dimensions();
    if cw == 0 || ch == 0 {
        return Ok(None);
    }
    // A row of a strip or tile holds a whole number of bytes; a tile holds all its rows, even
    // those below the image, and the bottom strip only the image's.
    let row = (cw as u64 * if planar { 1 } else { samples } * bits).div_ceil(8);
    let per_plane = if tiled { width.div_ceil(cw) as u64 * height.div_ceil(ch) as u64 } else { height.div_ceil(ch) as u64 };
    let rows = |i: usize| if tiled { ch as u64 } else { (ch as u64).min(height as u64 - i as u64 % per_plane * ch as u64) };
    let sizes: Vec<u64> = (0..offsets.len()).map(|i| row * rows(i)).collect();
    let total = sizes.iter().try_fold(0u64, |sum, &s| sum.checked_add(s));
    if total.is_none_or(|t| t > tiff_limits().decoding_buffer_size as u64) {
        return Ok(None);
    }
    let mut copy = bytes.to_vec();
    let mut places = Vec::with_capacity(offsets.len());
    for ((&at, &len), &size) in offsets.iter().zip(&counts).zip(&sizes) {
        let data = usize::try_from(at).ok().zip(usize::try_from(len).ok());
        let Some(data) = data.and_then(|(at, len)| bytes.get(at..at.checked_add(len)?)) else {
            return Ok(None);
        };
        copy.resize(copy.len().next_multiple_of(2), 0);
        let start = copy.len();
        places.push(start as u64);
        copy.resize(start + size as usize, 0);
        if lzw_decompress(data, &mut copy[start..]).is_none() {
            return Ok(None);
        }
    }
    copy.resize(copy.len().next_multiple_of(2), 0);
    let changed = (|| {
        let dir = TiffDirectory::read(&copy)?;
        let (offsets_entry, counts_entry) = (dir.entry(&copy, offsets_tag.to_u16())?, dir.entry(&copy, counts_tag.to_u16())?);
        // Offsets past 4 GB do not fit a classic TIFF.
        dir.put_numbers(&mut copy, offsets_entry, &places)?;
        dir.put_numbers(&mut copy, counts_entry, &sizes)?;
        set_tag(&mut copy, Tag::Compression.to_u16(), 1)
    })();
    Ok(changed.map(|_| copy))
}

/// The LZW data of a strip or tile, decompressed into `out`: as much as fills it (the rest of
/// the data is not read). None when the data is not LZW or ends before `out` is full.
fn lzw_decompress(data: &[u8], out: &mut [u8]) -> Option<()> {
    let mut lzw = weezl::decode::Configuration::with_tiff_size_switch(weezl::BitOrder::Msb, 8).build();
    let (mut read, mut filled) = (0, 0);
    // Decoding stops at a clear code and goes on in the next call; a call that reads nothing
    // and writes nothing twice in a row has nothing left to decode.
    let mut idle = 0;
    while filled < out.len() && idle < 2 {
        let step = lzw.decode_bytes(&data[read..], &mut out[filled..]);
        read += step.consumed_in;
        filled += step.consumed_out;
        match step.status.ok()? {
            weezl::LzwStatus::Done => break,
            _ => idle = if step.consumed_in + step.consumed_out == 0 { idle + 1 } else { 0 },
        }
    }
    (filled == out.len()).then_some(())
}

/// The samples of a tiled image whose colors are each in their own plane, read tile by tile
/// into `buf`, plane after plane. The decoder (0.11) reads the whole image wrong when the tiles
/// overhang the image's bottom edge: it takes the bottom tiles of the second and later planes
/// for whole tiles and stops on an assertion. The tiles hold whole rows in the file, so each is
/// read as the decoder sizes it and only the rows and columns inside the image are kept.
fn read_planar_tiles(
    decoder: &mut TiffDecoder<'_>,
    buf: &mut tiff::decoder::DecodingResult,
    (width, height): (u32, u32),
    n: usize,
    bits: u8,
) -> Result<tiff::decoder::BufferLayoutPreference> {
    if bits < 8 {
        return Err(Error::Unsupported(format!("TIFF: {bits}-bit samples in separate planes")));
    }
    let short = || Error::Data("TIFF: the image data is cut short".into());
    let limits = tiff_limits();
    let layout = decoder.image_buffer_layout().map_err(tiff_error)?;
    let size = bits as usize / 8;
    let (w, h) = (width as usize, height as usize);
    let plane = w * h * size;
    if layout.planes != n || layout.complete_len < plane * n {
        return Err(Error::Data("TIFF: the color planes do not match the samples per pixel".into()));
    }
    buf.resize_to(&layout, &limits).map_err(tiff_error)?;
    let (tw, th) = decoder.chunk_dimensions();
    let (tw, th) = (tw as usize, th as usize);
    if tw == 0 || th == 0 {
        return Err(Error::Data("TIFF: tiles of no size".into()));
    }
    let across = w.div_ceil(tw);
    let per_plane = across * h.div_ceil(th);
    if (decoder.tile_count().map_err(tiff_error)? as usize) < per_plane * n {
        return Err(short());
    }
    let mut whole = buf.as_buffer(0);
    let out = whole.as_bytes_mut();
    let mut tile = Vec::new();
    for p in 0..n {
        for t in 0..per_plane {
            let chunk = u32::try_from(p * per_plane + t).map_err(|_| short())?;
            let tile_layout = decoder.image_chunk_buffer_layout(chunk).map_err(tiff_error)?;
            if tile_layout.len > limits.decoding_buffer_size {
                return Err(tiff_error(tiff::TiffError::LimitsExceeded));
            }
            tile.clear();
            tile.resize(tile_layout.len, 0);
            decoder.read_chunk_bytes(chunk, &mut tile).map_err(tiff_error)?;
            let stride = tile_layout.row_stride.map_or(0, |s| s.get());
            let (x, y) = (t % across * tw, t / across * th);
            let cols = tw.min(w - x) * size;
            for r in 0..th.min(h - y) {
                let from = tile.get(r * stride..r * stride + cols).ok_or_else(short)?;
                let at = p * plane + ((y + r) * w + x) * size;
                out.get_mut(at..at + cols).ok_or_else(short)?.copy_from_slice(from);
            }
        }
    }
    Ok(layout)
}

/// A TIFF compressed as CCITT fax by modified Huffman runs (compression 2) or Group 3 (T.4,
/// compression 3, one or two-dimensional coding), which the `tiff` crate does not read: its
/// strips decoded here with the code tables of the `fax` crate. 1-bit gray, as Java's image I/O
/// reads it: the white runs of the code are 0 bits, white or black by the photometric
/// interpretation.
fn read_fax_tiff(decoder: &mut TiffDecoder<'_>, bytes: &[u8], id: usize, compression: u16) -> Result<ImageData> {
    use tiff::tags::Tag;
    let bad = || Error::Data("TIFF: the fax data is not valid".into());
    let (width, height) = decoder.dimensions().map_err(tiff_error)?;
    if width == 0 || height == 0 || width as u64 * height as u64 > MAX_PIXELS {
        return Err(Error::Data(format!("TIFF: {width}×{height} pixels is not an image size that is allowed")));
    }
    let width = u16::try_from(width).map_err(|_| Error::Unsupported(format!("TIFF: fax pages {width} pixels wide")))?;
    let tag = |decoder: &mut TiffDecoder<'_>, tag: Tag| decoder.find_tag_unsigned::<u32>(tag).map_err(tiff_error);
    if tag(decoder, Tag::BitsPerSample)?.unwrap_or(1) != 1 || tag(decoder, Tag::SamplesPerPixel)?.unwrap_or(1) != 1 {
        return Err(Error::Data("TIFF: fax pages have one 1-bit sample per pixel".into()));
    }
    if decoder.get_chunk_type() != tiff::decoder::ChunkType::Strip {
        return Err(Error::Unsupported("TIFF: fax-compressed tiles".into()));
    }
    // 0 bits are white for WhiteIsZero (the fax default), black for BlackIsZero.
    let zero = match tag(decoder, Tag::PhotometricInterpretation)?.unwrap_or(0) {
        0 => 255,
        1 => 0,
        other => return Err(Error::Unsupported(format!("TIFF: fax pages of photometric interpretation {other}"))),
    };
    // T4Options: bit 0 two-dimensional coding, bit 1 uncompressed mode, bit 2 EOLs byte-aligned
    // (read whether it is set or not).
    let options = if compression == 3 { tag(decoder, Tag::from_u16_exhaustive(292))?.unwrap_or(0) } else { 0 };
    if options & 2 != 0 {
        return Err(Error::Unsupported("TIFF: fax pages with uncompressed mode".into()));
    }
    let coding = match compression {
        2 => FaxCoding::Rle,
        _ => FaxCoding::T4 { two_d: options & 1 != 0 },
    };
    let lsb_first = tag(decoder, Tag::FillOrder)? == Some(2);
    let rows_per_strip = tag(decoder, Tag::RowsPerStrip)?.unwrap_or(u32::MAX).clamp(1, height) as usize;
    let offsets = decoder.find_tag_unsigned_vec::<u64>(Tag::StripOffsets).map_err(tiff_error)?.unwrap_or_default();
    let counts = decoder.find_tag_unsigned_vec::<u64>(Tag::StripByteCounts).map_err(tiff_error)?.unwrap_or_default();
    let (w, h) = (width as usize, height as usize);
    let strips = h.div_ceil(rows_per_strip);
    if offsets.len() < strips || counts.len() < strips {
        return Err(Error::Data("TIFF: the image data is cut short".into()));
    }
    // Grown row by row: a few bytes of a hostile file can claim a large image.
    let mut samples = Vec::new();
    let mut data = Vec::new();
    for s in 0..strips {
        let start = usize::try_from(offsets[s]).map_err(|_| bad())?;
        let len = usize::try_from(counts[s]).map_err(|_| bad())?;
        let strip = bytes
            .get(start..start.checked_add(len).ok_or_else(bad)?)
            .ok_or_else(|| Error::Data("TIFF: the image data is cut short".into()))?;
        data.clear();
        data.extend(strip.iter().map(|&b| if lsb_first { b.reverse_bits() } else { b }));
        // The code tables look a few bits ahead: zeros after the end let the last code be read.
        data.extend_from_slice(&[0; 4]);
        let rows = rows_per_strip.min(h - s * rows_per_strip);
        decode_fax(&data, width, rows, coding, |line| {
            let mut color = zero;
            let mut x = 0;
            for &p in line {
                samples.extend(std::iter::repeat_n(color, p as usize - x));
                x = p as usize;
                color = 255 - color;
            }
            samples.extend(std::iter::repeat_n(color, w - x));
        })
        .ok_or_else(bad)?;
    }
    Ok(ImageData { id, width: width as u32, height, pixels: Pixels::Raw { samples, gray: true, alpha: None } })
}

#[derive(Clone, Copy)]
enum FaxCoding {
    /// Modified Huffman runs, each row starting on a byte (TIFF compression 2).
    Rle,
    /// T.4: rows after an end-of-line code, each one coded alone (one-dimensional) or, when
    /// `two_d`, after a bit that says whether it is coded against the row above.
    T4 { two_d: bool },
}

/// `rows` rows of fax-coded `data`, each given to `row` as the positions where the color
/// changes (white first), increasing and inside the row. None when the data is not valid.
fn decode_fax(data: &[u8], width: u16, rows: usize, coding: FaxCoding, mut row: impl FnMut(&[u16])) -> Option<()> {
    use fax::BitReader;
    let mut reader = fax::slice_reader(data);
    let (mut above, mut line) = (Vec::new(), Vec::new());
    for _ in 0..rows {
        match coding {
            FaxCoding::Rle => {
                fax_row(&mut reader, width, &mut line)?;
                let rest = reader.bits_to_byte_boundary();
                reader.consume(rest).ok()?;
            }
            FaxCoding::T4 { two_d } => {
                // An end-of-line code (eleven 0 bits and a 1) and the fill bits before it, which
                // no run code begins with.
                if reader.peek(11)? == 0 {
                    while reader.peek(1)? == 0 {
                        reader.consume(1).ok()?;
                    }
                    reader.consume(1).ok()?;
                }
                let one_d = !two_d || {
                    let bit = reader.peek(1)?;
                    reader.consume(1).ok()?;
                    bit == 1
                };
                if one_d {
                    fax_row(&mut reader, width, &mut line)?;
                } else {
                    fax_row_2d(&mut reader, width, &above, &mut line)?;
                }
            }
        }
        row(&line);
        std::mem::swap(&mut above, &mut line);
    }
    Some(())
}

/// A color change at `p` (none at the row's end); a change where the last one was cancels it
/// (a run of no pixels).
fn fax_change(line: &mut Vec<u16>, p: u32, width: u16) {
    if p >= width as u32 {
        return;
    }
    if line.last() == Some(&(p as u16)) {
        line.pop();
    } else {
        line.push(p as u16);
    }
}

/// A run of white or black: make-up codes (multiples of 64) and a terminating code.
fn fax_run(reader: &mut impl fax::BitReader, white: bool) -> Option<u32> {
    let mut sum = 0u32;
    loop {
        let n = if white { fax::maps::white::decode(reader)? } else { fax::maps::black::decode(reader)? } as u32;
        sum += n;
        if n < 64 {
            return Some(sum);
        }
        if sum > u16::MAX as u32 {
            return None;
        }
    }
}

/// A row coded alone: runs of white and black in turn, from white.
fn fax_row(reader: &mut impl fax::BitReader, width: u16, line: &mut Vec<u16>) -> Option<()> {
    line.clear();
    let (mut a0, mut white) = (0u32, true);
    while a0 < width as u32 {
        a0 += fax_run(reader, white)?;
        if a0 > width as u32 {
            return None;
        }
        fax_change(line, a0, width);
        white = !white;
    }
    Some(())
}

/// A row coded against the row above (`above`, its color changes): T.4's two-dimensional
/// coding, as Group 4 codes every row.
fn fax_row_2d(reader: &mut impl fax::BitReader, width: u16, above: &[u16], line: &mut Vec<u16>) -> Option<()> {
    use fax::maps::Mode;
    line.clear();
    let w = width as i64;
    // a0 starts on an imaginary white pixel before the row.
    let (mut a0, mut white) = (-1i64, true);
    while a0 < w {
        // b1: the first change of the row above after a0 to the color opposite a0's (changes at
        // even places turn black), b2 the next one.
        let mut i = above.partition_point(|&p| p as i64 <= a0);
        if (i % 2 == 0) != white {
            i += 1;
        }
        let b1 = above.get(i).map_or(w, |&p| p as i64);
        let b2 = above.get(i + 1).map_or(w, |&p| p as i64);
        match fax::maps::mode::decode(reader)? {
            Mode::Pass => a0 = b2,
            Mode::Horizontal => {
                let a1 = a0.max(0) + fax_run(reader, white)? as i64;
                let a2 = a1 + fax_run(reader, !white)? as i64;
                if a2 > w {
                    return None;
                }
                fax_change(line, a1 as u32, width);
                fax_change(line, a2 as u32, width);
                a0 = a2;
            }
            Mode::Vertical(d) => {
                let a1 = b1 + d as i64;
                if a1 < a0.max(0) || a1 > w {
                    return None;
                }
                fax_change(line, a1 as u32, width);
                white = !white;
                a0 = a1;
            }
            Mode::Extension | Mode::EOF => return None,
        }
    }
    Some(())
}

/// A TIFF compressed with old-style JPEG (compression 6), which the `tiff` crate does not read:
/// as one JPEG stream for the whole image (named by JPEGInterchangeFormat), or as strips of
/// scan data whose tables are in the directory (JPEGQTables, JPEGDCTables, JPEGACTables), each
/// strip given the headers of a baseline JPEG here. Gray or YCbCr.
fn read_old_jpeg_tiff(decoder: &mut TiffDecoder<'_>, bytes: &[u8], id: usize) -> Result<ImageData> {
    use tiff::tags::Tag;
    let short = || Error::Data("TIFF: the image data is cut short".into());
    let (width, height) = decoder.dimensions().map_err(tiff_error)?;
    if width == 0
        || height == 0
        || width as u64 * height as u64 > MAX_PIXELS
        || width > u16::MAX as u32
        || height > u16::MAX as u32
    {
        return Err(Error::Data(format!("TIFF: {width}×{height} pixels is not an image size that is allowed")));
    }
    if decoder.get_chunk_type() != tiff::decoder::ChunkType::Strip {
        return Err(Error::Unsupported("TIFF: old-style JPEG tiles".into()));
    }
    let tag = |decoder: &mut TiffDecoder<'_>, tag: u16| {
        decoder.find_tag_unsigned::<u32>(Tag::from_u16_exhaustive(tag)).map_err(tiff_error)
    };
    let list = |decoder: &mut TiffDecoder<'_>, tag: u16| {
        decoder.find_tag_unsigned_vec::<u64>(Tag::from_u16_exhaustive(tag)).map_err(tiff_error).map(Option::unwrap_or_default)
    };
    let components: usize = match (tag(decoder, 262)?, tag(decoder, 277)?.unwrap_or(1)) {
        (Some(1), 1) => 1,
        (Some(6) | None, 3) => 3,
        (p, n) => {
            return Err(Error::Unsupported(format!(
                "TIFF: old-style JPEG with {n} samples of photometric interpretation {}",
                p.unwrap_or(0)
            )))
        }
    };
    let (w, h) = (width as usize, height as usize);
    let mut samples = Vec::new();
    if let Some(at) = tag(decoder, 513)? {
        // One JPEG stream for the whole image.
        let at = at as usize;
        let len = tag(decoder, 514)?.map_or(bytes.len().saturating_sub(at), |n| n as usize);
        let stream = bytes.get(at..at.checked_add(len).ok_or_else(short)?).ok_or_else(short)?;
        let (jw, jh, pixels) = decode_jpeg_samples(stream, components)?;
        if jw != w || jh < h {
            return Err(Error::Unsupported("TIFF: old-style JPEG whose stream is not the whole image".into()));
        }
        samples.extend_from_slice(&pixels[..w * h * components]);
    } else {
        if tag(decoder, 512)?.unwrap_or(1) != 1 {
            return Err(Error::Unsupported("TIFF: old-style lossless JPEG".into()));
        }
        let (q, dc, ac) = (list(decoder, 519)?, list(decoder, 520)?, list(decoder, 521)?);
        if q.len() < components || dc.len() < components || ac.len() < components {
            return Err(Error::Data("TIFF: the old-style JPEG tables are missing".into()));
        }
        let (sh, sv) = if components == 3 {
            match list(decoder, 530)?.as_slice() {
                [] => (2, 2),
                [h, v, ..] if matches!(h, 1 | 2 | 4) && matches!(v, 1 | 2 | 4) => (*h as u8, *v as u8),
                _ => return Err(Error::Data("TIFF: the YCbCr subsampling is not valid".into())),
            }
        } else {
            (1, 1)
        };
        let restart = tag(decoder, 515)?.unwrap_or(0);
        // The headers every strip shares: quantization and Huffman tables, the restart interval.
        let mut tables = Vec::new();
        for i in 0..components {
            let at = q[i] as usize;
            let table = bytes.get(at..at.checked_add(64).ok_or_else(short)?).ok_or_else(short)?;
            tables.extend_from_slice(&[0xFF, 0xDB, 0, 67, i as u8]);
            tables.extend_from_slice(table);
            for (class, offsets) in [(0u8, &dc), (1, &ac)] {
                let at = offsets[i] as usize;
                let counts = bytes.get(at..at.checked_add(16).ok_or_else(short)?).ok_or_else(short)?;
                let n = counts.iter().map(|&c| c as usize).sum::<usize>();
                if n > 256 {
                    return Err(Error::Data("TIFF: an old-style JPEG Huffman table is not valid".into()));
                }
                let table = bytes.get(at..at + 16 + n).ok_or_else(short)?;
                tables.extend_from_slice(&[0xFF, 0xC4]);
                tables.extend_from_slice(&(19 + n as u16).to_be_bytes());
                tables.push(class << 4 | i as u8);
                tables.extend_from_slice(table);
            }
        }
        if restart > 0 {
            tables.extend_from_slice(&[0xFF, 0xDD, 0, 4]);
            tables.extend_from_slice(&(restart.min(u16::MAX as u32) as u16).to_be_bytes());
        }
        let rows_per_strip = tag(decoder, 278)?.unwrap_or(u32::MAX).clamp(1, height) as usize;
        let (offsets, counts) = (list(decoder, 273)?, list(decoder, 279)?);
        let strips = h.div_ceil(rows_per_strip);
        if offsets.len() < strips || counts.len() < strips {
            return Err(short());
        }
        let mut stream = Vec::new();
        for s in 0..strips {
            let rows = rows_per_strip.min(h - s * rows_per_strip);
            let at = usize::try_from(offsets[s]).map_err(|_| short())?;
            let len = usize::try_from(counts[s]).map_err(|_| short())?;
            let data = bytes.get(at..at.checked_add(len).ok_or_else(short)?).ok_or_else(short)?;
            stream.clear();
            stream.extend_from_slice(&[0xFF, 0xD8]);
            stream.extend_from_slice(&tables);
            // A baseline frame of the strip's rows, and a scan of every component.
            stream.extend_from_slice(&[0xFF, 0xC0]);
            stream.extend_from_slice(&(8 + 3 * components as u16).to_be_bytes());
            stream.push(8);
            stream.extend_from_slice(&(rows as u16).to_be_bytes());
            stream.extend_from_slice(&(w as u16).to_be_bytes());
            stream.push(components as u8);
            for i in 0..components {
                let sampling = if i == 0 { sh << 4 | sv } else { 0x11 };
                stream.extend_from_slice(&[i as u8 + 1, sampling, i as u8]);
            }
            stream.extend_from_slice(&[0xFF, 0xDA]);
            stream.extend_from_slice(&(6 + 2 * components as u16).to_be_bytes());
            stream.push(components as u8);
            for i in 0..components {
                stream.extend_from_slice(&[i as u8 + 1, (i as u8) << 4 | i as u8]);
            }
            stream.extend_from_slice(&[0, 63, 0]);
            stream.extend_from_slice(data);
            stream.extend_from_slice(&[0xFF, 0xD9]);
            let (jw, jh, pixels) = decode_jpeg_samples(&stream, components)?;
            if jw != w || jh != rows {
                return Err(Error::Data("TIFF: an old-style JPEG strip is not valid".into()));
            }
            samples.extend_from_slice(&pixels);
        }
    }
    let samples = if components == 1 {
        // As other gray TIFFs of 8 bits: linear light, drawn in sRGB.
        let lut = linear_to_srgb_lut();
        samples.iter().map(|&v| lut[v as usize]).collect()
    } else {
        samples
    };
    Ok(ImageData { id, width, height, pixels: Pixels::Raw { samples, gray: components == 1, alpha: None } })
}

/// The width, height and samples (gray or RGB, as `components` says) of a JPEG stream.
fn decode_jpeg_samples(stream: &[u8], components: usize) -> Result<(usize, usize, Vec<u8>)> {
    use zune_jpeg::zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
    let bad = |e: zune_jpeg::errors::DecodeErrors| Error::Data(format!("TIFF: the JPEG data is not valid ({e})"));
    let out = if components == 1 { ColorSpace::Luma } else { ColorSpace::RGB };
    let side = MAX_PIXELS.min(u16::MAX as u64) as usize;
    let options = DecoderOptions::default().set_max_width(side).set_max_height(side).jpeg_set_out_colorspace(out);
    let mut jpeg = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(stream), options);
    jpeg.decode_headers().map_err(bad)?;
    let (w, h) = jpeg.dimensions().ok_or_else(|| Error::Data("TIFF: the JPEG data is not valid".into()))?;
    if w as u64 * h as u64 > MAX_PIXELS {
        return Err(Error::Data(format!("TIFF: the image is larger than the {MAX_PIXELS} pixels allowed")));
    }
    let pixels = jpeg.decode().map_err(bad)?;
    if pixels.len() < w * h * components {
        return Err(Error::Data("TIFF: the JPEG data is cut short".into()));
    }
    Ok((w, h, pixels))
}

/// Samples of 1, 2 or 4 bits, each row starting on a new byte, one to a byte.
fn unpack_bits(data: &[u8], w: usize, h: usize, n: usize, bits: u8) -> Option<Vec<u8>> {
    let per_row = w * n;
    let row_bytes = (per_row * bits as usize).div_ceil(8);
    if data.len() < row_bytes * h {
        return None;
    }
    let mask = (1u16 << bits) - 1;
    let mut out = Vec::with_capacity(per_row * h);
    for row in data.chunks_exact(row_bytes).take(h) {
        for s in 0..per_row {
            let bit = s * bits as usize;
            let shift = 8 - bits as usize - bit % 8;
            out.push(((row[bit / 8] as u16 >> shift) & mask) as u8);
        }
    }
    Some(out)
}

/// A copy of a TIFF file where the first value of a tag of its first image (a 16 or 32-bit
/// number held in the directory itself) is `value`. None when there is no such value.
fn with_tag(bytes: &[u8], tag: u16, value: u16) -> Option<Vec<u8>> {
    let mut copy = bytes.to_vec();
    set_tag(&mut copy, tag, value)?;
    Some(copy)
}

/// Makes the first value of a tag of the first image (a 16 or 32-bit number held in the
/// directory itself) `value`. None, with nothing changed, when there is no such value.
fn set_tag(bytes: &mut [u8], tag: u16, value: u16) -> Option<()> {
    let dir = TiffDirectory::read(bytes)?;
    let entry = dir.entry(bytes, tag)?;
    let width = match dir.number(bytes, entry + 2, 2)? {
        3 => 2,
        4 => 4,
        _ => return None,
    };
    // Values that do not fit in the entry are elsewhere in the file: not changed.
    if dir.number(bytes, entry + 4, dir.word)?.checked_mul(width as u64)? > dir.word as u64 {
        return None;
    }
    dir.put(bytes, entry + 4 + dir.word, width, value as u64)
}

/// Where the entries of the first image directory of a TIFF file are, to change some of them.
struct TiffDirectory {
    little: bool,
    /// The size of an entry's count and value: 4 bytes in classic TIFF, 8 in BigTIFF.
    word: usize,
    /// The entries: how many, and where the first starts.
    count: u64,
    first: usize,
}

impl TiffDirectory {
    fn read(bytes: &[u8]) -> Option<TiffDirectory> {
        let little = match bytes.get(..2)? {
            b"II" => true,
            b"MM" => false,
            _ => return None,
        };
        let mut dir = TiffDirectory { little, word: 4, count: 0, first: 0 };
        // Classic TIFF: 2-byte entry count, 12-byte entries with a 4-byte value; BigTIFF:
        // 8-byte count, 20-byte entries with an 8-byte value.
        if dir.number(bytes, 2, 2)? == 43 {
            dir.word = 8;
            let ifd = usize::try_from(dir.number(bytes, 8, 8)?).ok()?;
            (dir.count, dir.first) = (dir.number(bytes, ifd, 8)?, ifd.checked_add(8)?);
        } else {
            let ifd = dir.number(bytes, 4, 4)? as usize;
            (dir.count, dir.first) = (dir.number(bytes, ifd, 2)?, ifd.checked_add(2)?);
        }
        Some(dir)
    }

    /// Where the first entry of a tag starts.
    fn entry(&self, bytes: &[u8], tag: u16) -> Option<usize> {
        let mut entry = self.first;
        for _ in 0..self.count {
            if self.number(bytes, entry, 2)? == tag as u64 {
                return Some(entry);
            }
            entry = entry.checked_add(4 + 2 * self.word)?;
        }
        None
    }

    /// The number of `len` bytes at `at`, in the file's byte order.
    fn number(&self, bytes: &[u8], at: usize, len: usize) -> Option<u64> {
        let b = bytes.get(at..at.checked_add(len)?)?;
        let order: Box<dyn Iterator<Item = &u8>> = if self.little { Box::new(b.iter().rev()) } else { Box::new(b.iter()) };
        Some(order.fold(0u64, |v, &byte| v << 8 | byte as u64))
    }

    /// Writes `value` in `len` bytes at `at`, in the file's byte order. None, with nothing
    /// written, when the place is outside the file or the value does not fit.
    fn put(&self, bytes: &mut [u8], at: usize, len: usize, value: u64) -> Option<()> {
        if len < 8 && value >> (8 * len) != 0 {
            return None;
        }
        let mut new = value.to_be_bytes()[8 - len..].to_vec();
        if self.little {
            new.reverse();
        }
        bytes.get_mut(at..at.checked_add(len)?)?.copy_from_slice(&new);
        Some(())
    }

    /// Makes an entry hold `values` as 32-bit numbers (64-bit in BigTIFF), in the entry itself
    /// when there is one, or else at `elsewhere` in the file, where they are written.
    fn put_numbers(&self, bytes: &mut Vec<u8>, entry: usize, values: &[u64]) -> Option<()> {
        let kind = if self.word == 8 { 16 } else { 4 };
        let at = if values.len() == 1 {
            entry + 4 + self.word
        } else {
            let at = bytes.len();
            self.put(bytes, entry + 4 + self.word, self.word, at as u64)?;
            bytes.resize(at.checked_add(values.len().checked_mul(self.word)?)?, 0);
            at
        };
        for (i, &v) in values.iter().enumerate() {
            self.put(bytes, at + i * self.word, self.word, v)?;
        }
        self.put(bytes, entry + 2, 2, kind)?;
        self.put(bytes, entry + 4, self.word, values.len() as u64)
    }
}

/// A WebP file: a RIFF container whose form type is `WEBP`.
fn is_webp(bytes: &[u8]) -> bool {
    bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP"
}

fn webp_error(e: image_webp::DecodingError) -> Error {
    use image_webp::DecodingError as E;
    match e {
        E::UnsupportedFeature(what) => Error::Unsupported(format!("WebP: {what}")),
        E::ImageTooLarge | E::MemoryLimitExceeded => {
            Error::Data(format!("WebP: the image is larger than the {MAX_PIXELS} pixels allowed"))
        }
        E::IoError(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Error::Data("WebP: the file is cut short".into()),
        e => Error::Data(format!("WebP: {e}")),
    }
}

/// A WebP picture, lossy or lossless, with its alpha channel; of an animation, its first frame
/// (drawn on a transparent canvas of the animation's size, at the frame's place), as
/// JasperReports takes the first image of a file.
fn decode_webp(bytes: &[u8], id: usize) -> Result<ImageData> {
    // A hostile file that gets past the decoder's checks must still give an error, not end the
    // program (where panics unwind).
    std::panic::catch_unwind(|| read_webp(bytes, id)).unwrap_or_else(|_| Err(Error::Data("WebP: the file is not valid".into())))
}

fn read_webp(bytes: &[u8], id: usize) -> Result<ImageData> {
    let mut decoder = image_webp::WebPDecoder::new(std::io::Cursor::new(bytes)).map_err(webp_error)?;
    // The header gives the size before anything is decoded: refuse sizes larger than any report
    // image needs, and keep the decoder's own buffers within an RGBA image of the largest size.
    let (width, height) = decoder.dimensions();
    if width == 0 || height == 0 || width as u64 * height as u64 > MAX_PIXELS {
        return Err(Error::Data(format!("WebP: {width}×{height} pixels is not an image size that is allowed")));
    }
    decoder.set_memory_limit((MAX_PIXELS * 4) as usize);
    let size = decoder.output_buffer_size().ok_or_else(|| webp_error(image_webp::DecodingError::ImageTooLarge))?;
    let mut buf = vec![0; size];
    decoder.read_image(&mut buf).map_err(webp_error)?;
    let px = width as usize * height as usize;
    let (samples, alpha) = if decoder.has_alpha() {
        let mut samples = Vec::with_capacity(px * 3);
        let mut alpha = Vec::with_capacity(px);
        for p in buf.chunks_exact(4) {
            samples.extend_from_slice(&p[..3]);
            alpha.push(p[3]);
        }
        (samples, Some(alpha))
    } else {
        (buf, None)
    };
    // A fully opaque alpha channel is dropped.
    let alpha = alpha.filter(|a| a.iter().any(|&v| v != 255));
    Ok(ImageData { id, width, height, pixels: Pixels::Raw { samples, gray: false, alpha } })
}

fn decode_jpeg(bytes: &[u8], id: usize) -> Result<ImageData> {
    // Walk the markers up to the first start-of-frame to read the dimensions.
    let mut i = 2;
    while i + 4 <= bytes.len() {
        if bytes[i] != 0xFF {
            i += 1;
            continue;
        }
        let marker = bytes[i + 1];
        if marker == 0xD8 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            i += 2;
            continue;
        }
        let len = u16::from_be_bytes([bytes[i + 2], bytes[i + 3]]) as usize;
        let is_sof = matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC);
        if is_sof && i + 9 < bytes.len() {
            let height = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
            let width = u16::from_be_bytes([bytes[i + 7], bytes[i + 8]]) as u32;
            let components = bytes[i + 9];
            return Ok(ImageData { id, width, height, pixels: Pixels::Jpeg { data: bytes.to_vec(), components } });
        }
        i += 2 + len;
    }
    Err(Error::Data("JPEG: no frame header found".into()))
}

/// Refuses absolute paths and paths that climb out of the resource directories.
fn check_relative(location: &str) -> Result<()> {
    let rel = Path::new(location);
    let escapes = rel.is_absolute()
        || location.starts_with('/')
        || location.starts_with('\\')
        || rel.components().any(|c| matches!(c, Component::ParentDir | Component::RootDir | Component::Prefix(_)))
        || location.split(['/', '\\']).any(|part| part == "..");
    if escapes {
        return Err(Error::Unsupported(format!("`{location}`: paths must be relative to the template's resource directory")));
    }
    Ok(())
}

fn normalize_name(name: &str) -> String {
    name.replace('\\', "/").trim_start_matches("./").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_paths_outside_the_resource_directory() {
        let mut store = ImageStore::new();
        store.add_root(std::env::temp_dir());
        for bad in ["/etc/passwd", "../secret.png", "a/../../b.png", "http://example.com/x.png"] {
            assert!(store.load_location(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn refuses_images_claiming_huge_sizes() {
        // A valid PNG header claiming 60000×60000 pixels, with almost no data.
        fn chunk(kind: &[u8], data: &[u8]) -> Vec<u8> {
            let mut c = (data.len() as u32).to_be_bytes().to_vec();
            c.extend_from_slice(kind);
            c.extend_from_slice(data);
            let mut crc_input = kind.to_vec();
            crc_input.extend_from_slice(data);
            let crc = crc_input.iter().fold(!0u32, |mut c, &b| {
                c ^= b as u32;
                for _ in 0..8 {
                    c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
                }
                c
            });
            c.extend_from_slice(&(!crc).to_be_bytes());
            c
        }
        let mut ihdr = 60_000u32.to_be_bytes().to_vec();
        ihdr.extend_from_slice(&60_000u32.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend(chunk(b"IHDR", &ihdr));
        png.extend(chunk(b"IDAT", &miniz_oxide::deflate::compress_to_vec_zlib(&[0; 64], 9)));
        png.extend(chunk(b"IEND", &[]));
        let err = ImageStore::new().load_bytes(&png).unwrap_err().to_string();
        assert!(err.contains("larger than"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn refuses_links_out_of_the_resource_directory() {
        let dir = std::env::temp_dir().join(format!("ferroreport-link-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let link = dir.join("passwd.png");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink("/etc/passwd", &link).unwrap();
        let mut store = ImageStore::new();
        store.add_root(&dir);
        let err = store.load_location("passwd.png").unwrap_err().to_string();
        assert!(err.contains("outside"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn decodes_a_data_uri_png() {
        // 1x1 transparent PNG.
        let uri = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";
        let img = ImageStore::new().load_location(uri).unwrap();
        assert_eq!((img.width, img.height), (1, 1));
    }
}
