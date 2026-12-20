//! Tabs and splits: each tab holds a tree of panes; a split divides its
//! area in two, side by side or stacked, with a one-cell divider between.

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Rect {
    pub col: usize,
    pub row: usize,
    pub cols: usize,
    pub lines: usize,
}

impl Rect {
    pub fn contains(&self, col: usize, row: usize) -> bool {
        col >= self.col && col < self.col + self.cols && row >= self.row && row < self.row + self.lines
    }
}

pub enum Node {
    Leaf(usize),
    /// `side`: a and b side by side (the divider runs down), else stacked.
    Split { side: bool, ratio: f32, a: Box<Node>, b: Box<Node> },
}

/// A divider line: its first cell, its length, and whether it runs down.
#[derive(Debug, PartialEq, Eq)]
pub struct Divider {
    pub col: usize,
    pub row: usize,
    pub len: usize,
    pub down: bool,
}

impl Node {
    /// Pane ids, left to right / top to bottom.
    pub fn leaves(&self, out: &mut Vec<usize>) {
        match self {
            Node::Leaf(id) => out.push(*id),
            Node::Split { a, b, .. } => {
                a.leaves(out);
                b.leaves(out);
            }
        }
    }

    pub fn first(&self) -> usize {
        match self {
            Node::Leaf(id) => *id,
            Node::Split { a, .. } => a.first(),
        }
    }

    pub fn contains(&self, id: usize) -> bool {
        match self {
            Node::Leaf(x) => *x == id,
            Node::Split { a, b, .. } => a.contains(id) || b.contains(id),
        }
    }

    /// Put pane `new` next to pane `at` (after it). False when `at` is not here.
    pub fn split(&mut self, at: usize, new: usize, side: bool) -> bool {
        match self {
            Node::Leaf(x) if *x == at => {
                *self = Node::Split { side, ratio: 0.5, a: Box::new(Node::Leaf(at)), b: Box::new(Node::Leaf(new)) };
                true
            }
            Node::Leaf(_) => false,
            Node::Split { a, b, .. } => a.split(at, new, side) || b.split(at, new, side),
        }
    }

    /// Take a pane out; its sibling takes the space. None when nothing is left.
    pub fn remove(self, id: usize) -> Option<Node> {
        match self {
            Node::Leaf(x) => (x != id).then_some(Node::Leaf(x)),
            Node::Split { side, ratio, a, b } => match (a.remove(id), b.remove(id)) {
                (Some(a), Some(b)) => Some(Node::Split { side, ratio, a: Box::new(a), b: Box::new(b) }),
                (Some(n), None) | (None, Some(n)) => Some(n),
                (None, None) => None,
            },
        }
    }

    /// Move the nearest divider of this kind around pane `id` by `by` of
    /// the split's size. True when one moved.
    pub fn grow(&mut self, id: usize, side: bool, by: f32) -> bool {
        match self {
            Node::Leaf(_) => false,
            Node::Split { side: s, ratio, a, b } => {
                if a.grow(id, side, by) || b.grow(id, side, by) {
                    return true;
                }
                if *s == side && (a.contains(id) || b.contains(id)) {
                    *ratio = (*ratio + by).clamp(0.1, 0.9);
                    return true;
                }
                false
            }
        }
    }

    /// Lay the tree out in `r`: each pane's cells, and the dividers.
    pub fn place(&self, r: Rect, rects: &mut Vec<(usize, Rect)>, dividers: &mut Vec<Divider>) {
        match self {
            Node::Leaf(id) => rects.push((*id, r)),
            Node::Split { side, ratio, a, b } => {
                let total = if *side { r.cols } else { r.lines };
                let avail = total.saturating_sub(1);
                let first = ((avail as f32 * ratio).round() as usize).clamp(1, avail.saturating_sub(1).max(1));
                let second = avail.saturating_sub(first).max(1);
                if *side {
                    a.place(Rect { cols: first, ..r }, rects, dividers);
                    dividers.push(Divider { col: r.col + first, row: r.row, len: r.lines, down: true });
                    b.place(Rect { col: r.col + first + 1, cols: second, ..r }, rects, dividers);
                } else {
                    a.place(Rect { lines: first, ..r }, rects, dividers);
                    dividers.push(Divider { col: r.col, row: r.row + first, len: r.cols, down: false });
                    b.place(Rect { row: r.row + first + 1, lines: second, ..r }, rects, dividers);
                }
            }
        }
    }
}

fn overlap(a: usize, alen: usize, b: usize, blen: usize) -> usize {
    (a + alen).min(b + blen).saturating_sub(a.max(b))
}

/// The pane next to `from` in a direction (dx, dy of -1, 0 or 1): the
/// closest one that lines up with it, the longest shared edge first.
pub fn neighbour(rects: &[(usize, Rect)], from: usize, dx: i32, dy: i32) -> Option<usize> {
    let f = rects.iter().find(|(i, _)| *i == from)?.1;
    rects
        .iter()
        .filter(|(i, _)| *i != from)
        .filter_map(|(i, r)| {
            let (gap, shared) = if dx != 0 {
                let gap = if dx > 0 { r.col as i64 - (f.col + f.cols) as i64 } else { f.col as i64 - (r.col + r.cols) as i64 };
                (gap, overlap(f.row, f.lines, r.row, r.lines))
            } else {
                let gap = if dy > 0 { r.row as i64 - (f.row + f.lines) as i64 } else { f.row as i64 - (r.row + r.lines) as i64 };
                (gap, overlap(f.col, f.cols, r.col, r.cols))
            };
            (gap >= 0 && shared > 0).then_some((gap, -(shared as i64), *i))
        })
        .min()
        .map(|t| t.2)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(n: &Node, cols: usize, lines: usize) -> (Vec<(usize, Rect)>, Vec<Divider>) {
        let (mut r, mut d) = (Vec::new(), Vec::new());
        n.place(Rect { col: 0, row: 0, cols, lines }, &mut r, &mut d);
        (r, d)
    }

    #[test]
    fn split_and_place() {
        let mut n = Node::Leaf(1);
        assert!(n.split(1, 2, true));
        assert!(n.split(2, 3, false));
        let (r, d) = layout(&n, 81, 24);
        assert_eq!(r[0], (1, Rect { col: 0, row: 0, cols: 40, lines: 24 }));
        assert_eq!(r[1], (2, Rect { col: 41, row: 0, cols: 40, lines: 12 }));
        assert_eq!(r[2], (3, Rect { col: 41, row: 13, cols: 40, lines: 11 }));
        assert_eq!(d[0], Divider { col: 40, row: 0, len: 24, down: true });
        assert_eq!(d[1], Divider { col: 41, row: 12, len: 40, down: false });
        // every cell is a pane or a divider, once
        let cells: usize = r.iter().map(|(_, r)| r.cols * r.lines).sum::<usize>() + d.iter().map(|d| d.len).sum::<usize>();
        assert_eq!(cells, 81 * 24);
    }

    #[test]
    fn neighbours() {
        let mut n = Node::Leaf(1);
        n.split(1, 2, true);
        n.split(2, 3, false);
        let (r, _) = layout(&n, 81, 24);
        assert_eq!(neighbour(&r, 1, 1, 0), Some(2));
        assert_eq!(neighbour(&r, 3, -1, 0), Some(1));
        assert_eq!(neighbour(&r, 2, 0, 1), Some(3));
        assert_eq!(neighbour(&r, 3, 0, -1), Some(2));
        assert_eq!(neighbour(&r, 1, -1, 0), None);
    }

    #[test]
    fn remove_and_grow() {
        let mut n = Node::Leaf(1);
        n.split(1, 2, true);
        n.split(2, 3, false);
        assert!(n.grow(3, true, 0.1));
        let (r, _) = layout(&n, 81, 24);
        assert_eq!(r[0].1.cols, 48);
        let n = n.remove(2).unwrap();
        let mut ids = Vec::new();
        n.leaves(&mut ids);
        assert_eq!(ids, vec![1, 3]);
        let n = n.remove(1).unwrap();
        assert!(matches!(n, Node::Leaf(3)));
        assert!(n.remove(3).is_none());
    }
}
