//! 3x3 unlock pattern, driven from the keyboard (the VT has no mouse).
//! Nodes are numbered like a phone keypad:  1 2 3 / 4 5 6 / 7 8 9.

pub const MIN_LEN: usize = 4;

#[derive(Default, Clone)]
pub struct Pattern {
    /// Visited nodes, 0..9, in order.
    pub path: Vec<u8>,
    /// Keyboard cursor for arrow-key drawing.
    pub cursor: u8,
}

impl Pattern {
    pub fn new() -> Self {
        Self { path: Vec::new(), cursor: 4 }
    }

    pub fn clear(&mut self) {
        self.path.clear();
    }

    /// Visit a node. Like a touch pattern, crossing an unvisited node on the
    /// way (e.g. 1 -> 3 passes 2) visits it too.
    pub fn visit(&mut self, n: u8) {
        if n > 8 || self.path.contains(&n) {
            return;
        }
        if let Some(&last) = self.path.last() {
            let (r0, c0) = (last / 3, last % 3);
            let (r1, c1) = (n / 3, n % 3);
            if (r0 + r1) % 2 == 0 && (c0 + c1) % 2 == 0 {
                let mid = (r0 + r1) / 2 * 3 + (c0 + c1) / 2;
                if mid != last && mid != n && !self.path.contains(&mid) {
                    self.path.push(mid);
                }
            }
        }
        self.path.push(n);
        self.cursor = n;
    }

    pub fn undo(&mut self) {
        self.path.pop();
        if let Some(&l) = self.path.last() {
            self.cursor = l;
        }
    }

    pub fn move_cursor(&mut self, dr: i8, dc: i8) {
        let r = (self.cursor / 3) as i8 + dr;
        let c = (self.cursor % 3) as i8 + dc;
        if (0..3).contains(&r) && (0..3).contains(&c) {
            self.cursor = (r * 3 + c) as u8;
        }
    }

    pub fn complete(&self) -> bool {
        self.path.len() >= MIN_LEN
    }
}
