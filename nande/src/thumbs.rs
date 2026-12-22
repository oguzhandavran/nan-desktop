//! Thumbnails for the file manager's grid, kept on disk the freedesktop
//! way: `~/.cache/thumbnails/normal/<md5 of the file's URI>.png`, 128 px,
//! with the file's URI and modification time written in the PNG, so other
//! file managers share them. Pictures, videos (ffmpegthumbnailer or
//! ffmpeg) and PDFs (pdftoppm) get one. Two worker threads make them; the
//! newest request goes first, so what is on screen comes before what was
//! scrolled past.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

/// Width, height and RGB pixels, shrunk for drawing in cells.
pub type Pixels = Arc<(u32, u32, Vec<[u8; 3]>)>;

/// The size kept in memory per thumbnail (cells are coarse).
const KEEP: u32 = 48;
/// The freedesktop "normal" size.
const NORMAL: u32 = 128;
const WORKERS: usize = 2;

enum State {
    Waiting,
    Ready(Pixels),
    Failed,
}

#[derive(Default)]
struct Shared {
    /// by path and modification time: a changed file gets a new one
    map: Mutex<HashMap<(PathBuf, i64), State>>,
    queue: Mutex<Vec<(PathBuf, i64)>>,
    wake: Condvar,
}

fn shared() -> &'static Arc<Shared> {
    static S: OnceLock<Arc<Shared>> = OnceLock::new();
    S.get_or_init(|| {
        let s: Arc<Shared> = Arc::default();
        for _ in 0..WORKERS {
            let s = s.clone();
            std::thread::spawn(move || worker(&s));
        }
        s
    })
}

fn worker(s: &Shared) {
    loop {
        let job = {
            let mut q = s.queue.lock().unwrap();
            loop {
                if let Some(j) = q.pop() {
                    break j;
                }
                q = s.wake.wait(q).unwrap();
            }
        };
        let state = match thumbnail(&job.0, job.1) {
            Some(img) => State::Ready(Arc::new(small(&img))),
            None => State::Failed,
        };
        s.map.lock().unwrap().insert(job, state);
    }
}

/// What gets a thumbnail.
pub fn can_thumb(p: &Path) -> bool {
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    crate::imageview::is_image(p) || is_video(&ext) || ext == "pdf"
}

fn is_video(ext: &str) -> bool {
    matches!(ext, "mp4" | "mkv" | "webm" | "mov" | "avi" | "m4v" | "wmv" | "flv" | "ogv")
}

/// The thumbnail of `path` if it is ready; otherwise it is asked for.
pub fn get(path: &Path, mtime: i64) -> Option<Pixels> {
    let s = shared();
    let key = (path.to_path_buf(), mtime);
    let mut map = s.map.lock().unwrap();
    match map.get(&key) {
        Some(State::Ready(p)) => Some(p.clone()),
        Some(_) => {
            // still waiting: ask again so it moves to the front
            let mut q = s.queue.lock().unwrap();
            if let Some(i) = q.iter().position(|k| *k == key) {
                let k = q.remove(i);
                q.push(k);
            }
            None
        }
        None => {
            map.insert(key.clone(), State::Waiting);
            s.queue.lock().unwrap().push(key);
            s.wake.notify_one();
            None
        }
    }
}

fn small(img: &image::DynamicImage) -> (u32, u32, Vec<[u8; 3]>) {
    let t = img.thumbnail(KEEP, KEEP).to_rgb8();
    let (w, h) = t.dimensions();
    (w, h, t.pixels().map(|p| p.0).collect())
}

// ---- the freedesktop cache ----

fn cache_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).unwrap_or_else(|| crate::files::home().join(".cache"));
    base.join("thumbnails")
}

/// file:// URI as GLib writes it: these characters stay, the rest is %XX.
pub fn uri(path: &Path) -> String {
    let mut out = String::from("file://");
    for &c in path.to_string_lossy().as_bytes() {
        if c.is_ascii_alphanumeric() || b"-_.!~*'()/$&+,;=:@".contains(&c) {
            out.push(c as char);
        } else {
            out.push_str(&format!("%{c:02X}"));
        }
    }
    out
}

/// Where the thumbnail of `path` lives (normal size).
pub fn cache_path(path: &Path) -> PathBuf {
    cache_dir().join("normal").join(format!("{}.png", md5_hex(uri(path).as_bytes())))
}

fn fail_path(path: &Path) -> PathBuf {
    cache_dir().join("fail").join("nande").join(format!("{}.png", md5_hex(uri(path).as_bytes())))
}

/// The cached thumbnail, if it was made from this version of the file.
fn read_cached(file: &Path, mtime: i64) -> Option<image::DynamicImage> {
    let f = std::fs::File::open(file).ok()?;
    let dec = png::Decoder::new(std::io::BufReader::new(f));
    let reader = dec.read_info().ok()?;
    let info = reader.info();
    let fresh = info.uncompressed_latin1_text.iter().any(|t| t.keyword == "Thumb::MTime" && t.text.trim() == mtime.to_string())
        || info.utf8_text.iter().any(|t| t.keyword == "Thumb::MTime" && t.get_text().is_ok_and(|v| v.trim() == mtime.to_string()));
    if !fresh {
        return None;
    }
    drop(reader);
    image::open(file).ok()
}

/// Write a thumbnail with the attributes the spec asks for. Written to a
/// temporary name first, so readers never see half a file.
fn write_cached(dest: &Path, img: &image::RgbaImage, source: &Path, mtime: i64) -> Result<(), String> {
    let dir = dest.parent().ok_or("no folder")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    // the spec wants the cache private
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    let tmp = dir.join(format!(".nande-{}-{}.png", std::process::id(), md5_hex(dest.to_string_lossy().as_bytes())));
    {
        let f = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
        let mut enc = png::Encoder::new(std::io::BufWriter::new(f), img.width(), img.height());
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.add_text_chunk("Thumb::URI".into(), uri(source)).map_err(|e| e.to_string())?;
        enc.add_text_chunk("Thumb::MTime".into(), mtime.to_string()).map_err(|e| e.to_string())?;
        enc.add_text_chunk("Software".into(), "nande".into()).map_err(|e| e.to_string())?;
        let mut w = enc.write_header().map_err(|e| e.to_string())?;
        w.write_image_data(img.as_raw()).map_err(|e| e.to_string())?;
    }
    std::fs::rename(&tmp, dest).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        e.to_string()
    })
}

/// The thumbnail: from the cache when fresh, else made and cached.
fn thumbnail(path: &Path, mtime: i64) -> Option<image::DynamicImage> {
    let cached = cache_path(path);
    if let Some(img) = read_cached(&cached, mtime) {
        return Some(img);
    }
    // a file that failed before (and has not changed) is not tried again
    if read_cached(&fail_path(path), mtime).is_some() {
        return None;
    }
    match make(path) {
        Some(img) => {
            let t = img.thumbnail(NORMAL, NORMAL).to_rgba8();
            if let Err(e) = write_cached(&cached, &t, path, mtime) {
                tracing::debug!("thumbnail not cached: {e}");
            }
            Some(image::DynamicImage::ImageRgba8(t))
        }
        None => {
            let _ = write_cached(&fail_path(path), &image::RgbaImage::new(1, 1), path, mtime);
            None
        }
    }
}

/// A picture of the file: decoded, or by way of a tool for videos and PDFs.
fn make(path: &Path) -> Option<image::DynamicImage> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let src = path.to_string_lossy().into_owned();
    let tmp = std::env::temp_dir().join(format!("nande-thumb-{}-{}", std::process::id(), md5_hex(src.as_bytes())));
    let png = tmp.with_extension("png");
    let quiet = |c: &mut std::process::Command| c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success());
    let size = NORMAL.to_string();
    let made = if is_video(&ext) {
        (crate::autostart::on_path("ffmpegthumbnailer") && quiet(std::process::Command::new("ffmpegthumbnailer").args(["-i", &src, "-o"]).arg(&png).args(["-s", &size])))
            || (crate::autostart::on_path("ffmpeg")
                && quiet(std::process::Command::new("ffmpeg").args(["-y", "-ss", "1", "-i", &src, "-frames:v", "1", "-vf", &format!("scale={size}:-1")]).arg(&png)))
    } else if ext == "pdf" {
        // pdftoppm adds the .png itself
        crate::autostart::on_path("pdftoppm") && quiet(std::process::Command::new("pdftoppm").args(["-png", "-singlefile", "-f", "1", "-scale-to", &size, &src]).arg(&tmp))
    } else {
        return image::open(path).ok().or_else(|| crate::picfmt::convert(path).ok());
    };
    let img = if made { image::open(&png).ok() } else { None };
    let _ = std::fs::remove_file(&png);
    img
}

// ---- MD5 (RFC 1321), for the cache's file names ----

pub fn md5_hex(data: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11,
        16, 23, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    let k: Vec<u32> = (0..64).map(|i| ((i as f64 + 1.0).sin().abs() * 4294967296.0) as u32).collect();
    let mut st: [u32; 4] = [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476];
    let mut msg = data.to_vec();
    let bits = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend(bits.to_le_bytes());
    for chunk in msg.chunks_exact(64) {
        let m: Vec<u32> = chunk.chunks_exact(4).map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]])).collect();
        let [mut a, mut b, mut c, mut d] = st;
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(k[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(S[i]));
        }
        st[0] = st[0].wrapping_add(a);
        st[1] = st[1].wrapping_add(b);
        st[2] = st[2].wrapping_add(c);
        st[3] = st[3].wrapping_add(d);
    }
    st.iter().flat_map(|v| v.to_le_bytes()).map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md5_known_values() {
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"The quick brown fox jumps over the lazy dog"), "9e107d9d372bb6826bd81d3542a419d6");
        // the spec's own example
        assert_eq!(md5_hex(b"file:///home/jens/photos/me.png"), "c6ee772d9e49320e97ec29a7eb5b1697");
    }

    #[test]
    fn uris_like_glib() {
        assert_eq!(uri(Path::new("/home/a b/ç.png")), "file:///home/a%20b/%C3%A7.png");
    }

    #[test]
    fn makes_and_reuses_a_cached_thumbnail() {
        let dir = std::env::temp_dir().join(format!("nande-thumbs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let pic = dir.join("p.png");
        image::RgbaImage::from_pixel(300, 150, image::Rgba([200, 10, 10, 255])).save(&pic).unwrap();
        let cached = dir.join("cache.png");
        let img = make(&pic).unwrap().thumbnail(NORMAL, NORMAL).to_rgba8();
        write_cached(&cached, &img, &pic, 42).unwrap();
        let back = read_cached(&cached, 42).unwrap();
        assert_eq!((back.width(), back.height()), (128, 64));
        // a newer file makes it stale
        assert!(read_cached(&cached, 43).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
