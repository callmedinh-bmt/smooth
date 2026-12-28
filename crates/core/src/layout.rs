//! Where the islands go: three groups — at the left edge, in the middle of the screen, and at the right edge.

use crate::{rect, Rect};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Item<K> {
    pub kind: K,
    pub w: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed<K> {
    pub kind: K,
    pub x: f32,
    pub w: f32,
}

/// A row of islands, centred as a whole.
pub fn row<K: Copy>(items: &[Item<K>], width: f32, gap: f32) -> Vec<Placed<K>> {
    let total = items.iter().map(|i| i.w + gap).sum::<f32>() - gap;
    let mut x = ((width - total) / 2.0).round();
    let mut out = Vec::with_capacity(items.len());
    for i in items {
        out.push(Placed { kind: i.kind, x, w: i.w });
        x += i.w + gap;
    }
    out
}

/// Three groups: one against the left edge, one in the middle of the screen, one against the right edge.
pub fn sides<K: Copy>(left: &[Item<K>], centre: &[Item<K>], right: &[Item<K>], width: f32, gap: f32, margin: f32) -> Vec<Placed<K>> {
    let group_w = |g: &[Item<K>]| if g.is_empty() { 0.0 } else { g.iter().map(|i| i.w).sum::<f32>() + gap * (g.len() - 1) as f32 };
    let (lw, cw, rw) = (group_w(left), group_w(centre), group_w(right));
    let lx = margin;
    let rx = (width - margin - rw).floor();
    let left_end = if left.is_empty() { margin - gap } else { lx + lw };
    let right_start = if right.is_empty() { width - margin + gap } else { rx };
    let min_cx = left_end + gap;
    let max_cx = (right_start - gap - cw).max(min_cx);
    let cx = ((width - cw) / 2.0).round().clamp(min_cx, max_cx);
    let mut out = Vec::with_capacity(left.len() + centre.len() + right.len());
    let mut push = |g: &[Item<K>], mut x: f32| {
        for i in g {
            out.push(Placed { kind: i.kind, x, w: i.w });
            x += i.w + gap;
        }
    };
    push(left, lx);
    push(centre, cx);
    push(right, rx);
    out
}

/// One island of a row takes a different width and the others make room for it. `hold` says which
/// point of it stays where it was: 0 is the left edge, 1 the right one. Neighbours move only when
/// pushed; who no longer fits is left out.
pub fn grow<K: Copy + PartialEq>(row: &[Placed<K>], who: K, w: f32, hold: f32, width: f32, gap: f32, margin: f32) -> Vec<Placed<K>> {
    let Some(at) = row.iter().position(|p| p.kind == who) else { return row.to_vec() };
    let (old, last) = (row[at], (width - margin - w).max(margin));
    let new = Placed { x: (old.x + (old.w - w) * hold).round().clamp(margin, last), w, ..old };
    let mut out = vec![new];
    let mut edge = new.x;
    for p in row[..at].iter().rev() {
        let px = p.x.min(edge - gap - p.w);
        if px < margin {
            break;
        }
        out.insert(0, Placed { x: px, ..*p });
        edge = px;
    }
    let mut edge = new.x + new.w;
    for p in &row[at + 1..] {
        let px = p.x.max(edge + gap);
        if px + p.w > width - margin {
            break;
        }
        out.push(Placed { x: px, ..*p });
        edge = px + p.w;
    }
    out
}

/// How many apps fit. With overflow one slot goes to the "more" button.
pub fn fit_apps(count: usize, slot: f32, pad: f32, room: f32) -> usize {
    let slots = ((room - pad) / slot).floor().max(1.0) as usize;
    if count <= slots {
        count
    } else {
        slots.saturating_sub(1)
    }
}

/// Where a dragged thing belongs, given the centres of all things in order (its own included).
/// A neighbour gives way only once the pointer passes its centre.
pub fn drop_index(centres: &[f32], from: usize, x: f32) -> usize {
    let mut i = from;
    while i + 1 < centres.len() && x > centres[i + 1] {
        i += 1;
    }
    while i > 0 && x < centres[i - 1] {
        i -= 1;
    }
    i
}

pub fn move_item<T>(v: &mut Vec<T>, from: usize, to: usize) {
    if from != to && from < v.len() && to < v.len() {
        let x = v.remove(from);
        v.insert(to, x);
    }
}

/// Where a window of that size goes when it is dropped at a point: around it, but never over the
/// edges of `work`, and no larger than that.
pub fn land(size: (f32, f32), at: (f32, f32), work: Rect) -> Rect {
    let (w, h) = (size.0.min(work.w), size.1.min(work.h));
    let within = |v: f32, a: f32, b: f32| v.clamp(a, b.max(a)).round();
    rect(within(at.0 - w / 2.0, work.x, work.right() - w), within(at.1 - h / 2.0, work.y, work.bottom() - h), w, h)
}

/// Tight bounding box `(x, y, w, h)` covering `boxes`, clamped to `0..w` and `0..h`.
/// Empty input yields `(0, 0, 1, 1)` so an input window stays tiny and never spans the screen.
pub fn input_bounds(boxes: &[(i32, i32, i32, i32, i32)], w: i32, h: i32) -> (i32, i32, i32, i32) {
    let (mw, mh) = (w.max(0), h.max(0));
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for &(l, t, r, b, _) in boxes {
        let (l, t, r, b) = (l.clamp(0, mw), t.clamp(0, mh), r.clamp(0, mw), b.clamp(0, mh));
        if r > l && b > t {
            min_x = min_x.min(l);
            min_y = min_y.min(t);
            max_x = max_x.max(r);
            max_y = max_y.max(b);
        }
    }
    if min_x < max_x && min_y < max_y {
        (min_x, min_y, max_x - min_x, max_y - min_y)
    } else {
        (0, 0, 1, 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_dropped_window_stays_on_its_screen() {
        let work = rect(-1920.0, 360.0, 1920.0, 1040.0);
        assert_eq!(land((800.0, 600.0), (-960.0, 880.0), work), rect(-1360.0, 580.0, 800.0, 600.0));
        assert_eq!(land((800.0, 600.0), (-1919.0, 361.0), work), rect(-1920.0, 360.0, 800.0, 600.0));
        assert_eq!(land((800.0, 600.0), (-1.0, 1399.0), work), rect(-800.0, 800.0, 800.0, 600.0));
        assert_eq!(land((2560.0, 1400.0), (-5.0, 900.0), work), work);
    }
    fn it(k: char, w: f32) -> Item<char> {
        Item { kind: k, w }
    }
    fn even(p: &[Placed<char>]) -> bool {
        p.windows(2).all(|w| (w[1].x - w[0].x - w[0].w - 8.0).abs() < 1e-3)
    }
    #[test]
    fn the_row_is_centred_whatever_is_in_it() {
        for items in [vec![it('p', 230.0)], vec![it('s', 232.0), it('p', 230.0), it('a', 346.0), it('i', 96.0)], vec![it('p', 200.0), it('a', 300.0)]] {
            let p = row(&items, 1920.0, 8.0);
            let last = p.last().unwrap();
            assert!(even(&p) && p.len() == items.len(), "{p:?}");
            assert!((p[0].x - (1920.0 - last.x - last.w)).abs() <= 1.0, "{p:?}");
        }
    }
    #[test]
    fn neighbours_step_back_from_the_one_that_grows() {
        let r = row(&[it('s', 200.0), it('p', 200.0), it('a', 300.0)], 1200.0, 8.0);
        let p = grow(&r, 'p', 400.0, 0.5, 1200.0, 8.0, 8.0);
        assert!(even(&p) && p.len() == 3);
        assert_eq!(p[1].x + 200.0, r[1].x + 100.0, "it stays over the same place");
        // The one at the end grows outwards and nobody has to move.
        let p = grow(&r, 's', 300.0, 1.0, 1200.0, 8.0, 8.0);
        assert_eq!((p[0].x + p[0].w, p[1], p[2]), (r[0].x + r[0].w, r[1], r[2]));
    }
    #[test]
    fn what_grows_stays_on_the_screen() {
        let r = row(&[it('w', 100.0), it('s', 200.0), it('p', 200.0), it('a', 300.0)], 1000.0, 8.0);
        let p = grow(&r, 's', 400.0, 1.0, 1000.0, 8.0, 8.0);
        assert_eq!(p[0], Placed { kind: 's', x: 8.0, w: 400.0 });
        assert!(even(&p) && p.last().unwrap().x + p.last().unwrap().w <= 992.0);
        assert_eq!(p.iter().map(|p| p.kind).collect::<String>(), "spa", "the outermost gives way");
    }
    #[test]
    fn overflow_keeps_room_for_more() {
        assert_eq!(fit_apps(5, 40.0, 10.0, 210.0), 5);
        assert_eq!(fit_apps(6, 40.0, 10.0, 210.0), 4);
        assert_eq!(fit_apps(3, 40.0, 10.0, 0.0), 0);
    }
    #[test]
    fn neighbours_wait_for_the_pointer() {
        let c = [20.0, 60.0, 100.0, 140.0];
        assert_eq!(drop_index(&c, 1, 95.0), 1);
        assert_eq!(drop_index(&c, 1, 101.0), 2);
        assert_eq!(drop_index(&c, 1, 500.0), 3);
        assert_eq!(drop_index(&c, 3, 19.0), 0);
        let mut v = vec![1, 2, 3, 4];
        move_item(&mut v, 0, 2);
        assert_eq!(v, [2, 3, 1, 4]);
    }
    #[test]
    fn input_bounds_tightly_wraps_active_regions() {
        assert_eq!(input_bounds(&[], 1920, 1080), (0, 0, 1, 1));
        assert_eq!(input_bounds(&[(500, 500, 500, 520, 0), (-50, -50, -10, -10, 0)], 1920, 1080), (0, 0, 1, 1));
        let bar_and_panel = [(400, 1020, 1520, 1080, 20), (760, 420, 1160, 1020, 24)];
        let b = input_bounds(&bar_and_panel, 1920, 1080);
        assert_eq!(b, (400, 420, 1120, 660));
        assert!(b.2 < 1920 && b.3 < 1080);
        assert_eq!(input_bounds(&[(-40, 1030, 2000, 1120, 18)], 1920, 1080), (0, 1030, 1920, 50));
    }
    #[test]
    fn sides_places_three_groups_at_edges_and_middle() {
        let left = [it('a', 80.0), it('b', 100.0)];
        let centre = [it('c', 220.0), it('d', 80.0)];
        let right = [it('e', 120.0), it('f', 180.0)];
        let p = sides(&left, &centre, &right, 1920.0, 8.0, 8.0);
        assert_eq!(p.iter().map(|x| x.kind).collect::<String>(), "abcdef");
        assert_eq!(p[0].x, 8.0);
        assert!(even(&p[..2]) && even(&p[2..4]) && even(&p[4..6]), "{p:?}");
        let centre_mid = (p[2].x + p[3].x + p[3].w) / 2.0;
        assert!((centre_mid - 960.0).abs() <= 1.0, "{p:?}");
        let right_end = p[5].x + p[5].w;
        assert!((right_end - (1920.0 - 8.0)).abs() <= 1.0, "{p:?}");
        assert!(p[1].x + p[1].w + 8.0 <= p[2].x && p[3].x + p[3].w + 8.0 <= p[4].x);

        // Empty groups are valid.
        assert!(sides::<char>(&[], &[], &[], 1920.0, 8.0, 8.0).is_empty());
        let only_l = sides(&left, &[], &[], 1920.0, 8.0, 8.0);
        assert_eq!((only_l.len(), only_l[0].x), (2, 8.0));
        assert!(even(&only_l));
        let only_c = sides(&[], &centre, &[], 1920.0, 8.0, 8.0);
        assert_eq!(only_c.len(), 2);
        assert!(((only_c[0].x + only_c[1].x + only_c[1].w) / 2.0 - 960.0).abs() <= 1.0);
        let only_r = sides(&[], &[], &right, 1920.0, 8.0, 8.0);
        assert_eq!(only_r.len(), 2);
        assert!((only_r[1].x + only_r[1].w - 1912.0).abs() <= 1.0);
        let edges = sides(&left, &[], &right, 1920.0, 8.0, 8.0);
        assert_eq!(edges.iter().map(|x| x.kind).collect::<String>(), "abef");
        assert_eq!(edges[0].x, 8.0);
        assert!((edges[3].x + edges[3].w - 1912.0).abs() <= 1.0);
    }
    #[test]
    fn sides_nudges_centre_only_when_edges_crowd_it() {
        // Heavy left pushes centre to the right just enough to keep `gap`.
        let p = sides(&[it('l', 520.0)], &[it('c', 200.0)], &[it('r', 150.0)], 1000.0, 8.0, 8.0);
        assert_eq!(p.iter().map(|x| x.kind).collect::<String>(), "lcr");
        assert_eq!(p[0].x, 8.0);
        assert!((p[2].x + p[2].w - 992.0).abs() <= 1.0);
        assert!((p[1].x - (p[0].x + p[0].w + 8.0)).abs() <= 1.0, "nudged right just enough: {p:?}");
        assert!(p[1].x + p[1].w + 8.0 <= p[2].x + 1e-3, "{p:?}");

        // Heavy right pushes centre to the left just enough to keep `gap`.
        let p = sides(&[it('l', 150.0)], &[it('c', 200.0)], &[it('r', 520.0)], 1000.0, 8.0, 8.0);
        assert_eq!(p[0].x, 8.0);
        assert!((p[2].x + p[2].w - 992.0).abs() <= 1.0);
        assert!((p[1].x + p[1].w + 8.0 - p[2].x).abs() <= 1.0, "nudged left just enough: {p:?}");
        assert!(p[0].x + p[0].w + 8.0 <= p[1].x + 1e-3, "{p:?}");
    }
    #[test]
    fn sides_invariants_across_sizes_and_random_inputs() {
        let mut seed = 0x1a2b_3c4d_5e6f_7788u64;
        let mut next = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            seed >> 32
        };
        let widths = [800.0, 1080.0, 1366.0, 1536.4, 1920.0, 2560.0];
        for case in 0..120 {
            let width = widths[case % widths.len()];
            let gap = [4.0, 8.0, 12.0][(next() as usize) % 3];
            let margin = [0.0, 8.0, 16.0][(next() as usize) % 3];
            let mut mk = |base: usize, max_n: usize, max_w: u64| -> Vec<Item<usize>> {
                let n = (next() as usize) % (max_n + 1);
                (0..n).map(|i| Item { kind: base + i, w: (20 + next() % max_w) as f32 }).collect()
            };
            let left = mk(0, 4, 120);
            let centre = mk(10, 3, 120);
            let right = mk(20, 4, 120);
            let group_w = |g: &[Item<usize>]| if g.is_empty() { 0.0 } else { g.iter().map(|i| i.w).sum::<f32>() + gap * (g.len() - 1) as f32 };
            let non_empty = [!left.is_empty(), !centre.is_empty(), !right.is_empty()].into_iter().filter(|b| *b).count();
            let needed = group_w(&left) + group_w(&centre) + group_w(&right) + gap * non_empty.saturating_sub(1) as f32;
            if needed > width - 2.0 * margin {
                continue;
            }
            let p = sides(&left, &centre, &right, width, gap, margin);
            let expected: Vec<usize> = left.iter().chain(&centre).chain(&right).map(|i| i.kind).collect();
            assert_eq!(p.iter().map(|x| x.kind).collect::<Vec<_>>(), expected);
            if p.is_empty() {
                continue;
            }
            for w in p.windows(2) {
                assert!(w[0].x + w[0].w + gap <= w[1].x + 1e-2, "overlap on {width}: {p:?}");
            }
            assert!(p[0].x >= margin - 1e-2 && p.last().unwrap().x + p.last().unwrap().w <= width - margin + 1.0, "{p:?}");
            if !left.is_empty() {
                assert!((p[0].x - margin).abs() <= 1e-2, "{p:?}");
                assert!(p[..left.len()].windows(2).all(|w| (w[1].x - w[0].x - w[0].w - gap).abs() < 1e-2));
            }
            if !right.is_empty() {
                let rs = left.len() + centre.len();
                let last = p.last().unwrap();
                assert!((last.x + last.w - (width - margin)).abs() <= 1.0, "{p:?}");
                assert!(p[rs..].windows(2).all(|w| (w[1].x - w[0].x - w[0].w - gap).abs() < 1e-2));
            }
            if !centre.is_empty() {
                let cs = left.len();
                let ce = cs + centre.len();
                assert!(p[cs..ce].windows(2).all(|w| (w[1].x - w[0].x - w[0].w - gap).abs() < 1e-2));
                let cw = group_w(&centre);
                let ideal = ((width - cw) / 2.0).round();
                let left_end = if left.is_empty() { margin - gap } else { p[cs - 1].x + p[cs - 1].w };
                let right_start = if right.is_empty() { width - margin + gap } else { p[ce].x };
                if left_end + gap <= ideal && ideal + cw + gap <= right_start {
                    assert!((p[cs].x - ideal).abs() <= 1.0, "centre should stay centred: {p:?}");
                }
            }
        }
    }
    #[test]
    fn grow_leaves_distant_groups_in_place() {
        let base = vec![Placed { kind: 'l', x: 8.0, w: 100.0 }, Placed { kind: 'c', x: 900.0, w: 120.0 }, Placed { kind: 'r', x: 1712.0, w: 200.0 }];
        // Growing the centre without touching edges must not pull them inward.
        let p = grow(&base, 'c', 300.0, 0.5, 1920.0, 8.0, 8.0);
        assert_eq!(p.len(), 3);
        assert_eq!(p[0], base[0], "left group stays at the left edge");
        assert_eq!(p[2], base[2], "right group stays at the right edge");
        assert_eq!(p[1], Placed { kind: 'c', x: 810.0, w: 300.0 });

        // Growing the right island to collide with centre pushes centre, not the distant left.
        let p = grow(&base, 'r', 950.0, 1.0, 1920.0, 8.0, 8.0);
        assert_eq!(p.len(), 3);
        assert_eq!(p[2], Placed { kind: 'r', x: 962.0, w: 950.0 });
        assert_eq!(p[1], Placed { kind: 'c', x: 962.0 - 8.0 - 120.0, w: 120.0 });
        assert_eq!(p[0], base[0], "distant left group is not pulled");

        // Growing the left island to collide with centre pushes centre, not the distant right.
        let p = grow(&base, 'l', 950.0, 0.0, 1920.0, 8.0, 8.0);
        assert_eq!(p.len(), 3);
        assert_eq!(p[0], Placed { kind: 'l', x: 8.0, w: 950.0 });
        assert_eq!(p[1], Placed { kind: 'c', x: 8.0 + 950.0 + 8.0, w: 120.0 });
        assert_eq!(p[2], base[2], "distant right group is not pulled");

        // Property check with deterministic PRNG: never overlaps, stays on screen, never pulls items toward `who`.
        let mut seed = 0x9988_7766_5544_3322u64;
        let mut next = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            seed >> 32
        };
        for width in [800.0, 1366.0, 1920.0] {
            for _ in 0..30 {
                let mut x = 8.0;
                let mut items = vec![];
                for k in 0..5usize {
                    let w = (40 + next() % 100) as f32;
                    let extra = (next() % 180) as f32;
                    if x + extra + w > width - 8.0 {
                        break;
                    }
                    if k > 0 {
                        x += extra;
                    }
                    items.push(Placed { kind: k, x, w });
                    x += w + 8.0;
                }
                if items.is_empty() {
                    continue;
                }
                let at = (next() as usize) % items.len();
                let who = items[at].kind;
                let max_w = (width as u64).saturating_sub(16).max(60);
                let new_w = (60 + next() % (max_w - 60 + 1)) as f32;
                let hold = [0.0, 0.5, 1.0][(next() as usize) % 3];
                let res = grow(&items, who, new_w, hold, width, 8.0, 8.0);
                let g = res.iter().find(|p| p.kind == who).unwrap();
                assert_eq!(g.w, new_w);
                assert!(g.x >= 8.0 - 1e-2 && g.x + g.w <= width - 8.0 + 1e-2, "{res:?}");
                for w in res.windows(2) {
                    assert!(w[0].x + w[0].w + 8.0 <= w[1].x + 1e-2, "overlap: {res:?}");
                    assert!(w[0].kind < w[1].kind, "order preserved: {res:?}");
                }
                for p in &res {
                    let orig = items.iter().find(|o| o.kind == p.kind).unwrap();
                    if p.kind < who {
                        assert!(p.x <= orig.x + 1e-2, "left item pulled right: {orig:?} -> {p:?}");
                    } else if p.kind > who {
                        assert!(p.x >= orig.x - 1e-2, "right item pulled left: {orig:?} -> {p:?}");
                    }
                }
            }
        }
    }
}
