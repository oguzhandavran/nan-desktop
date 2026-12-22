//! Picture formats beyond what the `image` crate reads (AVIF, HEIC, SVG,
//! camera RAW), by way of the usual command line tools, and a small EXIF
//! reader for the viewer's info box.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Camera RAW file extensions (read with dcraw_emu or ImageMagick).
const RAW: &[&str] = &["cr2", "cr3", "crw", "nef", "nrw", "arw", "srf", "sr2", "dng", "orf", "rw2", "raf", "pef", "srw", "x3f", "3fr", "iiq", "erf", "kdc", "mrw", "rwl"];

/// What the viewer opens, by extension.
pub fn is_picture_ext(ext: &str) -> bool {
    matches!(ext, "png" | "jpg" | "jpeg" | "jpe" | "webp" | "gif" | "bmp" | "avif" | "heic" | "heif" | "svg" | "svgz" | "tif" | "tiff") || RAW.contains(&ext)
}

fn ext_of(p: &Path) -> String {
    p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// Vector pictures are drawn to fit this box, so they stay sharp.
const SVG_BOX: &str = "2048";

/// A scratch file for one conversion; removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(ext: &str) -> Self {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        Scratch(std::env::temp_dir().join(format!("nande-pic-{}-{n}.{ext}", std::process::id())))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Run a tool quietly; true when it finished well.
fn run(cmd: &mut Command) -> bool {
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

/// Turn a picture the `image` crate cannot read into one it can, with
/// whichever tool is installed. The tools for the file's kind come first,
/// ImageMagick last for anything.
pub fn convert(path: &Path) -> Result<image::DynamicImage, String> {
    let ext = ext_of(path);
    let src = path.to_string_lossy().into_owned();
    let has = crate::autostart::on_path;
    let mut tried = Vec::new();
    // RAW: dcraw_emu writes a PPM to stdout, in the camera's colors
    if RAW.contains(&ext.as_str()) && has("dcraw_emu") {
        tried.push("dcraw_emu");
        let out = Command::new("dcraw_emu").args(["-w", "-Z", "-", &src]).stdin(Stdio::null()).stderr(Stdio::null()).output();
        if let Some(o) = out.ok().filter(|o| o.status.success() && !o.stdout.is_empty()) {
            if let Ok(img) = image::load_from_memory_with_format(&o.stdout, image::ImageFormat::Pnm) {
                return Ok(img);
            }
        }
    }
    let png = Scratch::new("png");
    let dst = png.0.to_string_lossy().into_owned();
    let mut attempts: Vec<(&str, Vec<String>)> = Vec::new();
    match ext.as_str() {
        "svg" | "svgz" => attempts.push(("rsvg-convert", vec!["-a".into(), "-w".into(), SVG_BOX.into(), "-h".into(), SVG_BOX.into(), "-o".into(), dst.clone(), src.clone()])),
        "heic" | "heif" | "avif" => attempts.push(("heif-convert", vec![src.clone(), dst.clone()])),
        "webp" => attempts.push(("dwebp", vec![src.clone(), "-o".into(), dst.clone()])),
        _ => {}
    }
    // [0]: only the first page or frame; -auto-orient follows EXIF
    let first = format!("{src}[0]");
    attempts.push(("magick", vec!["-background".into(), "none".into(), first, "-auto-orient".into(), dst.clone()]));
    for (tool, args) in attempts {
        if !has(tool) {
            continue;
        }
        tried.push(tool);
        if run(Command::new(tool).args(&args)) {
            if let Ok(img) = image::open(&png.0) {
                return Ok(img);
            }
        }
    }
    if tried.is_empty() {
        let need = match ext.as_str() {
            "svg" | "svgz" => "rsvg-convert",
            "heic" | "heif" | "avif" => "heif-convert",
            e if RAW.contains(&e) => "dcraw_emu",
            _ => "magick",
        };
        return Err(crate::i18n::tf("needs {} to open", &[need]));
    }
    Err(crate::i18n::tf("{} could not read it", &[&tried.join(", ")]))
}

// ---- EXIF ----

/// A field of the info box: an English label (translated when drawn) and its value.
pub type Info = Vec<(&'static str, String)>;

/// How far into a file to look for EXIF (it sits near the start).
const EXIF_SCAN: u64 = 1 << 20;

/// The EXIF block's TIFF data, found by its markers: "Exif\0\0" (JPEG,
/// HEIC, some WebP) or a PNG eXIf / WebP EXIF chunk.
fn find_tiff(buf: &[u8]) -> Option<&[u8]> {
    let tiff_at = |i: usize| buf.get(i..i + 4).is_some_and(|h| h == b"II*\0" || h == b"MM\0*");
    if let Some(i) = buf.windows(6).position(|w| w == b"Exif\0\0") {
        if tiff_at(i + 6) {
            return Some(&buf[i + 6..]);
        }
    }
    for tag in [b"eXIf", b"EXIF"] {
        if let Some(i) = buf.windows(4).position(|w| w == tag) {
            // PNG: length before the tag; WebP: length after it
            for at in [i + 4, i + 8] {
                if tiff_at(at) {
                    return Some(&buf[at..]);
                }
            }
        }
    }
    None
}

struct Tiff<'a> {
    d: &'a [u8],
    le: bool,
}

impl Tiff<'_> {
    fn u16(&self, at: usize) -> Option<u16> {
        let b: [u8; 2] = self.d.get(at..at + 2)?.try_into().ok()?;
        Some(if self.le { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) })
    }

    fn u32(&self, at: usize) -> Option<u32> {
        let b: [u8; 4] = self.d.get(at..at + 4)?.try_into().ok()?;
        Some(if self.le { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) })
    }

    /// The entries of the directory at `at`: tag, type, count, where the value is.
    fn entries(&self, at: usize) -> Vec<(u16, u16, u32, usize)> {
        let Some(n) = self.u16(at) else { return Vec::new() };
        let mut out = Vec::new();
        for k in 0..n.min(512) as usize {
            let e = at + 2 + k * 12;
            let (Some(tag), Some(ty), Some(count)) = (self.u16(e), self.u16(e + 2), self.u32(e + 4)) else { break };
            let size = match ty {
                1 | 2 | 6 | 7 => 1,
                3 | 8 => 2,
                4 | 9 | 11 => 4,
                _ => 8,
            } * count as usize;
            // small values sit in the entry itself
            let value = if size <= 4 { e + 8 } else { self.u32(e + 8).unwrap_or(u32::MAX) as usize };
            out.push((tag, ty, count, value));
        }
        out
    }

    fn text(&self, at: usize, count: u32) -> Option<String> {
        let b = self.d.get(at..at + count as usize)?;
        let s = String::from_utf8_lossy(b).trim_end_matches('\0').trim().to_string();
        (!s.is_empty()).then_some(s)
    }

    fn rational(&self, at: usize) -> Option<(u32, u32)> {
        Some((self.u32(at)?, self.u32(at + 4)?))
    }

    fn number(&self, ty: u16, at: usize) -> Option<u32> {
        match ty {
            3 => self.u16(at).map(u32::from),
            4 => self.u32(at),
            _ => None,
        }
    }
}

/// The EXIF data of the picture at `path` (empty when it has none). The
/// turn it asks for is applied by the decoders, not here.
pub fn exif(path: &Path) -> Info {
    use std::io::Read;
    let mut buf = Vec::new();
    if let Ok(f) = std::fs::File::open(path) {
        let _ = f.take(EXIF_SCAN).read_to_end(&mut buf);
    }
    match find_tiff(&buf) {
        Some(t) => parse(t),
        None => Vec::new(),
    }
}

fn parse(d: &[u8]) -> Info {
    let t = Tiff { d, le: d.starts_with(b"II") };
    let mut info = Info::new();
    let Some(ifd0) = t.u32(4) else { return info };
    let (mut exif_at, mut gps_at) = (None, None);
    let (mut make, mut model) = (None, None);
    for (tag, ty, count, at) in t.entries(ifd0 as usize) {
        match tag {
            0x010f => make = t.text(at, count),
            0x0110 => model = t.text(at, count),
            0x0132 => {
                if let Some(s) = t.text(at, count) {
                    info.push(("modified", s));
                }
            }
            0x8769 => exif_at = t.number(ty, at),
            0x8825 => gps_at = t.number(ty, at),
            _ => {}
        }
    }
    // "Canon" + "Canon EOS 5D" reads as the model alone
    let camera = match (make, model) {
        (Some(m), Some(md)) if md.to_lowercase().starts_with(&m.to_lowercase()) => Some(md),
        (Some(m), Some(md)) => Some(format!("{m} {md}")),
        (a, b) => a.or(b),
    };
    if let Some(c) = camera {
        info.insert(0, ("camera", c));
    }
    if let Some(at) = exif_at {
        for (tag, ty, count, at) in t.entries(at as usize) {
            let field = match tag {
                0x9003 => t.text(at, count).map(|s| ("taken", s)),
                0x829a => t.rational(at).filter(|r| r.1 > 0).map(|(n, d)| ("exposure", if n > 0 && n < d { format!("1/{} s", (d as f64 / n as f64).round()) } else { format!("{} s", n as f64 / d as f64) })),
                0x829d => t.rational(at).filter(|r| r.1 > 0).map(|(n, d)| ("aperture", format!("f/{:.1}", n as f64 / d as f64))),
                0x8827 => t.number(ty, at).map(|n| ("ISO", n.to_string())),
                0x920a => t.rational(at).filter(|r| r.1 > 0).map(|(n, d)| ("focal length", format!("{} mm", (n as f64 / d as f64 * 10.0).round() / 10.0))),
                0xa434 => t.text(at, count).map(|s| ("lens", s)),
                _ => None,
            };
            info.extend(field);
        }
    }
    if let Some(at) = gps_at {
        let (mut lat, mut lon, mut ns, mut ew) = (None, None, 'N', 'E');
        let degrees = |at: usize| -> Option<f64> {
            let mut v = 0.0;
            for (k, div) in [1.0, 60.0, 3600.0].iter().enumerate() {
                let (n, d) = t.rational(at + k * 8)?;
                if d == 0 {
                    return None;
                }
                v += n as f64 / d as f64 / div;
            }
            Some(v)
        };
        for (tag, _, count, at) in t.entries(at as usize) {
            match tag {
                1 => ns = t.text(at, count).and_then(|s| s.chars().next()).unwrap_or('N'),
                2 => lat = degrees(at),
                3 => ew = t.text(at, count).and_then(|s| s.chars().next()).unwrap_or('E'),
                4 => lon = degrees(at),
                _ => {}
            }
        }
        if let (Some(a), Some(o)) = (lat, lon) {
            info.push(("place", format!("{a:.5}°{ns} {o:.5}°{ew}")));
        }
    }
    info
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A little-endian EXIF block: camera, an orientation, an exposure.
    fn sample() -> Vec<u8> {
        let mut d = b"II*\0".to_vec();
        d.extend(8u32.to_le_bytes());
        // IFD0 at 8: 3 entries
        d.extend(3u16.to_le_bytes());
        let entry = |d: &mut Vec<u8>, tag: u16, ty: u16, count: u32, value: u32| {
            d.extend(tag.to_le_bytes());
            d.extend(ty.to_le_bytes());
            d.extend(count.to_le_bytes());
            d.extend(value.to_le_bytes());
        };
        // the text sits after the IFDs, at 8 + 2 + 36 + 4 = 50; the exif IFD at 60
        entry(&mut d, 0x0110, 2, 8, 50);
        entry(&mut d, 0x0112, 3, 1, 6);
        entry(&mut d, 0x8769, 4, 1, 60);
        d.extend(0u32.to_le_bytes());
        d.extend(b"Pixel 9\0");
        d.extend([0, 0]);
        // exif IFD at 60: exposure 1/250 as a rational at 78
        d.extend(1u16.to_le_bytes());
        entry(&mut d, 0x829a, 5, 1, 78);
        d.extend(0u32.to_le_bytes());
        d.extend(1u32.to_le_bytes());
        d.extend(250u32.to_le_bytes());
        d
    }

    #[test]
    fn reads_exif_fields() {
        let info = parse(&sample());
        assert_eq!(info[0], ("camera", "Pixel 9".to_string()));
        assert!(info.contains(&("exposure", "1/250 s".to_string())), "{info:?}");
    }

    #[test]
    fn finds_exif_in_a_jpeg_block() {
        let mut f = vec![0xff, 0xd8, 0xff, 0xe1, 0, 0];
        f.extend(b"Exif\0\0");
        f.extend(sample());
        assert!(find_tiff(&f).is_some_and(|t| t.starts_with(b"II*\0")));
        assert!(find_tiff(b"no exif here").is_none());
    }

    #[test]
    fn bad_exif_does_not_panic() {
        let mut d = sample();
        d.truncate(20);
        let _ = parse(&d);
        let _ = parse(b"MM\0*\xff\xff\xff\xff");
    }
}
