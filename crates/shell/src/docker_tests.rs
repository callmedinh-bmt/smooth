use crate::docker::{self, BuildLogs};
use crate::jobs::{Link, Msg};
use crate::layout;
use crate::state::{BuildEntry, ContainerAction, State, What};
use crate::ui::{Ctx, Ui};
use crate::views::{bar, widgets};
use smooth_compose::painter::Shared;
use smooth_core::config::Island;
use smooth_core::docker::{Build, Container, Disk, Health, Outcome, State as CState, Step, Usage};
use smooth_core::rect;
use smooth_platform::util::SystemLook;
use std::process::Command;
use std::time::{Duration, Instant};

fn look() -> SystemLook {
    SystemLook { dark: true, transparency: true, animations: true, h24: true, language: "en", accent: None }
}

fn state_with_docker() -> State {
    let mut st = State::new(Default::default(), look());
    st.cfg.bar.order.push(Island::Docker);
    st
}

fn shared() -> Shared {
    smooth_compose::Gfx::fonts().unwrap()
}

fn sample_container(id: &str, name: &str, project: &str, state: CState, health: Health) -> Container {
    Container {
        id: id.into(),
        name: name.into(),
        project: project.into(),
        service: name.into(),
        image: "redis:7.4-alpine".into(),
        ports: "6379/tcp".into(),
        status: match state {
            CState::Running => "Up 2 minutes".into(),
            CState::Exited => "Exited (0) 1 minute ago".into(),
            CState::Restarting => "Restarting (1) 5 seconds ago".into(),
            _ => "Created".into(),
        },
        state,
        health,
    }
}

/// Counterexample for `layout.rs:22`:
/// Spec requires keeping the Docker panel visible with "Docker is off." when Docker stops while the panel is open,
/// and hiding the island only after the panel is closed.
#[test]
fn layout_keeps_open_docker_panel_when_docker_turns_off() {
    let sh = shared();
    let mut st = state_with_docker();
    st.docker.up = Some(false);
    let mut ctx = Ctx { apps: 0, monitor: 0, w: 1920.0, h: 1080.0 };

    // When closed, Docker island must be hidden from the bar.
    let closed = layout::islands(&st, &sh, &mut ctx, None);
    assert!(!closed.iter().any(|(i, _)| *i == Island::Docker), "closed Docker island should be hidden when Docker is off");

    // When already open, Docker turning off must keep the grown panel in the layout.
    let panel_size = widgets::size(&st, ctx, &What::Widget(Island::Docker));
    let open = layout::islands(&st, &sh, &mut ctx, Some((Island::Docker, panel_size)));
    assert!(open.iter().any(|(i, r)| *i == Island::Docker && r.w >= panel_size.0 - 1.0 && r.h >= panel_size.1 - 1.0), "open Docker panel disappeared from layout when Docker turned off: {open:?}");
}

/// Counterexample for `views/widgets.rs:64`:
/// `size()` reserves `head = 54.0` when containers are present, but `docker_panel()` consumes
/// `30.0 (title) + 18.0 (CPU/RAM line) + 8.0 (gap) = 56.0`, leaving `body_rect.h` 2px shorter than `body_h`.
#[test]
fn docker_panel_height_fits_body_without_spurious_scroll() {
    use windows::Win32::System::WinRT::*;
    let queue = DispatcherQueueOptions { dwSize: size_of::<DispatcherQueueOptions>() as u32, threadType: DQTYPE_THREAD_CURRENT, apartmentType: DQTAT_COM_STA };
    let _queue = unsafe { CreateDispatcherQueueController(queue) }.unwrap();

    let mut st = state_with_docker();
    st.docker.up = Some(true);
    st.docker.containers.push(sample_container("abcdef123456", "redis", "demo", CState::Running, Health::Healthy));
    st.docker.usage.push(Usage { id: "abcdef123456".into(), cpu: 1.2, mem_used: 12_000_000, mem_limit: 256_000_000, net: "1kB / 1kB".into(), disk: "0B / 0B".into(), pids: 4 });
    st.docker.disk = Some(Disk { images: "1GB".into(), volumes: "2GB".into(), cache: "3GB".into() });

    let ctx = Ctx { apps: 0, monitor: 0, w: 1920.0, h: 1080.0 };
    let what = What::Widget(Island::Docker);
    let (w, h) = widgets::size(&st, ctx, &what);
    assert!(h < 880.0, "test panel should not hit max height cap");

    let gfx = smooth_compose::Gfx::new().unwrap();
    let mut body = None;
    gfx.offscreen(w.ceil() as u32, h.ceil() as u32, 1.0, |p| {
        p.inner(rect(0.0, 0.0, w, h), |p| {
            let mut ui = Ui::new(p, &st, ctx);
            widgets::draw(&mut ui, &what);
            body = ui.out.body;
        })
    })
    .unwrap();

    let (body_rect, body_h) = body.expect("docker_panel must declare a scrollable body");
    assert!(body_rect.h + 0.01 >= body_h, "panel height is too short by {:.1}px: body viewport {:.1} < content {:.1}", body_h - body_rect.h, body_rect.h, body_h);
}

#[test]
fn docker_bar_width_tracks_up_builds_and_errors() {
    let sh = shared();
    let ctx = Ctx { apps: 0, monitor: 0, w: 1920.0, h: 1080.0 };
    let mut st = state_with_docker();

    assert_eq!(bar::size(&st, &sh, ctx, Island::Docker).0, 0.0);
    st.docker.up = Some(false);
    assert_eq!(bar::size(&st, &sh, ctx, Island::Docker).0, 0.0);

    st.docker.up = Some(true);
    let w_idle = bar::size(&st, &sh, ctx, Island::Docker).0;
    assert!(w_idle > 0.0);

    st.docker.containers.push(sample_container("111111111111", "api", "app", CState::Running, Health::Unhealthy));
    let w_sick = bar::size(&st, &sh, ctx, Island::Docker).0;
    assert!(w_sick > w_idle, "sick container badge must widen the island");

    st.docker.builds.push(BuildEntry {
        build: Build { reference: "desktop-linux/desktop-linux/abc123456789".into(), name: "backend".into(), outcome: Outcome::Running, created: 100, completed: 0 },
        step: Some(Step { stage: "builder".into(), done: 3, total: 4, text: "RUN build".into() }),
        ended_at: None,
    });
    let w_build_and_sick = bar::size(&st, &sh, ctx, Island::Docker).0;
    assert!(w_build_and_sick > w_idle);
}

#[test]
fn docker_panel_survives_deleted_expanded_and_other_project_collision() {
    use windows::Win32::System::WinRT::*;
    let queue = DispatcherQueueOptions { dwSize: size_of::<DispatcherQueueOptions>() as u32, threadType: DQTYPE_THREAD_CURRENT, apartmentType: DQTAT_COM_STA };
    let _queue = unsafe { CreateDispatcherQueueController(queue) }.unwrap();

    let mut st = state_with_docker();
    st.docker.up = Some(true);
    // Both a real project literally named "Other" and a container with empty project (displayed as "Other").
    st.docker.containers.push(sample_container("aaaa11111111", "standalone", "", CState::Exited, Health::Unknown));
    st.docker.containers.push(sample_container("bbbb22222222", "named-other", "Other", CState::Exited, Health::Unknown));
    // Stale expanded / confirm / error pointing to a deleted container.
    st.docker.expanded = Some("deleted999999".into());
    st.docker.confirm = Some(("deleted999999".into(), ContainerAction::Stop, Instant::now()));
    st.docker.errors.insert("deleted999999".into(), ("No such container".into(), Instant::now()));
    st.docker.open_projects.insert(String::new());

    let groups = smooth_core::docker::groups(st.docker.containers.clone());
    assert_eq!(groups.len(), 2, "empty project and literal 'Other' project must stay distinct groups");
    assert!(st.docker.open_projects.contains("") && !st.docker.open_projects.contains("Other"));

    let ctx = Ctx { apps: 0, monitor: 0, w: 1920.0, h: 1080.0 };
    let what = What::Widget(Island::Docker);
    let (w, h) = widgets::size(&st, ctx, &what);
    let gfx = smooth_compose::Gfx::new().unwrap();
    gfx.offscreen(w.ceil() as u32, h.ceil() as u32, 1.0, |p| {
        p.inner(rect(0.0, 0.0, w, h), |p| {
            let mut ui = Ui::new(p, &st, ctx);
            widgets::draw(&mut ui, &what);
            if let Some((br, bh)) = ui.out.body {
                p.inner(rect(br.x, br.y, br.w, bh), |p| {
                    let mut ui_body = Ui::new(p, &st, ctx);
                    widgets::body(&mut ui_body, &what);
                });
            }
        })
    })
    .unwrap();
}

#[test]
fn docker_action_rejects_unsafe_container_ids_without_running_docker() {
    let (link, rx) = Link::new(0);
    for bad in ["", "-f", "abc; calc", "abc && whoami", "a b"] {
        docker::action(&link, bad.into(), ContainerAction::Stop);
        let msg = rx.recv_timeout(Duration::from_secs(5)).expect("must reply with DockerAction");
        match msg {
            Msg::DockerAction(id, act, Err(e)) => {
                assert_eq!(id, bad);
                assert_eq!(act, ContainerAction::Stop);
                assert!(e.contains("invalid"), "unexpected error: {e}");
            }
            _ => panic!("expected Err for unsafe id {bad:?}"),
        }
    }
}

#[test]
fn build_logs_ignores_unsafe_refs_and_stop_all_is_idempotent() {
    let (link, rx) = Link::new(0);
    let mut logs = BuildLogs::default();
    logs.sync(&["", "-flag", "bad;ref", "space ref"], &link);
    logs.stop_all();
    logs.stop_all();
    assert!(rx.try_recv().is_err(), "unsafe refs must not spawn any build log process");
}

struct TempContainer(&'static str);

impl Drop for TempContainer {
    fn drop(&mut self) {
        let _ = Command::new("docker").args(["rm", "-f", self.0]).output();
    }
}

#[test]
#[ignore = "requires live Docker Desktop"]
fn real_docker_ps_stats_builds_df_parse() {
    let (link, rx) = Link::new(0);
    docker::ps(&link);
    docker::stats(&link);
    docker::builds(&link);
    docker::disk(&link);

    let (mut got_ps, mut got_stats, mut got_builds, mut got_df) = (false, false, false, false);
    let deadline = Instant::now() + Duration::from_secs(35);
    while !(got_ps && got_stats && got_builds && got_df) {
        let left = deadline.saturating_duration_since(Instant::now());
        let msg = rx.recv_timeout(left).expect("timed out waiting for real docker commands");
        match msg {
            Msg::DockerPs(res) => {
                let list = res.expect("docker ps failed");
                assert!(list.iter().all(|c| !c.id.is_empty() && !c.name.is_empty()));
                got_ps = true;
            }
            Msg::DockerStats(res) => {
                let list = res.expect("docker stats failed");
                assert!(list.iter().all(|u| !u.id.is_empty() && u.cpu.is_finite() && u.cpu >= 0.0));
                got_stats = true;
            }
            Msg::DockerBuilds(res) => {
                let list = res.expect("docker buildx history ls failed");
                assert!(list.iter().all(|b| !b.reference.is_empty() && !b.name.is_empty()));
                got_builds = true;
            }
            Msg::DockerDisk(res) => {
                let d = res.expect("docker system df failed");
                assert!(d.is_some(), "expected non-empty docker system df output");
                got_df = true;
            }
            _ => {}
        }
    }
}

#[test]
#[ignore = "requires live Docker Desktop and local redis:7.4-alpine image"]
fn real_docker_start_stop_restart_temp_container() {
    const NAME: &str = "smooth-test-tmp";
    // Clean up any leftover container with this exact temporary name before starting.
    let _ = Command::new("docker").args(["rm", "-f", NAME]).output();
    let _guard = TempContainer(NAME);

    // Confirm local image exists so we never pull.
    let img = Command::new("docker").args(["image", "inspect", "redis:7.4-alpine"]).output().expect("run docker image inspect");
    assert!(img.status.success(), "redis:7.4-alpine must already exist locally");

    let run = Command::new("docker").args(["run", "-d", "--name", NAME, "redis:7.4-alpine"]).output().expect("run temp redis container");
    assert!(run.status.success(), "docker run failed: {}", String::from_utf8_lossy(&run.stderr));

    let (link, rx) = Link::new(0);
    let find_tmp = || -> Container {
        docker::ps(&link);
        match rx.recv_timeout(Duration::from_secs(30)).expect("ps timeout") {
            Msg::DockerPs(Ok(list)) => list.into_iter().find(|c| c.name == NAME).expect("temp container missing from ps"),
            Msg::DockerPs(Err(e)) => panic!("ps failed: {e}"),
            _ => panic!("unexpected msg instead of DockerPs"),
        }
    };

    let c0 = find_tmp();
    assert_eq!(c0.state, CState::Running);
    let id = c0.id.clone();

    // Stop
    docker::action(&link, id.clone(), ContainerAction::Stop);
    match rx.recv_timeout(Duration::from_secs(30)).expect("stop timeout") {
        Msg::DockerAction(cid, ContainerAction::Stop, Ok(())) => assert_eq!(cid, id),
        Msg::DockerAction(_, _, Err(e)) => panic!("stop failed: {e}"),
        _ => panic!("unexpected msg instead of stop DockerAction"),
    }
    assert_eq!(find_tmp().state, CState::Exited);

    // Start
    docker::action(&link, id.clone(), ContainerAction::Start);
    match rx.recv_timeout(Duration::from_secs(30)).expect("start timeout") {
        Msg::DockerAction(cid, ContainerAction::Start, Ok(())) => assert_eq!(cid, id),
        Msg::DockerAction(_, _, Err(e)) => panic!("start failed: {e}"),
        _ => panic!("unexpected msg instead of start DockerAction"),
    }
    assert_eq!(find_tmp().state, CState::Running);

    // Restart
    docker::action(&link, id.clone(), ContainerAction::Restart);
    match rx.recv_timeout(Duration::from_secs(30)).expect("restart timeout") {
        Msg::DockerAction(cid, ContainerAction::Restart, Ok(())) => assert_eq!(cid, id),
        Msg::DockerAction(_, _, Err(e)) => panic!("restart failed: {e}"),
        _ => panic!("unexpected msg instead of restart DockerAction"),
    }
    assert_eq!(find_tmp().state, CState::Running);
}

/// Draws the panel body at its full height (unscrolled) and returns every clickable spot and that height.
fn docker_body_spots(st: &State) -> (Vec<(smooth_core::Rect, crate::state::Act)>, f32) {
    let ctx = Ctx { apps: 0, monitor: 0, w: 1920.0, h: 1080.0 };
    let what = What::Widget(Island::Docker);
    let (w, h) = widgets::size(st, ctx, &what);
    let gfx = smooth_compose::Gfx::new().unwrap();
    let (mut spots, mut height) = (Vec::new(), 0.0);
    gfx.offscreen(w.ceil() as u32, h.ceil() as u32, 1.0, |p| {
        p.inner(rect(0.0, 0.0, w, h), |p| {
            let mut ui = Ui::new(p, st, ctx);
            widgets::draw(&mut ui, &what);
            let (br, bh) = ui.out.body.expect("docker body");
            height = bh;
            p.inner(rect(br.x, br.y, br.w, bh), |p| {
                let mut body = Ui::new(p, st, ctx);
                widgets::body(&mut body, &what);
                spots = body.out.spots.iter().map(|s| (s.r, s.act.clone())).collect();
            });
        })
    })
    .unwrap();
    (spots, height)
}

fn running_project() -> State {
    let mut st = state_with_docker();
    st.docker.up = Some(true);
    st.docker.containers.push(sample_container("abcdef123456", "redis", "demo", CState::Running, Health::Healthy));
    st
}

fn with_queue() -> windows::System::DispatcherQueueController {
    use windows::Win32::System::WinRT::*;
    let queue = DispatcherQueueOptions { dwSize: size_of::<DispatcherQueueOptions>() as u32, threadType: DQTYPE_THREAD_CURRENT, apartmentType: DQTAT_COM_STA };
    unsafe { CreateDispatcherQueueController(queue) }.unwrap()
}

/// With no containers left (for instance right after `system prune`) images and build cache can still be
/// cleaned, and the result of the last prune must still be readable.
#[test]
fn docker_prune_row_stays_when_no_containers_are_left() {
    let _queue = with_queue();
    let mut st = state_with_docker();
    st.docker.up = Some(true);
    st.docker.prune_note = Some(("Total reclaimed space: 1.24GB".into(), false, Instant::now()));
    let (spots, _) = docker_body_spots(&st);
    assert!(spots.iter().any(|(_, a)| matches!(a, crate::state::Act::DockerPrune(_))), "no prune button (and no result line) on an empty container list");
}

/// The bar sits at the bottom by default, so the panel grows upwards: the armed button must keep its
/// distance to the bottom edge, or the confirming click lands on the warning text.
#[test]
fn docker_prune_button_stays_under_the_pointer_when_armed() {
    let _queue = with_queue();
    let mut st = running_project();
    let from_bottom = |st: &State| {
        let (spots, h) = docker_body_spots(st);
        let r = spots.iter().find(|(_, a)| matches!(a, crate::state::Act::DockerPrune(crate::state::PruneKind::System))).expect("system prune").0;
        h - r.bottom()
    };
    let idle = from_bottom(&st);
    st.docker.prune_confirm = Some((crate::state::PruneKind::System, Instant::now()));
    let armed = from_bottom(&st);
    assert!((idle - armed).abs() < 0.5, "button moved {}px when armed", armed - idle);
}

/// "Stop all" is right-aligned and sized to its label, so a narrower "Stop?" leaves the left part of the
/// button dead for the confirming click. Widths are computed as `docker_group_card` does.
#[test]
fn docker_stop_all_button_does_not_shrink_when_armed() {
    let sh = shared();
    macro_rules! dict {
        ($($l:literal),*) => { [$(($l, include_str!(concat!("../../core/src/lang/", $l, ".txt")))),*] };
    }
    let mut shrunk = vec![];
    for (lang, text) in dict!("cs", "de", "es", "fr", "hu", "it", "ja", "ko", "pl", "pt", "ru", "tr", "vi", "zh-cn", "zh-tw") {
        let width = |key: &str| {
            let label = text.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix(" = ")).expect(key);
            (sh.measure(label, 11.5, 400, None).0 + 14.0).max(52.0)
        };
        let dead = width("Stop all") - width("Stop?");
        if dead > 0.5 {
            shrunk.push(format!("{lang}: {dead:.0}px"));
        }
    }
    assert!(shrunk.is_empty(), "left part of the button stops responding when armed: {shrunk:?}");
}

/// Both prune buttons are half the panel wide (146 px for the label); read the dictionaries directly so the
/// test does not switch the global language under other tests.
#[test]
fn docker_prune_labels_fit_their_buttons_in_every_language() {
    let sh = shared();
    macro_rules! dict {
        ($($l:literal),*) => { [$(($l, include_str!(concat!("../../core/src/lang/", $l, ".txt")))),*] };
    }
    let mut cut = vec![];
    for (lang, text) in dict!("cs", "de", "es", "fr", "hu", "it", "ja", "ko", "pl", "pt", "ru", "tr", "vi", "zh-cn", "zh-tw") {
        for key in ["Prune build cache", "System prune", "Prune?", "Cleaning…"] {
            let label = text.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix(" = ")).expect(key);
            let w = sh.measure(label, 13.0, 600, None).0;
            if w > 146.5 {
                cut.push(format!("{lang}: {label} ({w:.0}px)"));
            }
        }
    }
    assert!(cut.is_empty(), "cut off with an ellipsis: {cut:?}");
}
