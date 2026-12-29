//! The panels that open above the smaller islands.
use super::bar::*;
use crate::state::*;
use crate::ui::*;
use smooth_core::color::Color;
use smooth_core::config::{Count, Island, Seat};
use smooth_core::date::{Date, DAY};
use smooth_core::i18n::{capital, plural, span, tr, weekday, weekday_short};
use smooth_core::tokens::{compact, Tokens, SPANS};
use smooth_core::usage::{seats, Plan, Window};
use smooth_core::{rect, Rect};
use smooth_platform::media::{Button, Cmd, Player};
use smooth_platform::wins::Win;

const PAD: f32 = 18.0;
const DISK_ROW: f32 = 86.0;
const TOP: usize = 4;
const TRANSPORT: f32 = 44.0;
/// One window among those of an app.
pub const PREVIEW: (f32, f32) = (230.0, 170.0);

pub fn size(st: &State, ctx: Ctx, w: &What) -> (f32, f32) {
    let max = ctx.h - 90.0;
    match w {
        What::Weather => (400.0, 376.0),
        What::Windows(id) => {
            let n = st.windows_on(id, ctx.monitor).len().max(1);
            let cols = n.min(4) as f32;
            let keys = if preview_player(st, id).is_some() { TRANSPORT } else { 0.0 };
            (cols * 236.0 + 20.0, (n.div_ceil(4) as f32 * 176.0 + 20.0 + keys).min(max))
        }
        What::Widget(i) => match i {
            Island::Memory => {
                let extra = st.stats.memory.as_ref().map_or(0.0, memory_card_h);
                (340.0, (PAD * 2.0 + 30.0 + 92.0 + extra + 34.0 + TOP as f32 * 38.0).min(max))
            }
            Island::Cpu => {
                let extra = st.stats.gpu.as_ref().map_or(0.0, gpu_card_h);
                (340.0, (PAD * 2.0 + 30.0 + 92.0 + extra + 34.0 + TOP as f32 * 38.0).min(max))
            }
            Island::Network => {
                let extra = match st.speed_test {
                    SpeedTest::Idle | SpeedTest::Running => 52.0,
                    SpeedTest::Done(_) | SpeedTest::Failed => 86.0,
                };
                (340.0, (PAD * 2.0 + 30.0 + 150.0 + 66.0 + extra).min(max))
            }
            Island::Disk => {
                let rows: f32 = if st.stats.disks.is_empty() { 72.0 } else { st.stats.disks.len() as f32 * DISK_ROW };
                (330.0, (PAD * 2.0 + 34.0 + rows + 40.0).min(max))
            }
            Island::Ai => {
                let (ph, th) = (plans_height(st), tokens_height(st));
                let inner = match (ph == 0.0, th == 0.0) {
                    (true, true) => 210.0,
                    (true, false) => th + 46.0,
                    (false, true) => ph - 10.0,
                    (false, false) => ph + th,
                };
                // Tall enough for three accounts and the token card below them, where the screen allows it.
                (404.0, (PAD * 2.0 + 34.0 + inner).min(max).min(880.0))
            }
            Island::Docker => {
                let head = if st.docker.up == Some(true) && !st.docker.containers.is_empty() { 56.0 } else { 30.0 };
                let inner = docker_body_h(st);
                (DOCKER_W, (PAD * 2.0 + head + inner).min(max).min(880.0))
            }
            Island::Github => (400.0, 260.0),
            Island::ScreenTime => (350.0, PAD * 2.0 + 40.0 + 60.0 + 118.0 + 8.0 + 6.0 * 38.0),
            Island::Wallpaper => (440.0, 460.0f32.min(max)),
            Island::Apps => {
                let n = st.tasks_on(ctx.monitor).len().saturating_sub(ctx.apps).max(1);
                (n.min(5) as f32 * 84.0 + 24.0, (n.div_ceil(5) as f32 * 86.0 + 24.0).min(max))
            }
            _ => (300.0, 200.0),
        },
        _ => (300.0, 200.0),
    }
}

pub const DOCKER_BLUE: Color = smooth_core::color::rgb(0x2496ed);

/// Docker's whale with its containers, drawn on a 24×17 grid and fitted into `r`.
pub fn whale(ui: &Ui, r: Rect, col: Color) {
    let k = (r.w / 24.0).min(r.h / 17.0);
    let (x, y) = (r.x + (r.w - 24.0 * k) / 2.0, r.y + (r.h - 17.0 * k) / 2.0);
    let p = |u: f32, v: f32| (x + u * k, y + v * k);
    for (row, columns) in [(0.0, &[3][..]), (1.0, &[1, 2, 3]), (2.0, &[0, 1, 2, 3, 4])] {
        for &i in columns {
            let (bx, by) = p(2.0 + i as f32 * 2.9, row * 2.7);
            ui.p.fill(rect(bx, by, 2.4 * k, 2.2 * k), 0.3 * k, col);
        }
    }
    // Back, spout, tail, belly, chin; a straight side is a curve with its handles on its ends.
    ui.p.blob(
        p(0.3, 8.4),
        &[
            [p(0.3, 8.4), p(17.6, 8.4), p(17.6, 8.4)],
            [p(17.2, 6.6), p(17.8, 4.9), p(18.9, 4.0)],
            [p(20.2, 5.0), p(20.7, 6.1), p(20.7, 7.3)],
            [p(21.8, 6.9), p(22.9, 7.1), p(23.9, 7.7)],
            [p(23.0, 9.5), p(21.6, 10.3), p(19.9, 10.3)],
            [p(17.6, 15.2), p(13.6, 16.9), p(8.8, 16.9)],
            [p(3.2, 16.9), p(0.1, 13.6), p(0.3, 8.4)],
        ],
        col,
    );
}

fn title(ui: &mut Ui, a: &mut Rect, s: &str, right: &str) {
    let mut h = a.cut_top(24.0);
    a.cut_top(6.0);
    let w = ui.p.measure(right, 12.5, 400) + 4.0;
    ui.right(right, h.cut_right(w), 12.5, 400, ui.c.dim);
    ui.text(s, h, 15.0, 600, ui.c.text);
}

pub fn draw(ui: &mut Ui, w: &What) {
    let (st, c) = (ui.st, ui.c);
    let mut a = ui.p.area().inset(PAD, PAD);
    let i = match w {
        What::Weather => return weather(ui, a),
        What::Windows(id) => return app_windows(ui, id),
        What::Carried(h) => {
            if let Some(w) = st.wins.iter().find(|w| w.hwnd == *h) {
                preview(ui, w, ui.p.area(), false, None);
            }
            return;
        }
        What::Widget(i) => *i,
        _ => return,
    };
    match i {
        Island::Memory => {
            let s = &st.stats;
            let v = if s.mem_total > 0 { s.mem_used as f32 / s.mem_total as f32 } else { 0.0 };
            title(ui, &mut a, tr("Memory"), &format!("{} / {}", bytes(s.mem_used), bytes(s.mem_total)));
            big(ui, &mut a, v, tr("in use"));
            if let Some(m) = &s.memory {
                memory_card(ui, &mut a, m);
            }
            top(ui, a, true);
        }
        Island::Cpu => {
            title(ui, &mut a, tr("Processor"), "");
            let mut r = a.cut_top(80.0);
            a.cut_top(12.0);
            ui.card(r);
            r = r.inset(14.0, 12.0);
            let mut left = r.cut_left(86.0);
            if let Some(mhz) = st.stats.cpu_mhz.filter(|&m| m > 0) {
                ui.text(&percent(st.stats.cpu), left.cut_top(34.0), 26.0, 600, c.text);
                ui.text(&ghz(mhz), left, 12.0, 400, c.dim);
            } else {
                ui.text(&percent(st.stats.cpu), left, 26.0, 600, c.text);
            }
            let mut h: Vec<f32> = st.cpu.iter().copied().collect();
            while h.len() < 60 {
                h.insert(0, 0.0);
            }
            ui.p.chart(r, &h, 2.0, load_color(&c, st.stats.cpu), true);
            if let Some(gpu) = &st.stats.gpu {
                gpu_card(ui, &mut a, gpu);
            }
            top(ui, a, false);
        }
        Island::Network => {
            title(ui, &mut a, tr("Network"), if st.net.name.is_empty() { tr("Not connected") } else { &st.net.name });
            let r = a.cut_top(138.0);
            a.cut_top(12.0);
            ui.card(r);
            let peak = st.traffic.iter().flat_map(|t| [t.0, t.1]).fold(64.0 * 1024.0, f32::max);
            for (k, col) in [(0, c.accent), (1, c.good)] {
                let mut h: Vec<f32> = st.traffic.iter().map(|t| if k == 0 { t.0 } else { t.1 } / peak).collect();
                while h.len() < 60 {
                    h.insert(0, 0.0);
                }
                ui.p.chart(r.inset(12.0, 16.0), &h, 2.0, col, k == 0);
            }
            ui.right(&speed(peak as f64), rect(r.x, r.y + 5.0, r.w - 10.0, 14.0), 10.5, 400, c.faint);
            let row = a.cut_top(66.0);
            for (r, (l, v, col)) in row.columns(2, 10.0).into_iter().zip([(tr("Download"), st.stats.down, c.accent), (tr("Upload"), st.stats.up, c.good)]) {
                ui.card(r);
                ui.p.circle(r.x + 17.0, r.y + 21.0, 4.0, col);
                ui.text(l, rect(r.x + 28.0, r.y + 11.0, r.w - 34.0, 18.0), 12.0, 400, c.dim);
                ui.text(&speed(v), rect(r.x + 14.0, r.y + 31.0, r.w - 20.0, 22.0), 15.0, 600, c.text);
            }
            a.cut_top(12.0);
            speed_card(ui, a);
        }
        Island::Disk => {
            title(ui, &mut a, tr("Disks"), "");
            a.cut_top(4.0);
            for d in &st.stats.disks {
                let r = a.cut_top(DISK_ROW).inset(0.0, 4.0);
                if r.h < 20.0 {
                    break;
                }
                ui.card(r);
                let mut q = r.inset(14.0, 11.0);
                let name = if d.label.is_empty() { format!("{} {}:", tr("Disk"), d.letter) } else { format!("{} ({}:)", d.label, d.letter) };
                let mut t = q.cut_top(20.0);
                let right = tr("{} active").replace("{}", &percent(d.busy));
                let rw_w = ui.p.measure(&right, 12.0, 400) + 6.0;
                ui.right(&right, t.cut_right(rw_w), 12.0, 400, c.dim);
                ui.text(&name, t, 13.0, 600, c.text);
                let line = format!("{} {} · {} {} · {}", tr("Read"), speed(d.read), tr("Write"), speed(d.write), tr("{} free").replace("{}", &bytes(d.free)));
                ui.text(&line, q.cut_top(18.0), 11.5, 400, c.dim);
                let b = rect(q.x, q.bottom() - 10.0, q.w, 7.0);
                let v = 1.0 - d.free as f32 / d.total.max(1) as f32;
                ui.p.fill(b, 3.5, c.track);
                ui.p.fill(rect(b.x, b.y, (b.w * v).max(7.0), b.h), 3.5, load_color(&c, v));
                ui.spot(r, &name, 16.0, Act::Url(format!("{}:\\", d.letter)));
            }
            a.cut_top(6.0);
            if a.h >= 34.0 {
                ui.button(a.cut_top(34.0), None, tr("Free up space"), Kind::Normal, Act::Url("ms-settings:storagesense".into()));
            }
        }
        Island::Ai => limits(ui, a),
        Island::Docker => docker_panel(ui, a),
        Island::Github => github(ui, a),
        Island::ScreenTime => screen(ui, a),
        Island::Wallpaper => {
            title(ui, &mut a, tr("Wallpaper"), "");
            a.cut_top(4.0);
            let foot = a.cut_bottom(34.0);
            a.cut_bottom(10.0);
            ui.button(foot, None, tr("Personalisation"), Kind::Normal, Act::Url("ms-settings:personalization-background".into()));
            ui.out.body = Some((a, st.wallpapers.len().div_ceil(3) as f32 * 88.0));
        }
        Island::Apps => {
            let tasks = st.tasks_on(ui.ctx.monitor);
            let rest = &tasks[ui.ctx.apps.min(tasks.len())..];
            for (n, t) in rest.iter().enumerate() {
                let r = rect(12.0 + (n % 5) as f32 * 84.0, 12.0 + (n / 5) as f32 * 86.0, 84.0, 86.0).inset(2.0, 2.0);
                let name = st.app_name(&t.id);
                let s = ui.spot(r, &name, 14.0, Act::App(t.id.clone()));
                s.alt = Act::Open(What::Menu(Menu::App(t.id.clone())));
                ui.picture(&IconRef::App(t.id.clone()), rect(r.cx() - 18.0, r.y + 12.0, 36.0, 36.0));
                ui.center(&name, rect(r.x + 4.0, r.bottom() - 26.0, r.w - 8.0, 18.0), 11.5, 400, c.text);
                if !t.windows.is_empty() {
                    let col = if st.alert(t) { c.warn } else { c.accent };
                    ui.p.fill(rect(r.cx() - 3.0, r.y + 51.0, 6.0, 3.0), 1.5, col);
                }
            }
        }
        _ => {}
    }
}

fn big(ui: &mut Ui, a: &mut Rect, v: f32, what: &str) {
    let c = ui.c;
    let r = a.cut_top(80.0);
    a.cut_top(12.0);
    ui.card(r);
    let mut q = r.inset(16.0, 0.0);
    let ring = q.cut_left(56.0);
    ui.p.ring(ring.cx(), ring.cy(), 24.0, 6.0, v, load_color(&c, v), c.track);
    q.cut_left(16.0);
    ui.text(&percent(v), rect(q.x, q.cy() - 25.0, q.w, 32.0), 26.0, 600, c.text);
    ui.text(what, rect(q.x, q.cy() + 7.0, q.w, 18.0), 12.5, 400, c.dim);
}

/// Small loads with a digit after the point, or everything would be 0%.
fn share(v: f32) -> String {
    let p = v * 100.0;
    let s = if p < 9.95 { format!("{p:.1}") } else { format!("{p:.0}") };
    smooth_core::i18n::percent(if smooth_core::i18n::decimal_comma() { s.replace('.', ",") } else { s })
}
fn ghz(mhz: u32) -> String {
    let s = format!("{:.2}", mhz as f64 / 1000.0);
    format!("{} GHz", if smooth_core::i18n::decimal_comma() { s.replace('.', ",") } else { s })
}

fn gpu_cells(g: &smooth_platform::stats::Gpu) -> Vec<(String, &'static str)> {
    let mut cells = vec![];
    if let Some(t) = g.temperature {
        cells.push((format!("{t:.0} °C"), ""));
    }
    if let Some(m) = g.mhz.filter(|&m| m > 0) {
        cells.push((format!("{m} MHz"), ""));
    }
    if g.vram_total > 0 {
        cells.push((format!("{} / {}", bytes(g.vram_used), bytes(g.vram_total)), "VRAM"));
    }
    cells
}

fn gpu_card_h(g: &smooth_platform::stats::Gpu) -> f32 {
    let cells = gpu_cells(g);
    let cells_h = if cells.is_empty() { 0.0 } else { 8.0 + cells.len().div_ceil(2) as f32 * 22.0 };
    20.0 + 22.0 + 6.0 + 56.0 + cells_h + 12.0
}

fn gpu_card(ui: &mut Ui, a: &mut Rect, g: &smooth_platform::stats::Gpu) {
    let (st, c) = (ui.st, ui.c);
    let cells = gpu_cells(g);
    let wanted = gpu_card_h(g) - 12.0;
    if a.h < 40.0 {
        return;
    }
    let r = a.cut_top(wanted.min(a.h));
    a.cut_top(12.0);
    ui.card(r);
    let mut q = r.inset(14.0, 10.0);
    let heading = if g.name.is_empty() { "GPU".to_string() } else { format!("GPU · {}", g.name) };
    ui.text(&heading, q.cut_top(22.0), 12.5, 600, c.text);
    q.cut_top(6.0);
    if q.h < 28.0 {
        return;
    }
    let mut mid = q.cut_top(56.0f32.min(q.h));
    let left = mid.cut_left(86.0);
    ui.text(&percent(g.load), left, 26.0, 600, c.text);
    let mut h: Vec<f32> = st.gpu.iter().copied().collect();
    while h.len() < 60 {
        h.insert(0, 0.0);
    }
    ui.p.chart(mid, &h[h.len() - 60..], 2.0, load_color(&c, g.load), true);
    if !cells.is_empty() {
        q.cut_top(8.0);
        for pair in cells.chunks(2) {
            if q.h < 22.0 {
                break;
            }
            let row = q.cut_top(22.0);
            for (cell, (val, suffix)) in row.columns(2, 12.0).into_iter().zip(pair) {
                ui.text(val, cell, 12.5, 600, c.text);
                if !suffix.is_empty() {
                    let w = ui.p.measure(val, 12.5, 600) + 4.0;
                    if w < cell.w {
                        ui.text(suffix, rect(cell.x + w, cell.y, cell.w - w, cell.h), 12.0, 400, c.dim);
                    }
                }
            }
        }
    }
}

fn memory_cells(m: &smooth_platform::stats::Memory) -> Vec<(&'static str, String)> {
    let mut cells = vec![];
    if m.available > 0 {
        cells.push((tr("Available"), bytes(m.available)));
    }
    if let Some(v) = m.compressed {
        cells.push((tr("Compressed"), bytes(v)));
    }
    if m.commit_limit > 0 {
        cells.push((tr("Committed"), format!("{} / {}", bytes(m.committed), bytes(m.commit_limit))));
    }
    if m.cached > 0 {
        cells.push((tr("Cached"), bytes(m.cached)));
    }
    if m.paged > 0 {
        cells.push((tr("Paged pool"), bytes(m.paged)));
    }
    if m.nonpaged > 0 {
        cells.push((tr("Non-paged pool"), bytes(m.nonpaged)));
    }
    if m.modules.mts > 0 {
        cells.push((tr("Speed"), format!("{} MT/s", m.modules.mts)));
    }
    if m.modules.slots > 0 {
        let slots = tr("{} of {}").replacen("{}", &m.modules.used.to_string(), 1).replacen("{}", &m.modules.slots.to_string(), 1);
        cells.push((tr("Slots used"), slots));
    }
    if let Some(v) = m.reserved {
        cells.push((tr("Hardware reserved"), bytes(v)));
    }
    cells
}

fn memory_card_h(m: &smooth_platform::stats::Memory) -> f32 {
    let n = memory_cells(m).len();
    if n == 0 {
        return 0.0;
    }
    20.0 + n.div_ceil(2) as f32 * 38.0 + 12.0
}

fn memory_card(ui: &mut Ui, a: &mut Rect, m: &smooth_platform::stats::Memory) {
    let c = ui.c;
    let cells = memory_cells(m);
    if cells.is_empty() {
        return;
    }
    let rows = cells.len().div_ceil(2) as f32;
    let r = a.cut_top(20.0 + rows * 38.0);
    a.cut_top(12.0);
    ui.card(r);
    let mut q = r.inset(14.0, 10.0);
    for pair in cells.chunks(2) {
        let row = q.cut_top(38.0);
        for (cell, (label, val)) in row.columns(2, 12.0).into_iter().zip(pair) {
            ui.text(label, rect(cell.x, cell.y, cell.w, 16.0), 11.5, 400, c.dim);
            ui.text(val, rect(cell.x, cell.y + 15.0, cell.w, 19.0), 12.5, 600, c.text);
        }
    }
}

fn speed_card(ui: &mut Ui, mut a: Rect) {
    let c = ui.c;
    match ui.st.speed_test {
        SpeedTest::Idle => {
            if a.h >= 40.0 {
                ui.button(a.cut_top(40.0), Some(g::SPEED), tr("Test speed"), Kind::Normal, Act::SpeedTest);
            }
        }
        SpeedTest::Running => {
            if a.h >= 40.0 {
                let r = a.cut_top(40.0);
                ui.p.fill(r, 14.0, c.track);
                ui.center(tr("Testing…"), r, 13.0, 600, c.dim);
            }
        }
        SpeedTest::Done(s) => {
            if a.h >= 74.0 {
                let r = a.cut_top(74.0);
                ui.card(r);
                let mut q = r.inset(14.0, 10.0);
                let line = format!("Ping {:.0} ms · ↓ {:.0} Mbps · ↑ {:.0} Mbps", s.ping_ms, s.down_mbps, s.up_mbps);
                ui.center(&line, q.cut_top(22.0), 12.5, 600, c.text);
                q.cut_top(4.0);
                ui.button(q.cut_top(28.0), None, tr("Test again"), Kind::Normal, Act::SpeedTest);
            }
        }
        SpeedTest::Failed => {
            if a.h >= 74.0 {
                let r = a.cut_top(74.0);
                ui.card(r);
                let mut q = r.inset(14.0, 10.0);
                ui.center(tr("The test did not get through"), q.cut_top(22.0), 12.5, 400, c.dim);
                q.cut_top(4.0);
                ui.button(q.cut_top(28.0), None, tr("Test again"), Kind::Normal, Act::SpeedTest);
            }
        }
    }
}

fn top(ui: &mut Ui, mut a: Rect, memory: bool) {
    let (st, c) = (ui.st, ui.c);
    if a.h < 28.0 {
        return;
    }
    let fit = ((a.h - 34.0) / 38.0).floor().max(0.0) as usize;
    let n = TOP.min(fit);
    if n == 0 {
        return;
    }
    ui.text(if memory { tr("Takes the most memory") } else { tr("Works the hardest") }, a.cut_top(28.0), 12.5, 600, c.dim);
    a.cut_top(6.0);
    for p in st.top.iter().take(n) {
        let mut r = a.cut_top(38.0);
        ui.picture(&IconRef::App(p.exe.clone()), r.cut_left(26.0).center(24.0, 24.0));
        r.cut_left(10.0);
        ui.right(&if memory { bytes(p.memory) } else { share(p.cpu) }, r.cut_right(74.0), 12.5, 600, c.text);
        ui.text(&st.app_name(&p.exe), r, 13.0, 400, c.text);
    }
}

fn weather(ui: &mut Ui, mut a: Rect) {
    let (st, c) = (ui.st, ui.c);
    let Some(w) = &st.weather else { return };
    let town = st.cfg.weather.town.as_ref().map_or("", |t| t.name.as_str());
    let mut h = a.cut_top(64.0);
    ui.p.text(sky_glyph(w.sky, w.day), h.cut_left(60.0), Ui::style(42.0, 400, c.text, smooth_compose::Align::Left));
    h.cut_left(8.0);
    ui.text(&degrees(st, w.temp), h.cut_left(84.0), 38.0, 600, c.text);
    ui.right(town, rect(h.x, h.y + 10.0, h.w, 22.0), 15.0, 600, c.text);
    ui.right(sky_name(w.sky), rect(h.x, h.y + 32.0, h.w, 18.0), 12.5, 400, c.dim);
    a.cut_top(8.0);
    let row = a.cut_top(24.0).columns(3, 4.0);
    for (r, (l, v)) in
        row.into_iter().zip([(tr("Feels like"), degrees(st, w.feels)), (tr("Wind"), format!("{:.0} {}", w.wind, tr("km/h"))), (tr("Humidity"), smooth_core::i18n::percent(w.humidity.round()))])
    {
        let lw = ui.p.measure(l, 12.0, 400) + 5.0;
        ui.text(l, r, 12.0, 400, c.faint);
        ui.text(&v, rect(r.x + lw, r.y, r.w - lw, r.h), 12.0, 600, c.dim);
    }
    a.cut_top(10.0);
    let hours = a.cut_top(92.0);
    ui.card(hours);
    for (r, (h, t, s, rain)) in hours.inset(8.0, 8.0).columns(7, 0.0).into_iter().zip(w.hours.iter().step_by(2)) {
        ui.center(&st.clock(*h as i64 * 60), rect(r.x, r.y, r.w, 16.0), 10.8, 400, c.faint);
        ui.p.text(sky_glyph(*s, (6..21).contains(h)), rect(r.x, r.y + 18.0, r.w, 24.0), Ui::style(17.0, 400, c.text, smooth_compose::Align::Center));
        ui.center(&degrees(st, *t), rect(r.x, r.y + 43.0, r.w, 18.0), 13.0, 600, c.text);
        ui.center(&if *rain >= 10.0 { smooth_core::i18n::percent(rain.round()) } else { String::new() }, rect(r.x, r.y + 61.0, r.w, 14.0), 10.5, 400, c.accent);
    }
    a.cut_top(10.0);
    let (lo, hi) = w.days.iter().take(5).fold((f32::MAX, f32::MIN), |m, d| (m.0.min(d.1), m.1.max(d.2)));
    for (n, (d, l, h, s)) in w.days.iter().take(5).enumerate() {
        let mut r = a.cut_top(27.0);
        let name = if n == 0 { tr("Today").to_string() } else { capital(weekday(d.weekday())) };
        ui.text(&name, r.cut_left(108.0), 13.0, 400, c.text);
        ui.p.text(sky_glyph(*s, true), r.cut_left(34.0), Ui::style(15.0, 400, c.text, smooth_compose::Align::Center));
        ui.right(&degrees(st, *l), r.cut_left(38.0), 12.5, 400, c.dim);
        ui.right(&degrees(st, *h), r.cut_right(36.0), 12.5, 600, c.text);
        let b = rect(r.x + 10.0, r.cy() - 2.5, r.w - 14.0, 5.0);
        let k = (hi - lo).max(1.0);
        ui.p.fill(b, 2.5, c.track);
        ui.p.fill_gradient(rect(b.x + b.w * (l - lo) / k, b.y, (b.w * (h - l) / k).max(5.0), 5.0), 2.5, &[(0.0, c.accent), (1.0, c.warn)], true);
    }
}
fn sky_name(s: smooth_core::feeds::Sky) -> &'static str {
    use smooth_core::feeds::Sky::*;
    match s {
        Clear => tr("Clear"),
        Partly => tr("Partly cloudy"),
        Cloudy => tr("Cloudy"),
        Fog => tr("Fog"),
        Rain => tr("Rain"),
        Snow => tr("Snow"),
        Storm => tr("Storm"),
    }
}

/// What a limit is on, in words.
pub fn window_name(w: &Window) -> String {
    match w.length / DAY {
        _ if !w.label.is_empty() => &w.label,
        _ if w.length == 0 => tr("Limit"),
        0 | 1 => tr("Session"),
        2..=10 => tr("Week"),
        _ => tr("Month"),
    }
    .to_string()
}
/// The accounts of the panel.
fn plans(st: &State) -> impl Iterator<Item = &Plan> {
    st.accounts.iter().zip(seats(&st.cfg.ai, &st.accounts)).filter(|x| x.1 != Seat::Hidden).map(|x| x.0)
}
const HEAD: f32 = 30.0;
const LIMIT: f32 = 44.0;
const LINE: f32 = 20.0;
/// The worst that is about to happen to an account.
fn trouble(p: &Plan, now: i64) -> Option<String> {
    let soon = p.windows.iter().filter(|w| w.used < 99.5).filter_map(|w| Some((w.runs_out(now)?, w)));
    soon.min_by_key(|s| s.0).map(|(s, w)| format!("{}: {}", window_name(w), tr("at this pace runs out in {}").replace("{}", &span(s))))
}
/// Status of the last message sent for this plan: text and whether it failed.
fn ping_line(st: &State, p: &Plan, now: i64) -> Option<(String, bool)> {
    if !smooth_core::ping::enabled(&st.cfg.ai, &p.id) {
        return None;
    }
    let m = st.pinged.get(&p.id)?;
    let ago = span((now - m.sent).max(0));
    if m.ok {
        Some((tr("Sent a message {} ago").replace("{}", &ago), false))
    } else if now - m.sent > 160 {
        Some((tr("Could not send a message {} ago").replace("{}", &ago), true))
    } else {
        None
    }
}
fn plan_height(st: &State, p: &Plan, now: i64) -> f32 {
    let lines = trouble(p, now).is_some() as u8 + (p.spare > 0) as u8 + ping_line(st, p, now).is_some() as u8;
    26.0 + HEAD + p.windows.len() as f32 * LIMIT + lines as f32 * LINE + 10.0
}
fn plans_height(st: &State) -> f32 {
    plans(st).map(|p| plan_height(st, p, utc(st))).sum()
}

const TOKEN_TOOLS: [&str; 3] = ["Claude", "Codex", "Antigravity"];

fn tokens_height(st: &State) -> f32 {
    let Some(spent) = &st.spent else { return 76.0 };
    let rows = spent.iter().filter(|x| x.is_some()).count();
    if rows == 0 {
        0.0
    } else {
        143.0 + rows as f32 * 24.0
    }
}

fn tokens_card(ui: &mut Ui, r: Rect) {
    let (st, c) = (ui.st, ui.c);
    ui.card(r);
    let mut q = r.inset(15.0, 13.0);
    ui.text(tr("Tokens"), q.cut_top(22.0), 14.0, 600, c.text);
    let Some(spent) = &st.spent else {
        q.cut_top(6.0);
        ui.text(tr("Counting…"), q.cut_top(22.0), 13.0, 400, c.dim);
        return;
    };
    let span = st.spent_span.min(SPANS.len() - 1);
    q.cut_top(10.0);
    let tabs = q.cut_top(26.0);
    for (i, (r, label)) in tabs.columns(4, 4.0).into_iter().zip([tr("Today"), tr("7 days"), tr("30 days"), tr("All time")]).enumerate() {
        let on = i == span;
        ui.p.fill(r, 8.0, if on { c.accent } else { c.track });
        ui.center(label, r, 12.0, if on { 600 } else { 400 }, if on { c.on_accent } else { c.dim });
        ui.spot(r, label, 8.0, Act::SpentSpan(i)).role = Role::Radio(on);
    }
    q.cut_top(10.0);
    let comma = smooth_core::i18n::decimal_comma();
    let row = |ui: &Ui, mut r: Rect, name: &str, cols: [&str; 4], size: f32, weight: u16, col: Color, last: Color| {
        let cw = 62.0;
        let tot = r.cut_right(cw);
        let cache = r.cut_right(cw);
        let out = r.cut_right(cw);
        let inp = r.cut_right(cw);
        if !name.is_empty() {
            ui.text(name, r, size, weight, col);
        }
        ui.right(cols[0], inp, size, weight, col);
        ui.right(cols[1], out, size, weight, col);
        ui.right(cols[2], cache, size, weight, col);
        ui.right(cols[3], tot, size, if weight > 400 { weight } else { 600 }, last);
    };
    row(ui, q.cut_top(20.0), "", [tr("Input"), tr("Output"), tr("Cache"), tr("Total")], 11.5, 400, c.faint, c.faint);
    let mut sum = Tokens::default();
    for (name, tool) in TOKEN_TOOLS.into_iter().zip(spent) {
        let Some(spans) = tool else { continue };
        let t = spans[span];
        sum.add(t);
        let vals = [compact(t.input, comma), compact(t.output, comma), compact(t.cached, comma), compact(t.total(), comma)];
        row(ui, q.cut_top(24.0), name, [&vals[0], &vals[1], &vals[2], &vals[3]], 13.0, 400, c.dim, c.text);
    }
    let line = q.cut_top(7.0);
    ui.p.fill(rect(line.x, line.y + 3.0, line.w, 1.0), 0.5, c.track);
    let vals = [compact(sum.input, comma), compact(sum.output, comma), compact(sum.cached, comma), compact(sum.total(), comma)];
    row(ui, q.cut_top(22.0), tr("Total"), [&vals[0], &vals[1], &vals[2], &vals[3]], 13.0, 600, c.text, c.text);
}

fn limits(ui: &mut Ui, mut a: Rect) {
    let st = ui.st;
    let gear = rect(a.right() - 26.0, a.y - 3.0, 30.0, 30.0);
    let what = if st.cfg.ai.count == Count::Left { tr("what is left") } else { tr("what is used") };
    let w = ui.p.measure(tr("AI limits"), 15.0, 600) + 9.0;
    ui.text(what, rect(a.x + w, a.y + 1.0, a.w - w - 30.0, 24.0), 12.5, 400, ui.c.faint);
    title(ui, &mut a, tr("AI limits"), "");
    ui.icon_button(gear, g::SETTINGS, tr("Settings"), Act::Open(What::Settings(Page::Ai)));
    a.cut_top(4.0);
    let (ph, th) = (plans_height(st), tokens_height(st));
    if ph == 0.0 && th == 0.0 {
        let foot = a.cut_bottom(36.0);
        ui.empty(a, g::BOLT, tr("No numbers yet"), tr("Choose where they should come from"));
        ui.button(foot, None, tr("Choose sources"), Kind::Normal, Act::Open(What::Settings(Page::Ai)));
        return;
    }
    if ph == 0.0 {
        let foot = a.cut_bottom(36.0);
        a.cut_bottom(10.0);
        ui.button(foot, None, tr("Choose sources"), Kind::Normal, Act::Open(What::Settings(Page::Ai)));
        ui.out.body = Some((a, th));
        return;
    }
    ui.out.body = Some((a, if th > 0.0 { ph + th } else { ph - 10.0 }));
}
fn plan(ui: &mut Ui, r: Rect, p: &Plan) {
    let (st, c, now) = (ui.st, ui.c, utc(ui.st));
    ui.card(r);
    let mut q = r.inset(15.0, 13.0);
    let mut h = q.cut_top(HEAD).inset(0.0, 1.0);
    h.h = 22.0;
    // The program of that service lends its icon, if it is here.
    let app = st.apps.iter().find(|a| a.name.eq_ignore_ascii_case(&p.maker)).or_else(|| st.apps.iter().find(|a| a.name.starts_with(&p.maker)));
    let icon = h.cut_left(22.0);
    match app {
        Some(a) => ui.picture(&IconRef::App(a.id.clone()), icon),
        None => letter(ui.p, &c, &p.maker, icon),
    }
    h.cut_left(9.0);
    if now - p.seen > 1800 {
        let old = tr("Last seen {} ago").replace("{}", &span(now - p.seen));
        let w = ui.p.measure(&old, 11.5, 400) + 4.0;
        ui.right(&old, h.cut_right(w), 11.5, 400, c.faint);
    }
    let w = ui.p.measure(&p.name, 14.0, 600).min(h.w) + 7.0;
    ui.text(&p.name, h.cut_left(w), 14.0, 600, c.text);
    if p.name != p.maker {
        ui.text(&p.maker, h, 12.0, 400, c.faint);
    }
    for w in &p.windows {
        let mut l = q.cut_top(LIMIT);
        let w = w.current(now);
        let v = w.used / 100.0;
        let lvl = w.level(now);
        let col = ai_level_color(&c, lvl);
        let shown = st.cfg.ai.shown(v);
        let mut t = l.cut_top(20.0);
        ui.right(&percent(shown), t.cut_right(42.0), 13.0, 600, col);
        let left = w.resets_at - now;
        let when = match left {
            _ if w.resets_at == 0 => String::new(),
            1.. => tr("resets in {}").replace("{}", &span(left)),
            _ => tr("just reset").into(),
        };
        let long = ui.p.measure(&when, 12.0, 400) + 6.0;
        ui.right(&when, t.cut_right(long), 12.0, 400, c.faint);
        ui.text(&window_name(&w), t, 13.0, 400, c.dim);
        let bar = rect(l.x, l.y + 5.0, l.w, 7.0);
        ui.p.fill(bar, 3.5, ai_track(&c, lvl));
        if shown > 0.0 {
            ui.p.fill(rect(bar.x, bar.y, (bar.w * shown.min(1.0)).max(7.0), 7.0), 3.5, col);
        }
        // Where an even pace would be by now.
        if let Some(g) = w.gone(now) {
            let x = bar.x + bar.w * st.cfg.ai.shown(g);
            ui.p.fill(rect(x.clamp(bar.x + 1.0, bar.right() - 3.0), bar.y - 2.0, 2.0, 11.0), 1.0, c.text.alpha(0.55));
        }
    }
    if let Some(t) = trouble(p, now) {
        ui.text(&t, q.cut_top(LINE), 12.0, 400, c.bad);
    }
    if p.spare > 0 {
        ui.text(&plural(p.spare as u64, "reset left to use", "resets left to use"), q.cut_top(LINE), 12.0, 400, c.dim);
    }
    if let Some((text, failed)) = ping_line(st, p, now) {
        ui.text(&text, q.cut_top(LINE), 12.0, 400, if failed { c.bad } else { c.dim });
    }
}

const DOCKER_W: f32 = 368.0;
const DOCKER_GAP: f32 = 10.0;
const DOCKER_CARD_PX: f32 = 13.0;
const DOCKER_CARD_PY: f32 = 11.0;

fn docker_find_usage<'a>(st: &'a State, id: &str) -> Option<&'a smooth_core::docker::Usage> {
    st.docker.usage.iter().find(|u| u.id == id || (!u.id.is_empty() && (id.starts_with(&u.id) || u.id.starts_with(id))))
}

fn docker_fmt_cpu(cpu: f32) -> String {
    let s = if cpu >= 10.0 || (cpu - cpu.round()).abs() < 0.05 { format!("{cpu:.0}") } else { format!("{cpu:.1}") };
    if smooth_core::i18n::decimal_comma() {
        s.replace('.', ",")
    } else {
        s
    }
}

fn docker_fmt_elapsed(secs: i64) -> String {
    let s = secs.max(0);
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

fn docker_group_all_stopped(g: &smooth_core::docker::Group) -> bool {
    !g.containers.is_empty() && g.containers.iter().all(|c| !c.running() && !c.sick())
}

fn docker_build_card_h(e: &BuildEntry) -> f32 {
    let mut h = DOCKER_CARD_PY * 2.0 + 18.0 + 22.0; // status sub + name/elapsed line
    if e.step.is_some() {
        h += 18.0;
    }
    if e.step.as_ref().is_some_and(|s| s.total > 0) || e.build.outcome == smooth_core::docker::Outcome::Running {
        h += 12.0; // gap + 6px bar
    }
    h
}

fn docker_container_h(st: &State, c: &smooth_core::docker::Container) -> f32 {
    let mut h = 12.0 + 24.0 + 17.0; // vertical padding + title row + sub row
    if st.docker.errors.contains_key(&c.id) {
        h += 17.0;
    }
    if st.docker.expanded.as_deref() == Some(c.id.as_str()) {
        let mut lines = 2usize; // image + status/uptime
        if !c.ports.is_empty() {
            lines += 1;
        }
        if let Some(u) = docker_find_usage(st, &c.id) {
            if !u.net.is_empty() {
                lines += 1;
            }
            if !u.disk.is_empty() {
                lines += 1;
            }
            if u.pids > 0 {
                lines += 1;
            }
        }
        h += 6.0 + lines as f32 * 16.0;
    }
    h
}

fn docker_group_card_h(st: &State, g: &smooth_core::docker::Group) -> f32 {
    let stopped = docker_group_all_stopped(g);
    if stopped && !st.docker.open_projects.contains(&g.project) {
        return 42.0;
    }
    let err_h = if st.docker.project_errors.contains_key(&g.project) { 17.0 } else { 0.0 };
    let rows_h: f32 = g.containers.iter().map(|c| docker_container_h(st, c)).sum();
    DOCKER_CARD_PY * 2.0 + 22.0 + err_h + 2.0 + rows_h
}

fn docker_prune_warn(kind: PruneKind) -> &'static str {
    match kind {
        PruneKind::BuildCache => tr("Removes unused build cache; the next build will be slower"),
        PruneKind::System => tr("Removes stopped containers, unused networks and dangling images"),
    }
}

fn docker_prune_h() -> f32 {
    // The warning or result below the buttons keeps its room even when empty: a panel growing upwards from a
    // bottom bar would otherwise move the buttons from under the pointer.
    10.0 + 30.0 + 6.0 + 32.0
}

fn docker_disk_line(d: &smooth_core::docker::Disk) -> String {
    let mut parts = Vec::new();
    if !d.images.is_empty() {
        parts.push(format!("Image {}", d.images));
    }
    if !d.volumes.is_empty() {
        parts.push(format!("Volume {}", d.volumes));
    }
    if !d.cache.is_empty() {
        parts.push(format!("{} {}", tr("Build cache"), d.cache));
    }
    parts.join(" · ")
}

fn docker_body_h(st: &State) -> f32 {
    if st.docker.up != Some(true) {
        return 52.0;
    }
    let mut h = if st.docker.containers.is_empty() && st.docker.builds.is_empty() { 52.0 } else { 0.0 };
    for e in &st.docker.builds {
        if h > 0.0 {
            h += DOCKER_GAP;
        }
        h += docker_build_card_h(e);
    }
    let groups = smooth_core::docker::groups(st.docker.containers.clone());
    for g in &groups {
        if h > 0.0 {
            h += DOCKER_GAP;
        }
        h += docker_group_card_h(st, g);
    }
    if st.docker.disk.as_ref().is_some_and(|d| !docker_disk_line(d).is_empty()) {
        h += 12.0 + 20.0;
    }
    h += docker_prune_h();
    h
}

fn docker_panel(ui: &mut Ui, mut a: Rect) {
    let (st, c) = (ui.st, ui.c);
    let running = st.docker.containers.iter().filter(|x| x.running()).count();
    let stopped = st.docker.containers.len().saturating_sub(running);
    let right = if st.docker.up == Some(true) && !st.docker.containers.is_empty() {
        format!("{} · {}", tr("{} running").replace("{}", &running.to_string()), tr("{} stopped").replace("{}", &stopped.to_string()))
    } else {
        String::new()
    };
    whale(ui, rect(a.x, a.y + 3.0, 24.0, 17.0), DOCKER_BLUE);
    let mut head = rect(a.x + 32.0, a.y, a.w - 32.0, a.h);
    title(ui, &mut head, "Docker", &right);
    a.cut_top(a.h - head.h);
    if st.docker.up == Some(true) && !st.docker.containers.is_empty() {
        let mut cpu = 0.0f32;
        let mut mem = 0u64;
        for ctr in st.docker.containers.iter().filter(|x| x.running()) {
            if let Some(u) = docker_find_usage(st, &ctr.id) {
                cpu += u.cpu;
                mem += u.mem_used;
            }
        }
        let summary = format!("CPU {}% · RAM {}", docker_fmt_cpu(cpu), bytes(mem));
        ui.text(&summary, a.cut_top(18.0), 12.0, 400, c.dim);
        a.cut_top(8.0);
    }
    ui.out.body = Some((a, docker_body_h(st)));
}

fn docker_body(ui: &mut Ui, mut a: Rect) {
    let (st, c) = (ui.st, ui.c);
    match st.docker.up {
        None => {
            let r = a.cut_top(46.0);
            ui.card(r);
            ui.text(tr("Reading Docker…"), r.inset(DOCKER_CARD_PX, 0.0), 12.5, 400, c.dim);
            return;
        }
        Some(false) => {
            let r = a.cut_top(46.0);
            ui.card(r);
            ui.text(tr("Docker is off."), r.inset(DOCKER_CARD_PX, 0.0), 12.5, 400, c.dim);
            return;
        }
        Some(true) => {}
    }
    if st.docker.containers.is_empty() && st.docker.builds.is_empty() {
        let r = a.cut_top(46.0);
        ui.card(r);
        ui.text(tr("No containers yet."), r.inset(DOCKER_CARD_PX, 0.0), 12.5, 400, c.dim);
        // Images and build cache can still be cleaned, so the disk line and prune buttons follow.
        a.cut_top(6.0);
    }

    let now_utc = utc(st);
    for (idx, e) in st.docker.builds.iter().enumerate() {
        if idx > 0 {
            a.cut_top(DOCKER_GAP);
        }
        let h = docker_build_card_h(e);
        docker_build_card(ui, a.cut_top(h), e, now_utc);
    }

    let groups = smooth_core::docker::groups(st.docker.containers.clone());
    for (idx, g) in groups.iter().enumerate() {
        if idx > 0 || !st.docker.builds.is_empty() {
            a.cut_top(DOCKER_GAP);
        }
        let h = docker_group_card_h(st, g);
        docker_group_card(ui, a.cut_top(h), g);
    }

    if let Some(d) = &st.docker.disk {
        let line = docker_disk_line(d);
        if !line.is_empty() {
            a.cut_top(12.0);
            ui.text(&line, a.cut_top(20.0).inset(2.0, 0.0), 12.0, 400, c.dim);
        }
    }
    docker_prune_row(ui, a);
}

fn docker_bad_btn(ui: &mut Ui, r: Rect, label: &str, act: Act, disabled: bool) {
    let q = (r.h / 2.0).min(14.0);
    if disabled {
        ui.p.fill(r, q, ui.c.bad.alpha(0.08));
        ui.center(label, r.inset(8.0, 0.0), 13.0, 600, ui.c.bad.alpha(0.45));
    } else {
        ui.button(r, None, label, Kind::Bad, act);
    }
}

fn docker_prune_row(ui: &mut Ui, mut a: Rect) {
    let (st, c) = (ui.st, ui.c);
    a.cut_top(10.0);
    let row = a.cut_top(30.0);
    let cols = row.columns(2, 8.0);
    let busy = st.docker.prune_busy;
    let confirming = |k: PruneKind| st.docker.prune_confirm.as_ref().is_some_and(|(pk, at)| *pk == k && at.elapsed() < std::time::Duration::from_secs(3));
    let cache_label = if busy {
        tr("Cleaning…")
    } else if confirming(PruneKind::BuildCache) {
        tr("Prune?")
    } else {
        tr("Prune build cache")
    };
    let sys_label = if busy {
        tr("Cleaning…")
    } else if confirming(PruneKind::System) {
        tr("Prune?")
    } else {
        tr("System prune")
    };
    docker_bad_btn(ui, cols[0], cache_label, Act::DockerPrune(PruneKind::BuildCache), busy);
    docker_bad_btn(ui, cols[1], sys_label, Act::DockerPrune(PruneKind::System), busy);
    if let Some((kind, _)) = st.docker.prune_confirm {
        a.cut_top(6.0);
        ui.para(docker_prune_warn(kind), a.cut_top(32.0).inset(2.0, 0.0), 11.5, c.warn);
    } else if let Some((msg, is_err, _)) = &st.docker.prune_note {
        a.cut_top(6.0);
        let first = msg.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or(msg.as_str());
        ui.text(first, a.cut_top(18.0).inset(2.0, 0.0), 12.0, 400, if *is_err { c.bad } else { c.dim });
    }
}

fn docker_build_card(ui: &mut Ui, r: Rect, e: &BuildEntry, now_utc: i64) {
    use smooth_core::docker::Outcome;
    let c = ui.c;
    let b = &e.build;
    ui.card(r);
    let mut q = r.inset(DOCKER_CARD_PX, DOCKER_CARD_PY);
    let (state_text, fill_col) = match b.outcome {
        Outcome::Running => (tr("Building"), c.accent),
        Outcome::Done => (tr("Build done"), c.good),
        Outcome::Failed => (tr("Build failed"), c.bad),
    };
    ui.text(state_text, q.cut_top(18.0), 12.0, 400, if b.outcome == Outcome::Failed { c.bad } else { c.dim });

    let mut head = q.cut_top(22.0);
    let elapsed = if b.created > 0 {
        let end = if b.outcome == Outcome::Running { now_utc } else { b.completed };
        if end >= b.created {
            docker_fmt_elapsed(end - b.created)
        } else {
            String::new()
        }
    } else {
        String::new()
    };
    if !elapsed.is_empty() {
        let ew = ui.p.measure(&elapsed, 12.0, 400) + 6.0;
        ui.right(&elapsed, head.cut_right(ew), 12.0, 400, c.dim);
    }
    ui.text(&b.name, head, 13.5, 600, c.text);

    if let Some(step) = &e.step {
        let prefix = if step.stage.is_empty() { format!("[{}/{}]", step.done, step.total) } else { format!("[{} {}/{}]", step.stage, step.done, step.total) };
        let line = if step.text.is_empty() { prefix } else { format!("{prefix} {}", step.text) };
        ui.text(&line, q.cut_top(18.0), 12.0, 400, c.dim);
    }

    let frac = e.step.as_ref().filter(|s| s.total > 0).map(|s| (s.done as f32 / s.total as f32).clamp(0.0, 1.0));
    if frac.is_some() || b.outcome == Outcome::Running {
        q.cut_top(6.0);
        let bar = rect(q.x, q.y, q.w, 6.0);
        ui.p.fill(bar, 3.0, c.track);
        let pct = frac.unwrap_or(if b.outcome == Outcome::Done { 1.0 } else { 0.0 });
        if pct > 0.0 {
            ui.p.fill(rect(bar.x, bar.y, (bar.w * pct).max(6.0), 6.0), 3.0, fill_col);
        }
    }

    ui.spot(r, &format!("{} {}", b.name, tr("Logs")), 16.0, Act::DockerBuildLogs(b.reference.clone()));
}

fn docker_group_card(ui: &mut Ui, r: Rect, g: &smooth_core::docker::Group) {
    let (st, c) = (ui.st, ui.c);
    let stopped = docker_group_all_stopped(g);
    let name = if g.project.is_empty() { tr("Other") } else { g.project.as_str() };
    ui.card(r);
    if stopped && !st.docker.open_projects.contains(&g.project) {
        let mut q = r.inset(DOCKER_CARD_PX, 0.0);
        let label = format!("{name} · {}", tr("{} stopped").replace("{}", &g.containers.len().to_string()));
        ui.right("▸", q.cut_right(16.0), 12.0, 400, c.dim);
        ui.text(&label, q, 12.5, 400, c.dim);
        ui.spot(r, &label, 16.0, Act::DockerProject(g.project.clone()));
        return;
    }

    let mut q = r.inset(DOCKER_CARD_PX, DOCKER_CARD_PY);
    let mut head = q.cut_top(22.0);
    if stopped {
        ui.right("▾", head.cut_right(16.0), 12.0, 400, c.dim);
        ui.text(name, head, 12.0, 400, c.dim);
        ui.spot(rect(r.x + DOCKER_CARD_PX, r.y + DOCKER_CARD_PY, r.w - DOCKER_CARD_PX * 2.0, 22.0), name, 6.0, Act::DockerProject(g.project.clone()));
    } else {
        let has_running = !g.project.is_empty() && g.containers.iter().any(|x| x.running());
        if has_running {
            let busy = st.docker.busy_projects.contains(&g.project);
            let confirming = st.docker.confirm_project.as_ref().is_some_and(|(p, at)| *p == g.project && at.elapsed() < std::time::Duration::from_secs(3));
            let (label, col) = if busy {
                (tr("Stopping…"), c.dim)
            } else if confirming {
                (tr("Stop?"), c.warn)
            } else {
                (tr("Stop all"), c.text)
            };
            // As wide for "Stop?" as for "Stop all", so the confirming click cannot miss.
            let w = [label, tr("Stop all"), tr("Stop?")].into_iter().map(|s| ui.p.measure(s, 11.5, 400) + 14.0).fold(52.0, f32::max);
            let btn_h = 20.0;
            let slot = head.cut_right(w);
            docker_btn(ui, rect(slot.x, head.cy() - btn_h / 2.0, slot.w, btn_h), label, col, Act::DockerStopProject(g.project.clone()), tr("Stop all"), busy);
            head.cut_right(6.0);
        }
        ui.text(name, head, 12.0, 400, c.dim);
    }
    if let Some((err, _)) = st.docker.project_errors.get(&g.project) {
        let first = err.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or(err.as_str());
        ui.text(first, q.cut_top(17.0), 12.0, 400, c.bad);
    }
    q.cut_top(2.0);
    for ctr in &g.containers {
        let h = docker_container_h(st, ctr);
        docker_container_row(ui, q.cut_top(h), ctr);
    }
}

fn docker_btn(ui: &mut Ui, r: Rect, label: &str, fg: Color, act: Act, tip: &str, disabled: bool) {
    ui.p.fill(r, 7.0, ui.c.track);
    ui.center(label, r, 11.5, 400, if disabled { fg.alpha(0.45) } else { fg });
    if !disabled {
        ui.spot(r, tip, 7.0, act);
    }
}

fn docker_container_row(ui: &mut Ui, r: Rect, ctr: &smooth_core::docker::Container) {
    let (st, c) = (ui.st, ui.c);
    let mut q = r.inset(0.0, 6.0);
    let mut top = q.cut_top(24.0);

    let busy = st.docker.busy.get(&ctr.id).copied();
    let disabled = busy.is_some() || st.docker.busy_projects.contains(&ctr.project);
    let confirming = |act: ContainerAction| st.docker.confirm.as_ref().is_some_and(|(id, a, at)| *id == ctr.id && *a == act && at.elapsed() < std::time::Duration::from_secs(3));

    // Buttons on the right (drawn right-to-left).
    let btn_h = 22.0;
    let btn_y = top.cy() - btn_h / 2.0;
    let btn_gap = 4.0;
    let mut place_btn = |top: &mut Rect, label: &str, fg: Color, act: Act, tip: &str| {
        let w = (ui.p.measure(label, 11.5, 400) + 12.0).max(26.0);
        let slot = top.cut_right(w);
        docker_btn(ui, rect(slot.x, btn_y, slot.w, btn_h), label, fg, act, tip, disabled);
        top.cut_right(btn_gap);
    };
    place_btn(&mut top, "≡", c.text, Act::DockerLogs(ctr.id.clone()), tr("Logs"));
    if ctr.running() || ctr.sick() {
        let (rl, rc) = if confirming(ContainerAction::Restart) { (tr("Restart?"), c.warn) } else { ("⟳", c.text) };
        place_btn(&mut top, rl, rc, Act::DockerContainer(ctr.id.clone(), ContainerAction::Restart), tr("Restart container"));
        let (sl, sc) = if confirming(ContainerAction::Stop) { (tr("Stop?"), c.warn) } else { ("■", c.text) };
        place_btn(&mut top, sl, sc, Act::DockerContainer(ctr.id.clone(), ContainerAction::Stop), tr("Stop container"));
    } else {
        place_btn(&mut top, "▶", c.text, Act::DockerContainer(ctr.id.clone(), ContainerAction::Start), tr("Start container"));
    }

    // Status dot + clickable name (expands details).
    let dot_col = if ctr.sick() {
        c.bad
    } else if ctr.running() {
        c.good
    } else {
        c.faint
    };
    let name_area = top;
    ui.p.circle(name_area.x + 4.0, name_area.cy(), 4.0, dot_col);
    let label = if ctr.service.is_empty() { &ctr.name } else { &ctr.service };
    ui.text(label, rect(name_area.x + 15.0, name_area.y, (name_area.w - 15.0).max(0.0), name_area.h), 13.5, 400, c.text);
    ui.spot(name_area, label, 6.0, Act::DockerExpand(ctr.id.clone()));

    // Sub line.
    let sub = if let Some(act) = busy {
        match act {
            ContainerAction::Start => tr("Starting…").to_string(),
            ContainerAction::Stop => tr("Stopping…").to_string(),
            ContainerAction::Restart => tr("Restarting…").to_string(),
        }
    } else if (ctr.running() || ctr.sick()) && docker_find_usage(st, &ctr.id).is_some() {
        let u = docker_find_usage(st, &ctr.id).unwrap();
        let health = match ctr.health {
            smooth_core::docker::Health::Healthy => " · healthy",
            smooth_core::docker::Health::Unhealthy => " · unhealthy",
            smooth_core::docker::Health::Starting => " · starting",
            smooth_core::docker::Health::Unknown => "",
        };
        if u.mem_limit > 0 {
            format!("CPU {}% · {} / {}{health}", docker_fmt_cpu(u.cpu), bytes(u.mem_used), bytes(u.mem_limit))
        } else {
            format!("CPU {}% · {}{health}", docker_fmt_cpu(u.cpu), bytes(u.mem_used))
        }
    } else {
        ctr.status.clone()
    };
    ui.text(&sub, q.cut_top(17.0), 12.0, 400, c.dim);

    // Optional error line.
    if let Some((err, _)) = st.docker.errors.get(&ctr.id) {
        let first = err.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or(err.as_str());
        ui.text(first, q.cut_top(17.0), 12.0, 400, c.bad);
    }

    // Expanded details.
    if st.docker.expanded.as_deref() == Some(ctr.id.as_str()) {
        q.cut_top(6.0);
        ui.text(&format!("Image: {}", ctr.image), q.cut_top(16.0), 11.5, 400, c.dim);
        if !ctr.ports.is_empty() {
            ui.text(&format!("Ports: {}", ctr.ports), q.cut_top(16.0), 11.5, 400, c.dim);
        }
        ui.text(&format!("Status: {}", ctr.status), q.cut_top(16.0), 11.5, 400, c.dim);
        if let Some(u) = docker_find_usage(st, &ctr.id) {
            if !u.net.is_empty() {
                ui.text(&format!("Network I/O: {}", u.net), q.cut_top(16.0), 11.5, 400, c.dim);
            }
            if !u.disk.is_empty() {
                ui.text(&format!("Disk I/O: {}", u.disk), q.cut_top(16.0), 11.5, 400, c.dim);
            }
            if u.pids > 0 {
                ui.text(&format!("PIDs: {}", u.pids), q.cut_top(16.0), 11.5, 400, c.dim);
            }
        }
    }
}

fn github(ui: &mut Ui, mut a: Rect) {
    let (st, c) = (ui.st, ui.c);
    let user = &st.cfg.feeds.github;
    title(ui, &mut a, "GitHub", user);
    if user.is_empty() || st.github.is_empty() {
        ui.empty(rect(a.x, a.y, a.w, a.h - 46.0), g::CODE, if user.is_empty() { tr("Whose contributions?") } else { tr("Nothing to show yet") }, tr("Enter a user name in settings"));
        ui.button(a.cut_bottom(36.0), None, tr("Open settings"), Kind::Normal, Act::Open(What::Settings(Page::Feeds)));
        return;
    }
    let today = st.today();
    let sum = |n: i64| st.github.iter().filter(|d| d.0 > today.add(-n) && d.0 <= today).map(|d| d.2 as u64).sum::<u64>();
    let row = a.cut_top(56.0).columns(3, 8.0);
    for (r, (l, v)) in row.into_iter().zip([(tr("Today"), sum(1)), (tr("Week"), sum(7)), (tr("Streak"), streak(st, today))]) {
        ui.card(r);
        ui.text(&v.to_string(), rect(r.x + 13.0, r.y + 7.0, r.w - 20.0, 24.0), 18.0, 600, c.text);
        ui.text(l, rect(r.x + 13.0, r.y + 31.0, r.w - 20.0, 16.0), 11.5, 400, c.dim);
    }
    a.cut_top(12.0);
    let weeks = 24;
    let first = today.week_start(st.cfg.general.week_starts_monday).add(-(weeks - 1) * 7);
    let cell = (a.w + 3.0) / weeks as f32;
    for d in &st.github {
        let n = d.0.days() - first.days();
        if n >= 0 && d.0 <= today {
            ui.p.fill(rect(a.x + (n / 7) as f32 * cell, a.y + (n % 7) as f32 * cell, cell - 3.0, cell - 3.0), 3.4, level_color(&c, d.1));
        }
    }
    let area = rect(a.x, a.y, a.w, 7.0 * cell);
    ui.spot(area, tr("Open profile"), 6.0, Act::Url(format!("https://github.com/{user}"))).glow = None;
}
fn streak(st: &State, today: Date) -> u64 {
    let n = |d: Date| st.github.iter().find(|x| x.0 == d).map_or(0, |x| x.2);
    // Today does not break the streak until it is over.
    let start = if n(today) > 0 { 0 } else { 1 };
    (start..400i64).take_while(|i| n(today.add(-i)) > 0).count() as u64
}

fn screen(ui: &mut Ui, mut a: Rect) {
    let (st, c) = (ui.st, ui.c);
    let today = st.today();
    let day = today.add(st.screen_day);
    let mut h = a.cut_top(34.0);
    a.cut_top(6.0);
    if st.screen_day < 0 {
        ui.icon_button(h.cut_right(30.0).center(28.0, 28.0), g::RIGHT, tr("Next day"), Act::ScreenDay(st.screen_day + 1));
    } else {
        h.cut_right(30.0);
    }
    ui.icon_button(h.cut_right(30.0).center(28.0, 28.0), g::LEFT, tr("Previous day"), Act::ScreenDay(st.screen_day - 1));
    let name = match st.screen_day {
        0 => tr("Today").to_string(),
        -1 => tr("Yesterday").to_string(),
        _ => smooth_core::i18n::long_date(day),
    };
    ui.text(tr("Screen time"), h, 15.0, 600, c.text);
    let mut t = a.cut_top(60.0);
    ui.text(&span(st.screen.total(day)), rect(t.x, t.y, t.w, 34.0), 28.0, 600, c.text);
    ui.text(&name, rect(t.x, t.y + 35.0, t.w, 18.0), 12.5, 400, c.dim);
    t = a.cut_top(118.0);
    a.cut_top(8.0);
    let first = day.week_start(st.cfg.general.week_starts_monday);
    let week: Vec<_> = (0..7).map(|i| first.add(i)).collect();
    let max = week.iter().map(|d| st.screen.total(*d)).max().unwrap_or(0).max(3600) as f32;
    for (d, r) in week.into_iter().zip(t.columns(7, 8.0)) {
        let v = st.screen.total(d) as f32 / max;
        let bar = rect(r.x + 4.0, r.y, r.w - 8.0, r.h - 24.0);
        ui.p.fill(bar, 8.0, c.card);
        let q = rect(bar.x, bar.bottom() - (bar.h * v).max(if v > 0.0 { 8.0 } else { 0.0 }), bar.w, (bar.h * v).max(8.0));
        if v > 0.0 {
            ui.p.fill(q, 8.0, if d == day { c.accent } else { c.accent.alpha(0.38) });
        }
        ui.center(
            weekday_short(d.weekday()).trim_end_matches('.'),
            rect(r.x - 4.0, r.bottom() - 19.0, r.w + 8.0, 16.0),
            11.0,
            if d == day { 600 } else { 400 },
            if d == day { c.text } else { c.faint },
        );
        if d <= today {
            ui.spot(r, &format!("{}: {}", weekday(d.weekday()), span(st.screen.total(d))), 9.0, Act::ScreenDay(d.days() - today.days())).role = Role::Radio(d == day);
        }
    }
    let top = st.screen.top(day, 6);
    if top.is_empty() {
        ui.text(tr("Nothing recorded that day"), a.cut_top(38.0), 13.0, 400, c.faint);
    }
    for (id, s) in top {
        let mut r = a.cut_top(38.0);
        ui.picture(&IconRef::App(id.clone()), r.cut_left(26.0).center(24.0, 24.0));
        r.cut_left(10.0);
        ui.right(&span(s), r.cut_right(74.0), 12.5, 600, c.text);
        ui.text(&st.app_name(&id), r, 13.0, 400, c.text);
    }
}

/// A preview represents the whole app. Never guess between two sessions or use the current player as a fallback.
fn preview_player<'a>(st: &'a State, id: &str) -> Option<&'a Player> {
    if !st.cfg.home.media || st.players.is_empty() {
        return None;
    }
    let windows = st.wins.iter().filter_map(|w| Some((st.owner.get(&w.hwnd)?.as_str(), w.aumid.as_str(), w.exe.as_str())));
    let mut matches = st.players.iter().filter(|p| smooth_core::tasks::media_owner(&p.app, windows.clone()) == Some(id));
    let p = matches.next()?;
    (matches.next().is_none() && (p.can_prev || p.can_play_pause || p.can_next)).then_some(p)
}

/// All windows of one app, as live pictures.
fn app_windows(ui: &mut Ui, id: &str) {
    let (st, c) = (ui.st, ui.c);
    let list = st.windows_on(id, ui.ctx.monitor);
    let mut area = ui.p.area();
    let player = preview_player(st, id);
    if let Some(p) = player {
        let keys = area.cut_bottom(TRANSPORT).offset(0.0, -10.0);
        let cmd = |b| Cmd::Preview(p.key, b);
        let toggle = if p.playing { Button::Pause } else { Button::Play };
        super::home::transport_keys(ui, keys, p.playing, p.can_prev.then(|| cmd(Button::Previous)), p.can_play_pause.then(|| cmd(toggle)), p.can_next.then(|| cmd(Button::Next)));
    }
    let rows = list.len().div_ceil(4).max(1);
    let step = ((area.h - 20.0) / rows as f32).min(176.0);
    for (n, w) in list.iter().enumerate() {
        let r = rect(13.0 + (n % 4) as f32 * 236.0, 13.0 + (n / 4) as f32 * step, PREVIEW.0, step - 6.0);
        let on = w.hwnd == st.active;
        if on {
            ui.p.fill(r, 15.0, c.accent.alpha(0.18));
        }
        ui.spot(r, &w.title, 15.0, Act::Window(w.hwnd)).role = Role::Radio(on);
        preview(ui, w, r, true, player);
    }
}
/// The name of a window and what it looks like now. `closes`: with a button for that.
fn preview(ui: &mut Ui, w: &Win, r: Rect, closes: bool, player: Option<&Player>) {
    let mut h = rect(r.x + 10.0, r.y + 4.0, r.w - 14.0, 28.0);
    let x = h.cut_right(26.0);
    if closes {
        ui.icon_button(x.center(24.0, 24.0), g::CLOSE, &format!("{} {}", tr("Close"), w.title), Act::CloseWindow(w.hwnd));
    }
    ui.text(&w.title, h, 12.0, 400, ui.c.text);
    let shot = rect(r.x + 8.0, r.y + 34.0, r.w - 16.0, r.h - 42.0);
    if shot.h <= 0.0 {
        return;
    }
    ui.p.fill(shot, 9.0, ui.c.card);
    if !w.minimized {
        ui.out.thumbs.push((w.hwnd, shot));
    } else if let Some(id) = ui.st.owner.get(&w.hwnd) {
        if let (Some(p), Some(t), Some(cover)) = (player, &ui.st.track, &ui.st.cover) {
            if shot.h > 24.0 && p.app.eq_ignore_ascii_case(&t.app) {
                let side = (shot.h - 16.0).min(104.0);
                let tint = music_color(ui.st);
                ui.p.fill_gradient(shot, 9.0, &[(0.0, tint.alpha(0.26)), (1.0, tint.alpha(0.08))], true);
                ui.p.image(&cover.1, shot.center(side, side), 10.0, 1.0);
                return;
            }
        }
        ui.picture(&IconRef::App(id.clone()), shot.center(40.0, 40.0));
    }
}

pub fn body(ui: &mut Ui, w: &What) {
    let st = ui.st;
    let mut a = ui.p.area();
    if *w == What::Widget(Island::Ai) {
        let all: Vec<_> = plans(st).cloned().collect();
        for p in &all {
            let r = a.cut_top(plan_height(st, p, utc(st)));
            plan(ui, rect(r.x, r.y, r.w, r.h - 10.0), p);
        }
        let th = tokens_height(st);
        if th > 0.0 {
            tokens_card(ui, a.cut_top(th));
        }
        return;
    }
    if *w == What::Widget(Island::Docker) {
        docker_body(ui, a);
        return;
    }
    if *w != What::Widget(Island::Wallpaper) {
        return;
    }
    for row in st.wallpapers.chunks(3) {
        for (p, r) in row.iter().zip(a.cut_top(88.0).columns(3, 8.0)) {
            let r = rect(r.x, r.y, r.w, r.h - 8.0);
            match st.icon(&format!("wall:{p}")) {
                Some(b) => ui.p.image(&b, r, 12.0, 1.0),
                None => ui.p.fill(r, 12.0, ui.c.card),
            }
            let name = smooth_platform::util::file_stem(p);
            ui.spot(r, &name, 12.0, Act::Wallpaper(p.clone()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example() -> State {
        let mut st = State::new(Default::default(), smooth_platform::util::SystemLook { dark: true, transparency: true, animations: true, h24: true, language: "en", accent: None });
        st.owner.insert(1, "Player".into());
        st.wins.push(Win { hwnd: 1, title: "Other.exe".into(), aumid: "Player.Id".into(), exe: r"C:\Apps\Player.exe".into(), pid: 1, minimized: false, monitor: 1 });
        for (key, app) in [(1, "Other.exe"), (2, "player.EXE")] {
            st.players.push(Player { key, app: app.into(), playing: key == 1, can_play_pause: true, can_prev: false, can_next: false });
        }
        st
    }

    #[test]
    fn shared_executable_does_not_target_another_profile() {
        let mut st = example();
        st.owner.insert(2, "Work".into());
        st.wins.push(Win { hwnd: 2, aumid: "Work.Id".into(), ..st.wins[0].clone() });
        assert!(preview_player(&st, "Player").is_none());
        assert!(preview_player(&st, "Work").is_none());
        st.players[1].app = "Work.Id".into();
        assert!(preview_player(&st, "Player").is_none());
        assert_eq!(preview_player(&st, "Work").unwrap().key, 2);
    }

    #[test]
    fn preview_targets_the_owner_even_when_paused() {
        let mut st = example();
        assert_eq!(preview_player(&st, "Player").unwrap().key, 2);
        assert!(preview_player(&st, "Unrelated").is_none());
        for name in ["PLAYER.ID", "player", r"C:\Apps\Player.exe"] {
            st.players[1].app = name.into();
            assert_eq!(preview_player(&st, "Player").unwrap().key, 2);
        }
        st.players.pop();
        assert!(preview_player(&st, "Player").is_none());
    }

    #[test]
    fn preview_has_no_controls_for_ambiguous_disabled_or_read_only_sessions() {
        let mut st = example();
        st.players[0].app = "Player.exe".into();
        assert!(preview_player(&st, "Player").is_none());
        st.players.pop();
        st.cfg.home.media = false;
        assert!(preview_player(&st, "Player").is_none());
        st.cfg.home.media = true;
        st.players[0].can_play_pause = false;
        assert!(preview_player(&st, "Player").is_none());
        st.players[0].can_next = true;
        assert!(preview_player(&st, "Player").is_some());
    }

    #[test]
    fn preview_reserves_one_row_per_app_and_respects_screen_height() {
        let mut st = example();
        let mut ctx = Ctx { w: 1366.0, h: 768.0, monitor: 1, apps: 1 };
        let what = What::Windows("Player".into());
        let height = size(&st, ctx, &what).1;
        st.cfg.home.media = false;
        assert_eq!(height, size(&st, ctx, &what).1 + TRANSPORT);
        st.cfg.home.media = true;
        ctx.h = 300.0;
        assert_eq!(size(&st, ctx, &what).1, 210.0);
    }
}
