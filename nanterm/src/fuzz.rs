//! Fuzz entry points for what nanterm reads from programs and files: the
//! pty stream's graphics escapes (sixel, kitty), image links and
//! nanterm.toml. None may panic on any bytes.
//!
//! `cargo test` drives them with seeded random and mutated inputs
//! (NANDE_FUZZ_ITERS raises the count); `fuzz/` drives them with
//! cargo-fuzz.

#![allow(dead_code)]

/// The whole pty filter: text, DCS sixel and APC kitty sequences.
pub fn graphics_stream(data: &[u8]) {
    let cols = 1 + data.first().copied().unwrap_or(80) as usize;
    let _ = crate::graphics::fuzz_stream(data, cols);
}

/// A sixel body (after the `q`).
pub fn sixel(data: &[u8]) {
    if let Some(img) = crate::graphics::sixel(data) {
        assert_eq!(img.px.len(), img.w * img.h, "sixel image size");
    }
}

/// Kitty graphics commands, chunked transfers included.
pub fn kitty(data: &[u8]) {
    crate::graphics::fuzz_kitty(data, 80);
}

/// nanterm.toml and the picture-link URIs.
pub fn config_toml(data: &[u8]) {
    let t = String::from_utf8_lossy(data);
    let _ = crate::config::parse(&t);
    let _ = crate::graphics::parse_link(&t);
    let _ = crate::config::color(&t);
}

pub const TARGETS: &[(&str, fn(&[u8]))] = &[
    ("graphics_stream", graphics_stream),
    ("sixel", sixel),
    ("kitty", kitty),
    ("config_toml", config_toml),
];

pub fn corpus(name: &str) -> Vec<&'static [u8]> {
    let c: &[&[u8]] = match name {
        "graphics_stream" => &[
            b"hello \x1b[31mred\x1b[0m\r\n\x1bPq\"1;1;8;6#0;2;100;0;0#0~~~~~~-~~\x1b\\after",
            b"\x1b_Ga=T,f=24,s=2,v=1,i=5;AAAA////\x1b\\\x1b_Ga=q,i=1;\x1b\\\x1bP1$qm\x1b\\\x1b_Xother\x1b\\",
            b"\x1b_Ga=t,f=32,s=1,v=1,i=9,m=1;AAAA\x1b\\\x1b_Gm=0;/w==\x1b\\\x1b_Ga=p,i=9\x1b\\",
        ],
        "sixel" => &[b"\"1;1;10;12#1;1;120;50;100#2;2;0;100;0#1!10~-#2$!5N!5?-", b"#255;2;100;100;100!4096~"],
        "kitty" => &[
            b"a=T,f=24,s=2,v=1,i=5;AAAA////",
            b"a=t,f=32,s=1,v=1,i=9,m=1;AAAA\x1em=0;/w==\x1ea=p,i=9",
            b"a=T,f=100;iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAAAAAA6fptVAAAACklEQVR4nGP4DwABAQEANl9ngAAAAABJRU5ErkJggg==",
            b"a=T,f=32,s=99999999999,v=99999999999;AAAA",
        ],
        "config_toml" => &[
            b"font = \"~/x.ttf\"\nfont_size = 18\n[colors]\nforeground = \"#ffffff\"\npalette = [\"#000000\"]\n",
            b"nanterm-img:7:2",
            b"#a1b2c3",
        ],
        _ => &[],
    };
    c.to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545F4914F6CDD1D)
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n.max(1) as u64) as usize
        }
    }

    const TOKENS: &[&[u8]] = &[
        b"\x1b",
        b"\x1b\\",
        b"\x1bP",
        b"\x1b_G",
        b"q",
        b"\"",
        b"#",
        b"!",
        b"$",
        b"-",
        b";",
        b",",
        b"=",
        b"m=1",
        b"a=T",
        b"f=100",
        b"f=24",
        b"s=",
        b"v=",
        b"i=",
        b"4096",
        b"99999999999999999999",
        b"\x1e",
        b"~",
        b"?",
        b"[",
        b"]",
    ];

    fn run(name: &str, f: fn(&[u8])) {
        let iters: usize = std::env::var("NANDE_FUZZ_ITERS")
            .ok()
            .and_then(|n| n.parse().ok())
            .unwrap_or(3000);
        let seeds = corpus(name);
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ name.len() as u64);
        for _ in 0..iters {
            let input: Vec<u8> = if rng.below(4) == 0 {
                (0..rng.below(512)).map(|_| rng.next() as u8).collect()
            } else {
                let mut v = seeds[rng.below(seeds.len())].to_vec();
                for _ in 0..1 + rng.below(8) {
                    let at = rng.below(v.len() + 1);
                    match rng.below(4) {
                        0 if !v.is_empty() => {
                            let i = rng.below(v.len());
                            v[i] = rng.next() as u8;
                        }
                        1 | 2 => {
                            let t = TOKENS[rng.below(TOKENS.len())];
                            v.splice(at..at, t.iter().copied());
                        }
                        _ => v.truncate(at),
                    }
                }
                v
            };
            if std::panic::catch_unwind(|| f(&input)).is_err() {
                panic!(
                    "fuzz target {name} panicked on input {:?}",
                    String::from_utf8_lossy(&input)
                );
            }
        }
    }

    #[test]
    fn seeds_pass() {
        for (name, f) in TARGETS {
            for s in corpus(name) {
                f(s);
            }
        }
    }

    #[test]
    fn graphics_stream_never_panics() {
        run("graphics_stream", graphics_stream);
    }
    #[test]
    fn sixel_never_panics() {
        run("sixel", sixel);
    }
    #[test]
    fn kitty_never_panics() {
        run("kitty", kitty);
    }
    #[test]
    fn config_never_panics() {
        run("config_toml", config_toml);
    }
}
