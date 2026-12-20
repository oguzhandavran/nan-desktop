//! Box drawing and block characters, drawn to fill the cell exactly so that
//! lines join up and blocks tile, whatever the font has (or lacks).

/// Arms (up, right, down, left): 0 none, 1 light, 2 heavy, 3 double.
fn arms(c: char) -> Option<[u8; 4]> {
    let u = c as u32;
    let l = |up, right, down, left| Some([up, right, down, left]);
    match u {
        0x2500 | 0x2504 | 0x2508 | 0x254C => l(0, 1, 0, 1),
        0x2501 | 0x2505 | 0x2509 | 0x254D => l(0, 2, 0, 2),
        0x2502 | 0x2506 | 0x250A | 0x254E => l(1, 0, 1, 0),
        0x2503 | 0x2507 | 0x250B | 0x254F => l(2, 0, 2, 0),
        0x250C => l(0, 1, 1, 0),
        0x250D => l(0, 2, 1, 0),
        0x250E => l(0, 1, 2, 0),
        0x250F => l(0, 2, 2, 0),
        0x2510 => l(0, 0, 1, 1),
        0x2511 => l(0, 0, 1, 2),
        0x2512 => l(0, 0, 2, 1),
        0x2513 => l(0, 0, 2, 2),
        0x2514 => l(1, 1, 0, 0),
        0x2515 => l(1, 2, 0, 0),
        0x2516 => l(2, 1, 0, 0),
        0x2517 => l(2, 2, 0, 0),
        0x2518 => l(1, 0, 0, 1),
        0x2519 => l(1, 0, 0, 2),
        0x251A => l(2, 0, 0, 1),
        0x251B => l(2, 0, 0, 2),
        0x251C..=0x2522 => l(1, if u == 0x251D || u == 0x2522 { 2 } else { 1 }, 1, 0),
        0x2523 => l(2, 2, 2, 0),
        0x2524..=0x252A => l(1, 0, 1, if u == 0x2525 || u == 0x252A { 2 } else { 1 }),
        0x252B => l(2, 0, 2, 2),
        0x252C..=0x2532 => l(0, 1, 1, 1),
        0x2533 => l(0, 2, 2, 2),
        0x2534..=0x253A => l(1, 1, 0, 1),
        0x253B => l(2, 2, 0, 2),
        0x253C..=0x254A => l(1, 1, 1, 1),
        0x254B => l(2, 2, 2, 2),
        0x2550 => l(0, 3, 0, 3),
        0x2551 => l(3, 0, 3, 0),
        0x2552..=0x2554 => l(0, 3, 3, 0),
        0x2555..=0x2557 => l(0, 0, 3, 3),
        0x2558..=0x255A => l(3, 3, 0, 0),
        0x255B..=0x255D => l(3, 0, 0, 3),
        0x255E..=0x2560 => l(3, 3, 3, 0),
        0x2561..=0x2563 => l(3, 0, 3, 3),
        0x2564..=0x2566 => l(0, 3, 3, 3),
        0x2567..=0x2569 => l(3, 3, 0, 3),
        0x256A..=0x256C => l(3, 3, 3, 3),
        // rounded corners: drawn square, which joins cleanly in a grid
        0x256D => l(0, 1, 1, 0),
        0x256E => l(0, 0, 1, 1),
        0x256F => l(1, 0, 0, 1),
        0x2570 => l(1, 1, 0, 0),
        0x2574 => l(0, 0, 0, 1),
        0x2575 => l(1, 0, 0, 0),
        0x2576 => l(0, 1, 0, 0),
        0x2577 => l(0, 0, 1, 0),
        0x2578 => l(0, 0, 0, 2),
        0x2579 => l(2, 0, 0, 0),
        0x257A => l(0, 2, 0, 0),
        0x257B => l(0, 0, 2, 0),
        0x257C => l(0, 2, 0, 1),
        0x257D => l(1, 0, 2, 0),
        0x257E => l(0, 1, 0, 2),
        0x257F => l(2, 0, 1, 0),
        _ => None,
    }
}

/// Coverage for a cell of `w` x `h`, or None when the font should draw it.
pub fn render(c: char, w: i32, h: i32) -> Option<Vec<u8>> {
    let (wu, hu) = (w as usize, h as usize);
    let mut cov = vec![0u8; wu * hu];
    let mut fill = |x0: i32, y0: i32, x1: i32, y1: i32, v: u8| {
        for y in y0.max(0)..y1.min(h) {
            for x in x0.max(0)..x1.min(w) {
                cov[y as usize * wu + x as usize] = v;
            }
        }
    };
    let u = c as u32;
    if let Some(a) = arms(c) {
        let t = (w / 8).max(1);
        let g = ((t + 1) / 2).max(1);
        let (cx, cy) = (w / 2, h / 2);
        let weight = |k: u8| if k == 2 { t * 2 } else { t };
        // the bands a line of kind k occupies across its axis, centered on c
        let bands = |c: i32, k: u8| -> Vec<(i32, i32)> {
            match k {
                0 => vec![],
                3 => vec![(c - g - t, c - g), (c + g, c + g + t)],
                k => {
                    let s = weight(k);
                    vec![(c - s / 2, c - s / 2 + s)]
                }
            }
        };
        // how far past the center an arm must reach to cover the crossing line
        let ext = |k: u8| match k {
            0 => 0,
            3 => t + g,
            k => weight(k) - weight(k) / 2,
        };
        let across_h = ext(a[1].max(a[3]).min(3));
        let across_v = ext(a[0].max(a[2]).min(3));
        for (x0, x1) in bands(cx, a[0]) {
            fill(x0, 0, x1, cy + across_h, 255);
        }
        for (x0, x1) in bands(cx, a[2]) {
            fill(x0, cy - across_h, x1, h, 255);
        }
        for (y0, y1) in bands(cy, a[1]) {
            fill(cx - across_v, y0, w, y1, 255);
        }
        for (y0, y1) in bands(cy, a[3]) {
            fill(0, y0, cx + across_v, y1, 255);
        }
        return Some(cov);
    }
    let eighth_h = |n: i32| (h * n + 4) / 8;
    let eighth_w = |n: i32| (w * n + 4) / 8;
    let (hw, hh) = (w / 2, h / 2);
    match u {
        0x2580 => fill(0, 0, w, hh, 255),
        0x2581..=0x2588 => {
            let n = (u - 0x2580) as i32;
            fill(0, h - eighth_h(n), w, h, 255)
        }
        0x2589..=0x258F => {
            let n = 8 - (u - 0x2588) as i32;
            fill(0, 0, eighth_w(n), h, 255)
        }
        0x2590 => fill(hw, 0, w, h, 255),
        0x2591 => fill(0, 0, w, h, 64),
        0x2592 => fill(0, 0, w, h, 128),
        0x2593 => fill(0, 0, w, h, 192),
        0x2594 => fill(0, 0, w, eighth_h(1), 255),
        0x2595 => fill(w - eighth_w(1), 0, w, h, 255),
        0x2596..=0x259F => {
            // quadrants: upper left, upper right, lower left, lower right
            let q: [bool; 4] = match u {
                0x2596 => [false, false, true, false],
                0x2597 => [false, false, false, true],
                0x2598 => [true, false, false, false],
                0x2599 => [true, false, true, true],
                0x259A => [true, false, false, true],
                0x259B => [true, true, true, false],
                0x259C => [true, true, false, true],
                0x259D => [false, true, false, false],
                0x259E => [false, true, true, false],
                _ => [false, true, true, true],
            };
            if q[0] {
                fill(0, 0, hw, hh, 255);
            }
            if q[1] {
                fill(hw, 0, w, hh, 255);
            }
            if q[2] {
                fill(0, hh, hw, h, 255);
            }
            if q[3] {
                fill(hw, hh, w, h, 255);
            }
        }
        _ => return None,
    }
    Some(cov)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_reach_the_edges() {
        let (w, h) = (10, 20);
        let cov = render('┼', w, h).unwrap();
        let at = |x: i32, y: i32| cov[(y * w + x) as usize];
        assert_eq!(at(5, 0), 255);
        assert_eq!(at(5, h - 1), 255);
        assert_eq!(at(0, 10), 255);
        assert_eq!(at(w - 1, 10), 255);
        assert_eq!(at(0, 0), 0);
    }

    #[test]
    fn blocks() {
        let cov = render('▄', 8, 16).unwrap();
        assert_eq!(cov[0], 0);
        assert_eq!(cov[15 * 8], 255);
        assert!(render('a', 8, 16).is_none());
    }
}
