//! Where the islands of one screen go.
use crate::state::State;
use crate::ui::Ctx;
use crate::views::bar;
use smooth_compose::painter::Shared;
use smooth_core::config::{Edge, Island};
use smooth_core::layout::{fit_apps, grow, sides, Item, Placed};
use smooth_core::{rect, Rect};

pub const GAP: f32 = 8.0;
pub const MARGIN: f32 = 8.0;
/// The strip kept free for the bar.
pub const STRIP: f32 = bar::PILL_H + MARGIN * 2.0 - 4.0;

/// Places in units of the interface, on a screen of `w`×`h` such units. Fills in `ctx.apps`.
/// `grown`: an island that has turned into a panel of that size; the others make room for it.
pub fn islands(st: &State, sh: &Shared, ctx: &mut Ctx, grown: Option<(Island, (f32, f32))>) -> Vec<(Island, Rect)> {
    let order = &st.cfg.bar.order;
    let mid = order.iter().position(|i| *i == Island::Pill).unwrap_or(0);
    let mut items: Vec<_> = order.iter().map(|i| Item { kind: *i, w: if *i == Island::Apps { 0.0 } else { bar::size(st, sh, *ctx, *i).0 } }).collect();
    // Keep the user's position in the order even when all favourite apps are closed.
    items.retain(|i| !matches!(i.kind, Island::Tray | Island::Docker) || i.w > 0.0 || grown.is_some_and(|(g, _)| g == i.kind));
    // The apps take what the others leave.
    let n = st.tasks_on(ctx.monitor).len();
    loop {
        let others: f32 = items.iter().filter(|i| i.kind != Island::Apps).map(|i| i.w + GAP).sum();
        let (least, room) = (10.0 + bar::SLOT, ctx.w - MARGIN * 2.0 - others);
        ctx.apps = fit_apps(n, bar::SLOT, least, room);
        let apps_w = bar::size(st, sh, *ctx, Island::Apps).0;
        if ctx.apps >= n.min(4) && room >= apps_w {
            break;
        }
        // Too tight: apps matter more than the widgets, and those furthest from the pill go first.
        let far = |i: &Item<Island>| order.iter().position(|o| *o == i.kind).unwrap_or(mid).abs_diff(mid);
        let out =
            items.iter().filter(|i| !i.kind.fixed()).max_by_key(|i| far(i)).map(|i| i.kind).or_else(|| [Island::ShowDesktop, Island::Status].into_iter().find(|k| items.iter().any(|i| i.kind == *k)));
        let Some(out) = out else { break };
        items.retain(|i| i.kind != out);
    }
    for i in items.iter_mut().filter(|i| i.kind == Island::Apps) {
        i.w = bar::size(st, sh, *ctx, Island::Apps).0;
    }
    // Split into three groups, keeping order within each. ShowDesktop always goes last on the right.
    let (mut left, mut centre, mut right) = (vec![], vec![], vec![]);
    let mut show_desktop = None;
    for i in items {
        if i.kind == Island::ShowDesktop {
            show_desktop = Some(i);
        } else if i.kind == Island::Apps {
            centre.push(i);
        } else if i.kind.at_right() {
            right.push(i);
        } else {
            left.push(i);
        }
    }
    right.extend(show_desktop);
    let mut placed = sides(&left, &centre, &right, ctx.w, GAP, MARGIN);
    if let Some((i, s)) = grown {
        // A panel stays anchored to the edge of its group and opens inward.
        let hold = if i == Island::Apps {
            0.5
        } else if i.at_right() {
            1.0
        } else {
            0.0
        };
        let gw = s.0.min((ctx.w - 2.0 * MARGIN).max(1.0));
        placed = grow(&placed, i, gw, hold, ctx.w, GAP, MARGIN);
    }
    let bottom = st.cfg.bar.edge == Edge::Bottom;
    let line = if bottom { ctx.h - MARGIN - bar::PILL_H / 2.0 } else { MARGIN + bar::PILL_H / 2.0 };
    let place = |p: Placed<Island>| {
        let rest = if p.kind == Island::Pill { bar::PILL_H } else { bar::H };
        let max_h = if bottom { line + rest / 2.0 - MARGIN } else { ctx.h - MARGIN - (line - rest / 2.0) }.max(1.0);
        let h = match grown {
            Some((i, s)) if i == p.kind => s.1.min(max_h),
            _ if p.kind == Island::Pill => bar::pill_height(st),
            _ => bar::H,
        };
        // Panels grow away from the edge.
        (p.kind, rect(p.x, if bottom { line + rest / 2.0 - h } else { line - rest / 2.0 }, p.w, h))
    };
    placed.into_iter().map(place).collect()
}

/// Keep the whole row clear, even when a notification makes the pill taller.
pub fn popover(st: &State, ctx: Ctx, from: Rect, size: (f32, f32)) -> Rect {
    let gap = if st.cfg.bar.magnify { 16.0 } else { 10.0 };
    let inset = MARGIN + bar::pill_height(st) + gap;
    let w = size.0.min((ctx.w - 2.0 * MARGIN).max(1.0));
    let h = size.1.min((ctx.h - inset - MARGIN).max(1.0));
    let x = (from.cx() - w / 2.0).clamp(MARGIN, (ctx.w - w - MARGIN).max(MARGIN));
    let y = if st.cfg.bar.edge == Edge::Bottom { ctx.h - inset - h } else { inset };
    rect(x, y, w, h)
}

/// A panel of size `s` that floats next to `from`, away from the edge.
pub fn above(st: &State, ctx: Ctx, from: Rect, s: (f32, f32), gap: f32) -> Rect {
    let x = (from.cx() - s.0 / 2.0).clamp(MARGIN, (ctx.w - s.0 - MARGIN).max(MARGIN));
    let bottom = ctx.h - MARGIN - bar::PILL_H;
    let y = if st.cfg.bar.edge == Edge::Bottom { from.y.min(bottom + 3.0) - gap - s.1 } else { from.bottom().max(MARGIN + bar::PILL_H - 3.0) + gap };
    rect(x, y.clamp(MARGIN, (ctx.h - s.1 - MARGIN).max(MARGIN)), s.0, s.1)
}
/// A menu at a point: beside the pointer, or next to the bar, never off the screen.
pub fn at(st: &State, ctx: Ctx, x: f32, y: f32, s: (f32, f32)) -> Rect {
    let bottom = st.cfg.bar.edge == Edge::Bottom;
    if if bottom { y > ctx.h - STRIP } else { y < STRIP } {
        return above(st, ctx, rect(x, if bottom { ctx.h - STRIP } else { STRIP }, 0.0, 0.0), s, 4.0);
    }
    let top = if y + s.1 > ctx.h - MARGIN { y - s.1 } else { y };
    rect(x.clamp(MARGIN, (ctx.w - s.0 - MARGIN).max(MARGIN)), top.clamp(MARGIN, (ctx.h - s.1 - MARGIN).max(MARGIN)), s.0, s.1)
}
pub fn middle(ctx: Ctx, s: (f32, f32)) -> Rect {
    rect(((ctx.w - s.0) / 2.0).round(), ((ctx.h - s.1) / 2.0 - 12.0).max(MARGIN).round(), s.0, s.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use smooth_compose::Gfx;
    fn screen(w: f32, h: f32) -> (Ctx, State) {
        let look = smooth_platform::util::SystemLook { dark: true, transparency: true, animations: true, h24: true, language: "en", accent: None };
        (Ctx { apps: 0, monitor: 0, w, h }, State::new(Default::default(), look))
    }
    fn shared() -> Shared {
        Gfx::fonts().unwrap()
    }
    #[test]
    fn tray_only_takes_space_for_visible_pins() {
        let sh = shared();
        let (mut ctx, mut st) = screen(1920.0, 1080.0);
        let original = islands(&st, &sh, &mut ctx, None);
        st.cfg.bar.toggle_tray_pin("app:chat:1");
        assert_eq!(islands(&st, &sh, &mut ctx, None), original);
        let mut icon = smooth_platform::tray::Icon::default();
        icon.pin_key = "app:chat:1".into();
        icon.image = Some(smooth_platform::image::Pixels { w: 1, h: 1, bgra: vec![255; 4] }.into());
        st.tray.push(icon);
        let shown = islands(&st, &sh, &mut ctx, None);
        assert!(shown.iter().any(|(i, r)| *i == Island::Tray && r.w > 0.0));
        st.tray[0].hidden = true;
        assert_eq!(islands(&st, &sh, &mut ctx, None), original);
        st.tray[0].hidden = false;
        assert_eq!(islands(&st, &sh, &mut ctx, None), shown);
        for i in 2..=30 {
            let mut other = st.tray[0].clone();
            other.pin_key = format!("app:chat:{i}");
            st.cfg.bar.toggle_tray_pin(&other.pin_key);
            st.tray.push(other);
        }
        let width = bar::size(&st, &sh, ctx, Island::Tray).0;
        assert!(width > 42.0 && width <= ctx.w * 0.2);
    }

    #[test]
    fn neighbours_make_room_for_an_open_panel() {
        let sh = shared();
        for (w, h) in [(1920.0, 1080.0), (2560.0, 1440.0), (1366.0, 768.0), (1080.0, 1920.0)] {
            for grown in [None, Some((Island::Pill, (456.0, 700.0))), Some((Island::Status, (384.0, 500.0)))] {
                let (mut ctx, st) = screen(w, h);
                let v = islands(&st, &sh, &mut ctx, grown);
                assert!(v.iter().any(|i| i.0 == Island::Pill));
                if let Some((i, s)) = grown {
                    let r = v.iter().find(|x| x.0 == i).unwrap().1;
                    assert_eq!((r.w, r.h), s);
                }
                for (i, r) in &v {
                    assert!(r.x >= 0.0 && r.right() <= w && r.y >= 0.0 && r.bottom() <= h, "{i:?} {r:?} on {w}x{h}");
                }
            }
        }
    }
    #[test]
    fn popovers_clear_the_bar_on_both_edges() {
        let sh = shared();
        for (w, h) in [(1920.0, 1080.0), (1366.0, 768.0), (800.0, 600.0), (540.0, 960.0)] {
            let (mut ctx, mut st) = screen(w, h);
            for edge in [Edge::Bottom, Edge::Top] {
                st.cfg.bar.edge = edge;
                let row = islands(&st, &sh, &mut ctx, None);
                for (_, from) in &row {
                    for size in [(640.0, 740.0), (800.0, 478.0), (384.0, 500.0)] {
                        let r = popover(&st, ctx, *from, size);
                        assert!(r.x >= MARGIN && r.right() <= w - MARGIN && r.y >= MARGIN && r.bottom() <= h - MARGIN, "{r:?} on {w}x{h}");
                        for (_, island) in &row {
                            match edge {
                                Edge::Bottom => assert!(r.bottom() + 10.0 <= island.y),
                                Edge::Top => assert!(r.y >= island.bottom() + 10.0),
                            }
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn start_and_search_share_an_anchor() {
        let (ctx, mut st) = screen(1920.0, 1080.0);
        st.cfg.bar.magnify = false;
        let button = rect(902.0, 1033.0, 36.0, 32.0);
        for size in [(640.0, 615.0), (800.0, 478.0)] {
            let r = popover(&st, ctx, button, size);
            assert_eq!((r.w, r.h), size);
            assert_eq!(r.cx(), button.cx());
            assert_eq!(r.bottom(), ctx.h - MARGIN - bar::PILL_H - 10.0);
        }
    }
    #[test]
    fn the_button_for_the_desktop_goes_to_the_corner() {
        let sh = shared();
        let (mut ctx, mut st) = screen(1536.4, 864.0);
        let before = islands(&st, &sh, &mut ctx, None);
        st.cfg.bar.order.push(Island::ShowDesktop);
        let after = islands(&st, &sh, &mut ctx, None);
        let (i, r) = *after.last().unwrap();
        assert_eq!((i, r.w, r.h), (Island::ShowDesktop, bar::H, bar::H));
        assert!((ctx.w - MARGIN - 1.0..=ctx.w - MARGIN).contains(&r.right()));
        assert!((after[after.len() - 2].1.right() + GAP - r.x).abs() <= 1.0);
        // Left-side islands and centred Apps do not move when ShowDesktop is added to the right group.
        for (island, rect) in &before {
            if !island.at_right() {
                let now = after.iter().find(|(k, _)| k == island).unwrap().1;
                assert_eq!(now, *rect, "{island:?} should stay put");
            }
        }
        // It gives way to a panel that needs its place.
        for (w, stays) in [(300.0, true), (1500.0, false)] {
            let v = islands(&st, &sh, &mut ctx, Some((Island::Pill, (w, 500.0))));
            assert_eq!(v.iter().any(|(i, _)| *i == Island::ShowDesktop), stays);
        }
        // Even when placed at the start of `order`, ShowDesktop stays at the outermost right edge.
        st.cfg.bar.order.rotate_right(1);
        assert_eq!(st.cfg.bar.order[0], Island::ShowDesktop);
        let v = islands(&st, &sh, &mut ctx, None);
        let (last_i, last_r) = *v.last().unwrap();
        assert_eq!(last_i, Island::ShowDesktop);
        assert!((ctx.w - MARGIN - 1.0..=ctx.w - MARGIN).contains(&last_r.right()));
    }
    #[test]
    fn islands_split_to_left_middle_and_right() {
        let sh = shared();
        let (mut ctx, st) = screen(1920.0, 1080.0);
        let v = islands(&st, &sh, &mut ctx, None);
        let kinds: Vec<_> = v.iter().map(|(i, _)| *i).collect();
        assert_eq!(kinds, [Island::Disk, Island::Memory, Island::Cpu, Island::Ai, Island::Apps, Island::Status, Island::Pill]);
        let by = |k: Island| v.iter().find(|(i, _)| *i == k).unwrap().1;
        assert_eq!(by(Island::Disk).x, MARGIN);
        assert!((by(Island::Pill).right() - (1920.0 - MARGIN)).abs() <= 1.0);
        assert!((by(Island::Status).right() + GAP - by(Island::Pill).x).abs() <= 1e-2);
        assert!((by(Island::Apps).cx() - 960.0).abs() <= 1.0);
        for pair in v[..4].windows(2) {
            assert!((pair[0].1.right() + GAP - pair[1].1.x).abs() <= 1e-2, "{pair:?}");
        }
        for pair in v.windows(2) {
            assert!(pair[0].1.right() + GAP <= pair[1].1.x + 1e-2, "{pair:?}");
        }
    }
    #[test]
    fn grown_panel_anchors_its_edge_and_leaves_far_groups_alone() {
        let sh = shared();
        let (mut ctx, st) = screen(1920.0, 1080.0);
        let base = islands(&st, &sh, &mut ctx, None);
        let find = |v: &[(Island, Rect)], k: Island| v.iter().find(|(i, _)| *i == k).unwrap().1;

        // Right-edge island keeps its right edge and does not pull left/centre groups.
        let right_open = islands(&st, &sh, &mut ctx, Some((Island::Pill, (456.0, 500.0))));
        assert!((find(&right_open, Island::Pill).right() - find(&base, Island::Pill).right()).abs() <= 1.0);
        for k in [Island::Disk, Island::Memory, Island::Cpu, Island::Ai, Island::Apps] {
            assert_eq!(find(&right_open, k).x, find(&base, k).x, "{k:?} should not move");
        }

        // Left-edge island keeps its left edge and does not pull centre/right groups.
        let left_open = islands(&st, &sh, &mut ctx, Some((Island::Disk, (320.0, 400.0))));
        assert_eq!(find(&left_open, Island::Disk).x, MARGIN);
        for k in [Island::Apps, Island::Status, Island::Pill] {
            assert_eq!(find(&left_open, k).x, find(&base, k).x, "{k:?} should not move");
        }
    }
    #[test]
    fn islands_never_overlap_across_sizes_orders_and_panels() {
        let sh = shared();
        let mut seed = 0xdead_beef_cafe_0001u64;
        let mut next = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            seed >> 32
        };
        let sizes = [(1920.0, 1080.0), (1366.0, 768.0), (1080.0, 1920.0), (800.0, 600.0), (2560.0, 1440.0)];
        for &(w, h) in &sizes {
            for trial in 0..8 {
                let (mut ctx, mut st) = screen(w, h);
                let mut order = st.cfg.bar.order.clone();
                if (trial / 4) % 2 == 1 {
                    order.push(Island::ShowDesktop);
                }
                // Deterministic Fisher-Yates shuffle.
                for i in (1..order.len()).rev() {
                    let j = (next() as usize) % (i + 1);
                    order.swap(i, j);
                }
                st.cfg.bar.order = order;
                let grown = match trial % 4 {
                    0 => None,
                    1 => Some((Island::Pill, (420.0, 500.0))),
                    2 => Some((Island::Disk, (340.0, 400.0))),
                    _ => Some((Island::Status, (600.0, 460.0))),
                };
                let v = islands(&st, &sh, &mut ctx, grown);
                assert!(!v.is_empty());
                for &(i, r) in &v {
                    assert!(r.x >= 0.0 && r.right() <= w && r.y >= 0.0 && r.bottom() <= h, "{i:?} {r:?} on {w}x{h}");
                }
                let mut sorted = v.clone();
                sorted.sort_by(|a, b| a.1.x.total_cmp(&b.1.x));
                for pair in sorted.windows(2) {
                    assert!(pair[0].1.right() + GAP <= pair[1].1.x + 1.0, "overlap on {w}x{h}: {pair:?}");
                }
                if grown.is_none() && v.iter().any(|(i, _)| *i == Island::ShowDesktop) {
                    assert_eq!(sorted.last().unwrap().0, Island::ShowDesktop, "ShowDesktop must be rightmost on {w}x{h}");
                }
            }
        }
    }
    #[test]
    fn a_full_bar_gives_up_widgets_before_apps() {
        let sh = shared();
        let mut st = screen(0.0, 0.0).1;
        // One that may stand apart from the row has a test of its own.
        st.cfg.bar.order = Island::ALL.iter().copied().filter(|i| *i != Island::ShowDesktop).collect();
        for w in [1920.0, 1366.0, 1080.0, 800.0] {
            let mut ctx = screen(w, 900.0).0;
            let v = islands(&st, &sh, &mut ctx, None);
            for must in [Island::Pill, Island::Status, Island::Apps] {
                assert!(v.iter().any(|i| i.0 == must), "{must:?} on {w}");
            }
            let (first, last) = (v[0].1, v[v.len() - 1].1);
            assert!(first.x >= MARGIN && (first.x - (w - last.right())).abs() <= 1.0, "{first:?} {last:?} on {w}");
        }
    }
    #[test]
    fn panels_and_menus_stay_on_the_screen() {
        let (ctx, st) = screen(1366.0, 768.0);
        for x in [0.0, 700.0, 1366.0] {
            let r = above(&st, ctx, rect(x, 720.0, 40.0, 40.0), (400.0, 600.0), 10.0);
            assert!(r.x >= MARGIN && r.right() <= ctx.w - MARGIN && r.y >= MARGIN && r.bottom() < 720.0);
            let r = at(&st, ctx, x, 767.0, (200.0, 300.0));
            assert!(r.x >= MARGIN && r.right() <= ctx.w - MARGIN && r.bottom() <= ctx.h);
        }
    }
    #[test]
    fn tight_bar_with_one_app_and_many_tray_pins_must_not_overlap() {
        let sh = shared();
        let (mut ctx, mut st) = screen(800.0, 900.0);
        st.cfg.bar.order = Island::ALL.to_vec();
        for i in 1..=20 {
            let mut icon = smooth_platform::tray::Icon::default();
            icon.pin_key = format!("app:tray:{i}");
            icon.image = Some(smooth_platform::image::Pixels { w: 1, h: 1, bgra: vec![255; 4] }.into());
            st.cfg.bar.toggle_tray_pin(&icon.pin_key);
            st.tray.push(icon);
        }
        st.tasks.push(smooth_core::tasks::Task { id: "app:one".into(), windows: vec![1], pinned: true });
        for w in (500..=1100).step_by(10) {
            ctx.w = w as f32;
            let v = islands(&st, &sh, &mut ctx, None);
            let mut sorted = v.clone();
            sorted.sort_by(|a, b| a.1.x.total_cmp(&b.1.x));
            for pair in sorted.windows(2) {
                assert!(pair[0].1.right() + GAP <= pair[1].1.x + 1.0, "overlap on w={w}: {pair:?}");
            }
            for &(i, r) in &sorted {
                assert!(r.x >= 0.0 && r.right() <= ctx.w + 1.0, "out of bounds {i:?} {r:?} on w={w}");
            }
            if sorted.iter().any(|(i, _)| *i == Island::ShowDesktop) {
                assert_eq!(sorted.last().unwrap().0, Island::ShowDesktop, "ShowDesktop not rightmost on w={w}");
            }
        }
    }
    #[test]
    fn wide_grown_panel_stays_within_narrow_screen() {
        let sh = shared();
        let (mut ctx, st) = screen(400.0, 600.0);
        let v = islands(&st, &sh, &mut ctx, Some((Island::Pill, (456.0, 700.0))));
        for (i, r) in &v {
            assert!(r.x >= 0.0 && r.right() <= ctx.w && r.y >= 0.0 && r.bottom() <= ctx.h, "{i:?} {r:?} overflows 400x600");
        }
    }
}
