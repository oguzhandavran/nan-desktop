//! Pointer shapes. One pixel-art set is used everywhere: NaNDE draws it for
//! its own surfaces and for cursor-shape clients, and the same pixels are
//! written out as the Xcursor theme "nande" so apps that draw their own cursor
//! (GTK3, Qt, X11 apps) show the same one.

use smithay::input::pointer::CursorIcon;

/// Light outline / black fill, like the rest of the desktop: X and '.'.
const OUTLINE: [u8; 4] = [0xa6, 0xff, 0xb8, 0xff]; // r g b a
const FILL: [u8; 4] = [0x00, 0x00, 0x00, 0xff];

pub const THEME: &str = "nande";
/// Nominal size of the 1x art (what XCURSOR_SIZE refers to).
pub const NOMINAL: u32 = 24;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shape {
    Arrow,
    Text,
    Hand,
    Wait,
    Cross,
    Move,
    Ew,
    Ns,
    Nwse,
    Nesw,
    NotAllowed,
}

pub const ALL: [Shape; 11] = [
    Shape::Arrow,
    Shape::Text,
    Shape::Hand,
    Shape::Wait,
    Shape::Cross,
    Shape::Move,
    Shape::Ew,
    Shape::Ns,
    Shape::Nwse,
    Shape::Nesw,
    Shape::NotAllowed,
];

const ARROW: &[&str] = &[
    "X",
    "XX",
    "X.X",
    "X..X",
    "X...X",
    "X....X",
    "X.....X",
    "X......X",
    "X.......X",
    "X........X",
    "X.....XXXXX",
    "X..X..X",
    "X.X X..X",
    "XX  X..X",
    "X    X..X",
    "     X..X",
    "      XX",
];

const IBEAM: &[&str] = &[
    "XXX XXX",
    "X..X..X",
    "XXX.XXX",
    "  X.X",
    "  X.X",
    "  X.X",
    "  X.X",
    "  X.X",
    "  X.X",
    "  X.X",
    "  X.X",
    "  X.X",
    "  X.X",
    "XXX.XXX",
    "X..X..X",
    "XXX XXX",
];

const HAND: &[&str] = &[
    "    XX",
    "   X..X",
    "   X..X",
    "   X..X",
    "   X..XXX",
    "   X..X..XX",
    "XX X..X..X.XX",
    "X..X..X..X..X",
    "X...........X",
    " X..........X",
    " X..........X",
    "  X........X",
    "  X........X",
    "   X......X",
    "   X......X",
    "   XXXXXXXX",
];

const WAIT: &[&str] = &[
    "XXXXXXXXXXX",
    "X.........X",
    " X.......X",
    " X.......X",
    "  X.....X",
    "   X...X",
    "    X.X",
    "    X.X",
    "   X...X",
    "  X.....X",
    " X...X...X",
    " X..XXX..X",
    "X..XXXXX..X",
    "XXXXXXXXXXX",
];

/// A shape as rows of 'X' (outline color), '.' (fill) and ' ' (clear).
pub struct Art {
    pub rows: Vec<Vec<char>>,
    pub hot: (u32, u32),
}

impl Art {
    fn from_strs(rows: &[&str], hot: (u32, u32)) -> Self {
        let w = rows.iter().map(|r| r.len()).max().unwrap_or(1);
        let rows = rows
            .iter()
            .map(|r| {
                let mut v: Vec<char> = r.chars().collect();
                v.resize(w, ' ');
                v
            })
            .collect();
        Self { rows, hot }
    }

    /// Lines drawn in X on a w x h canvas; every clear neighbour of an X
    /// becomes a black '.' so the shape reads on any background.
    fn outlined(w: usize, h: usize, hot: (u32, u32), on: impl Fn(i32, i32) -> bool) -> Self {
        let mut rows = vec![vec![' '; w]; h];
        for y in 0..h {
            for x in 0..w {
                if on(x as i32, y as i32) {
                    rows[y][x] = 'X';
                }
            }
        }
        let snapshot = rows.clone();
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                if snapshot[y as usize][x as usize] != ' ' {
                    continue;
                }
                let near = (-1..=1).any(|dy| {
                    (-1..=1).any(|dx| {
                        let (nx, ny) = (x + dx, y + dy);
                        nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h && snapshot[ny as usize][nx as usize] == 'X'
                    })
                });
                if near {
                    rows[y as usize][x as usize] = '.';
                }
            }
        }
        Self { rows, hot }
    }

    pub fn width(&self) -> u32 {
        self.rows.first().map(|r| r.len()).unwrap_or(0) as u32
    }

    pub fn height(&self) -> u32 {
        self.rows.len() as u32
    }

    /// RGBA pixels, each art pixel `scale` x `scale`.
    pub fn rgba(&self, scale: u32) -> Vec<u8> {
        let (w, h) = (self.width() * scale, self.height() * scale);
        let mut px = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let c = self.rows[(y / scale) as usize][(x / scale) as usize];
                let p = match c {
                    'X' => OUTLINE,
                    '.' => FILL,
                    _ => continue,
                };
                let o = ((y * w + x) * 4) as usize;
                px[o..o + 4].copy_from_slice(&p);
            }
        }
        px
    }
}

/// Double arrow along x, centered in a (2r+1)-wide box.
fn double_arrow(x: i32, y: i32, r: i32) -> bool {
    let d = x.abs();
    // shaft, and heads 3 pixels deep at both ends
    (y == 0 && d <= r) || (d >= r - 3 && d <= r && y.abs() <= 3 - (r - d))
}

pub fn art(shape: Shape) -> Art {
    match shape {
        Shape::Arrow => Art::from_strs(ARROW, (0, 0)),
        Shape::Text => Art::from_strs(IBEAM, (3, 8)),
        Shape::Hand => Art::from_strs(HAND, (5, 0)),
        Shape::Wait => Art::from_strs(WAIT, (5, 7)),
        Shape::Cross => Art::outlined(17, 17, (8, 8), |x, y| {
            let (dx, dy) = (x - 8, y - 8);
            (dx == 0 && dy.abs() >= 3) || (dy == 0 && dx.abs() >= 3) || (dx == 0 && dy == 0)
        }),
        Shape::Ew => Art::outlined(19, 9, (9, 4), |x, y| double_arrow(x - 9, y - 4, 8)),
        Shape::Ns => Art::outlined(9, 19, (4, 9), |x, y| double_arrow(y - 9, x - 4, 8)),
        Shape::Move => Art::outlined(19, 19, (9, 9), |x, y| double_arrow(x - 9, y - 9, 8) || double_arrow(y - 9, x - 9, 8)),
        Shape::Nwse | Shape::Nesw => {
            let flip = shape == Shape::Nesw;
            Art::outlined(17, 17, (8, 8), move |x, y| {
                let x = if flip { 16 - x } else { x };
                let (u, v) = (x - 8, y - 8);
                // diagonal shaft, and a corner head at each end
                let head = |u: i32, v: i32| (u == -7 && v <= -3) || (v == -7 && u <= -3);
                (u == v && u.abs() <= 6) || head(u, v) || head(-u, -v)
            })
        }
        Shape::NotAllowed => Art::outlined(15, 15, (7, 7), |x, y| {
            let (dx, dy) = ((x - 7) as f32, (y - 7) as f32);
            let d = (dx * dx + dy * dy).sqrt();
            (5.2..=6.4).contains(&d) || (d < 5.4 && (dx - dy).abs() < 0.5)
        }),
    }
}

/// What NaNDE draws for a named cursor.
pub fn shape_for(icon: CursorIcon) -> Shape {
    use CursorIcon as C;
    match icon {
        C::Text | C::VerticalText => Shape::Text,
        C::Pointer | C::Grab | C::Grabbing => Shape::Hand,
        C::Wait | C::Progress => Shape::Wait,
        C::Crosshair | C::Cell => Shape::Cross,
        C::Move | C::AllScroll | C::AllResize => Shape::Move,
        C::EResize | C::WResize | C::EwResize | C::ColResize => Shape::Ew,
        C::NResize | C::SResize | C::NsResize | C::RowResize => Shape::Ns,
        C::NwResize | C::SeResize | C::NwseResize => Shape::Nwse,
        C::NeResize | C::SwResize | C::NeswResize => Shape::Nesw,
        C::NotAllowed | C::NoDrop => Shape::NotAllowed,
        _ => Shape::Arrow,
    }
}

/// Xcursor names (CSS names plus the old X11 ones) for each shape.
fn names(shape: Shape) -> &'static [&'static str] {
    match shape {
        Shape::Arrow => &[
            "default", "left_ptr", "arrow", "top_left_arrow", "context-menu", "help", "question_arrow", "whats_this",
            "alias", "copy", "link", "dnd-copy", "dnd-link", "dnd-move", "dnd-ask", "dnd-none", "zoom-in", "zoom-out",
            "center_ptr", "right_ptr", "draft",
        ],
        Shape::Text => &["text", "xterm", "ibeam", "vertical-text"],
        Shape::Hand => &["pointer", "hand", "hand1", "hand2", "pointing_hand", "grab", "openhand", "grabbing", "closedhand", "dnd_move"],
        Shape::Wait => &["wait", "watch", "progress", "left_ptr_watch", "half-busy"],
        Shape::Cross => &["crosshair", "cross", "tcross", "cell", "plus", "color-picker", "cross_reverse", "diamond_cross"],
        Shape::Move => &["move", "fleur", "all-scroll", "size_all", "all-resize"],
        Shape::Ew => &[
            "ew-resize", "e-resize", "w-resize", "col-resize", "sb_h_double_arrow", "h_double_arrow", "size_hor", "left_side",
            "right_side", "split_h",
        ],
        Shape::Ns => &[
            "ns-resize", "n-resize", "s-resize", "row-resize", "sb_v_double_arrow", "v_double_arrow", "size_ver", "top_side",
            "bottom_side", "split_v",
        ],
        Shape::Nwse => &["nwse-resize", "nw-resize", "se-resize", "size_fdiag", "bd_double_arrow", "top_left_corner", "bottom_right_corner"],
        Shape::Nesw => &["nesw-resize", "ne-resize", "sw-resize", "size_bdiag", "fd_double_arrow", "top_right_corner", "bottom_left_corner"],
        Shape::NotAllowed => &["not-allowed", "no-drop", "crossed_circle", "forbidden", "circle", "dnd-no-drop", "pirate", "X_cursor"],
    }
}

/// One Xcursor file with the art at 1x, 2x and 3x.
fn xcursor(a: &Art) -> Vec<u8> {
    const IMAGE: u32 = 0xfffd_0002;
    let scales = [1u32, 2, 3];
    let mut out = Vec::new();
    let put = |v: &mut Vec<u8>, x: u32| v.extend_from_slice(&x.to_le_bytes());
    out.extend_from_slice(b"Xcur");
    put(&mut out, 16);
    put(&mut out, 0x1_0000);
    put(&mut out, scales.len() as u32);
    let mut pos = 16 + 12 * scales.len() as u32;
    let mut chunks = Vec::new();
    for s in scales {
        let (w, h) = (a.width() * s, a.height() * s);
        put(&mut out, IMAGE);
        put(&mut out, NOMINAL * s);
        put(&mut out, pos);
        let mut c = Vec::new();
        for v in [36, IMAGE, NOMINAL * s, 1, w, h, a.hot.0 * s, a.hot.1 * s, 0] {
            put(&mut c, v);
        }
        for p in a.rgba(s).chunks_exact(4) {
            // ARGB, premultiplied (alpha is 0 or 255 here)
            let argb = (p[3] as u32) << 24 | (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32;
            put(&mut c, argb);
        }
        pos += c.len() as u32;
        chunks.push(c);
    }
    for c in chunks {
        out.extend(c);
    }
    out
}

/// Write the theme to ~/.local/share/icons/nande.
pub fn write_theme() -> std::io::Result<std::path::PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".local/share"));
    let dir = base.join("icons").join(THEME);
    let cursors = dir.join("cursors");
    std::fs::create_dir_all(&cursors)?;
    std::fs::write(dir.join("index.theme"), "[Icon Theme]\nName=nande\nComment=NaNDE pixel cursors\n")?;
    for shape in ALL {
        let names = names(shape);
        let main = cursors.join(names[0]);
        let tmp = cursors.join(format!(".{}.tmp", names[0]));
        std::fs::write(&tmp, xcursor(&art(shape)))?;
        std::fs::rename(&tmp, &main)?;
        for alias in &names[1..] {
            let link = cursors.join(alias);
            let _ = std::fs::remove_file(&link);
            std::os::unix::fs::symlink(names[0], &link)?;
        }
    }
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_shape_has_its_hotspot_inside() {
        for s in ALL {
            let a = art(s);
            assert!(a.hot.0 < a.width() && a.hot.1 < a.height(), "{s:?}");
            assert!(a.rows.iter().flatten().any(|c| *c == 'X'), "{s:?} empty");
        }
    }

    #[test]
    fn print_all() {
        for s in ALL {
            println!("{s:?}");
            for r in art(s).rows {
                println!("  {}", r.iter().collect::<String>());
            }
        }
    }

    #[test]
    fn xcursor_layout() {
        let a = art(Shape::Arrow);
        let f = xcursor(&a);
        assert_eq!(&f[..4], b"Xcur");
        let px: u32 = [1u32, 2, 3].iter().map(|s| a.width() * s * a.height() * s).sum();
        assert_eq!(f.len() as u32, 16 + 3 * 12 + 3 * 36 + px * 4);
    }
}
