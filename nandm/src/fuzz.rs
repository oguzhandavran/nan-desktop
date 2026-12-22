//! Fuzz loops for what NaNDM reads from outside: /etc/nandm/config.toml,
//! session .desktop files and greetd's replies. Random bytes and mutated
//! seeds with a fixed seed (NANDE_FUZZ_ITERS raises the count); none may
//! panic. The cargo-fuzz targets in fuzz/ call the same functions.

#![allow(dead_code)]

pub fn config_toml(data: &[u8]) {
    let _ = toml::from_str::<crate::config::Config>(&String::from_utf8_lossy(data));
}

pub fn session_entry(data: &[u8]) {
    if let Some(s) = crate::sessions::parse_text(&String::from_utf8_lossy(data), "fuzz".into()) {
        let _ = s.command();
    }
}

pub fn greetd_reply(data: &[u8]) {
    let _ = crate::ipc::decode(data);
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

    fn run(f: fn(&[u8]), seeds: &[&str]) {
        let iters: usize = std::env::var("NANDE_FUZZ_ITERS")
            .ok()
            .and_then(|n| n.parse().ok())
            .unwrap_or(3000);
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        const TOKENS: &[&str] = &[
            "\n",
            "=",
            "[",
            "]",
            "\"",
            "%",
            "%%",
            ";",
            "{",
            "}",
            ":",
            ",",
            "\\u",
            "99999999999999999999",
            "\u{0}",
            "ğ",
        ];
        for _ in 0..iters {
            let input: Vec<u8> = if rng.below(4) == 0 {
                (0..rng.below(256)).map(|_| rng.next() as u8).collect()
            } else {
                let mut v = seeds[rng.below(seeds.len())].as_bytes().to_vec();
                for _ in 0..1 + rng.below(6) {
                    let at = rng.below(v.len() + 1);
                    match rng.below(3) {
                        0 if !v.is_empty() => {
                            let i = rng.below(v.len());
                            v[i] = rng.next() as u8;
                        }
                        1 => {
                            let t = TOKENS[rng.below(TOKENS.len())].as_bytes();
                            v.splice(at..at, t.iter().copied());
                        }
                        _ => v.truncate(at),
                    }
                }
                v
            };
            if std::panic::catch_unwind(|| f(&input)).is_err() {
                panic!("panicked on input {:?}", String::from_utf8_lossy(&input));
            }
        }
    }

    #[test]
    fn config_never_panics() {
        run(
            config_toml,
            &[
                include_str!("../config.example.toml"),
                "[security]\nmax_attempts = 3\n",
            ],
        );
    }

    #[test]
    fn sessions_never_panic() {
        run(session_entry, &["[Desktop Entry]\nName=NaNDE\nExec=/usr/bin/nande-session %U --x=%%\nDesktopNames=NaNDE;wlroots;\n", "[Desktop Entry]\nName=X\nExec=\"a b\" 'c'\n"]);
    }

    #[test]
    fn greetd_replies_never_panic() {
        run(
            greetd_reply,
            &[
                r#"{"type":"success"}"#,
                r#"{"type":"error","error_type":"auth_error","description":"bad"}"#,
                r#"{"type":"auth_message","auth_message_type":"secret","auth_message":"Password: "}"#,
            ],
        );
    }
}
