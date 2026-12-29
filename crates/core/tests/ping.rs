//! Specification tests for `smooth_core::ping`.

use smooth_core::config::Ai;
use smooth_core::ping::{self, Mark, Marks, RETRY, SESSION, SLACK, TRIES};
use smooth_core::usage::{Plan, Window};

const WEEK: i64 = 7 * 86_400;
const NOW: i64 = 1_800_000_000;

fn all_on() -> Ai {
    Ai { ping_claude: true, ping_codex: true, ping_antigravity: true, ..Ai::default() }
}

fn win(length: i64, used: f32, resets_at: i64) -> Window {
    Window { label: String::new(), used, resets_at, length }
}

fn plan(id: &str, windows: Vec<Window>) -> Plan {
    Plan { id: id.into(), windows, ..Plan::default() }
}

/// Deterministic PRNG (xorshift64) so property checks are repeatable without extra crates.
struct Dice(u64);
impl Dice {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn pick(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    fn bit(&mut self) -> bool {
        self.next() & 1 == 1
    }
}

#[test]
fn enabled_respects_flags_and_known_ids() {
    let off = Ai::default();
    for id in ["claude", "codex", "antigravity-gemini", "antigravity-claude", "cursor", ""] {
        assert!(!ping::enabled(&off, id), "default should disable {id:?}");
    }

    let only_claude = Ai { ping_claude: true, ..Ai::default() };
    assert!(ping::enabled(&only_claude, "claude"));
    assert!(!ping::enabled(&only_claude, "codex"));
    assert!(!ping::enabled(&only_claude, "antigravity-gemini"));
    assert!(!ping::enabled(&only_claude, "antigravity-claude"));

    let only_codex = Ai { ping_codex: true, ..Ai::default() };
    assert!(ping::enabled(&only_codex, "codex"));
    assert!(!ping::enabled(&only_codex, "claude"));

    let only_ag = Ai { ping_antigravity: true, ..Ai::default() };
    assert!(ping::enabled(&only_ag, "antigravity-gemini"));
    assert!(ping::enabled(&only_ag, "antigravity-claude"));
    assert!(!ping::enabled(&only_ag, "antigravity"));
    assert!(!ping::enabled(&only_ag, "antigravity-other"));
    assert!(!ping::enabled(&only_ag, "claude"));

    let on = all_on();
    for id in ["", "Claude", "claude-code", "codex-cli", "antigravity", "antigravity-foo", "cursor", "t3"] {
        assert!(!ping::enabled(&on, id), "unsupported id {id:?} must stay disabled");
    }
}

#[test]
fn due_window_usage_and_resets() {
    let cfg = all_on();
    let marks = Marks::new();

    // 5h window at 0% with future reset -> due.
    let plans = vec![plan("claude", vec![win(SESSION, 0.0, NOW + 3600)])];
    assert_eq!(ping::due(&cfg, &plans, &marks, NOW), vec!["claude"]);

    // 5h window at 0% with unknown resets_at (0) -> due.
    let plans = vec![plan("claude", vec![win(SESSION, 0.0, 0)])];
    assert_eq!(ping::due(&cfg, &plans, &marks, NOW), vec!["claude"]);

    // 5h window in use with future reset -> not due.
    for used in [0.1, 1.0, 50.0, 100.0] {
        let plans = vec![plan("claude", vec![win(SESSION, used, NOW + 3600)])];
        assert!(ping::due(&cfg, &plans, &marks, NOW).is_empty(), "used={used} should not be due");
    }

    // 5h window in use with resets_at == 0 -> current(now) keeps used > 0 -> not due.
    let plans = vec![plan("claude", vec![win(SESSION, 15.0, 0)])];
    assert!(ping::due(&cfg, &plans, &marks, NOW).is_empty());

    // 5h window was in use, but resets_at <= now (and > 0) -> current(now).used == 0 -> due.
    for resets_at in [NOW, NOW - 1, NOW - 600] {
        let plans = vec![plan("claude", vec![win(SESSION, 85.0, resets_at)])];
        assert_eq!(ping::due(&cfg, &plans, &marks, NOW), vec!["claude"], "resets_at={resets_at}");
    }

    // No windows at all -> not due.
    let plans = vec![plan("claude", vec![])];
    assert!(ping::due(&cfg, &plans, &marks, NOW).is_empty());

    // Only non-5h windows (weekly, shorter, off-by-one) -> not due.
    let plans = vec![plan("claude", vec![win(WEEK, 0.0, NOW + WEEK), win(3600, 0.0, NOW + 3600), win(SESSION - 1, 0.0, NOW + 100), win(SESSION + 1, 0.0, NOW + 100)])];
    assert!(ping::due(&cfg, &plans, &marks, NOW).is_empty());
}

#[test]
fn due_blocked_when_longer_window_is_full() {
    let cfg = all_on();
    let marks = Marks::new();

    // Weekly window at 100% (active) blocks ping even though 5h window is at 0%.
    let plans = vec![plan("claude", vec![win(SESSION, 0.0, NOW + 3600), win(WEEK, 100.0, NOW + WEEK)])];
    assert!(ping::due(&cfg, &plans, &marks, NOW).is_empty());

    // Weekly window at 100% with resets_at == 0 still blocks.
    let plans = vec![plan("claude", vec![win(SESSION, 0.0, 0), win(WEEK, 100.0, 0)])];
    assert!(ping::due(&cfg, &plans, &marks, NOW).is_empty());

    // Weekly window just under 100% does not block.
    let plans = vec![plan("claude", vec![win(SESSION, 0.0, NOW + 3600), win(WEEK, 99.9, NOW + WEEK)])];
    assert_eq!(ping::due(&cfg, &plans, &marks, NOW), vec!["claude"]);

    // Weekly window was 100% but has already reset -> current(now).used == 0 -> allowed.
    let plans = vec![plan("claude", vec![win(SESSION, 0.0, NOW + 3600), win(WEEK, 100.0, NOW)])];
    assert_eq!(ping::due(&cfg, &plans, &marks, NOW), vec!["claude"]);

    // Shorter window (< SESSION) at 100% does not block.
    let plans = vec![plan("claude", vec![win(SESSION, 0.0, NOW + 3600), win(3600, 100.0, NOW + 1000)])];
    assert_eq!(ping::due(&cfg, &plans, &marks, NOW), vec!["claude"]);
}

#[test]
fn due_respects_switches_and_preserves_plan_order() {
    let cfg = Ai { ping_claude: true, ping_codex: false, ping_antigravity: true, ..Ai::default() };
    let plans = vec![
        plan("antigravity-claude", vec![win(SESSION, 0.0, NOW + 1000)]),
        plan("codex", vec![win(SESSION, 0.0, NOW + 1000)]),
        plan("unknown", vec![win(SESSION, 0.0, NOW + 1000)]),
        plan("claude", vec![win(SESSION, 0.0, NOW + 1000)]),
        plan("antigravity-gemini", vec![win(SESSION, 0.0, NOW + 1000)]),
    ];
    assert_eq!(ping::due(&cfg, &plans, &Marks::new(), NOW), vec!["antigravity-claude", "claude", "antigravity-gemini"]);
}

#[test]
fn due_mark_rules_ok_fail_tries_and_reset_after_sent() {
    let cfg = all_on();
    let fresh = vec![plan("claude", vec![win(SESSION, 0.0, NOW + 3600)])];

    // Failed with tries < TRIES: wait RETRY seconds.
    for tries in [0, 1, TRIES - 1] {
        let mut marks = Marks::new();
        marks.insert("claude".into(), Mark { sent: NOW, tries, ok: false });
        assert!(ping::due(&cfg, &fresh, &marks, NOW).is_empty());
        assert!(ping::due(&cfg, &fresh, &marks, NOW + RETRY - 1).is_empty());
        assert_eq!(ping::due(&cfg, &fresh, &marks, NOW + RETRY), vec!["claude"]);
        assert_eq!(ping::due(&cfg, &fresh, &marks, NOW + RETRY + 60), vec!["claude"]);
    }

    // Failed with tries >= TRIES: falls into "otherwise" (wait SESSION or reset after sent).
    for tries in [TRIES, TRIES + 1] {
        let mut marks = Marks::new();
        marks.insert("claude".into(), Mark { sent: NOW, tries, ok: false });
        let no_reset = vec![plan("claude", vec![win(SESSION, 0.0, 0)])];
        assert!(ping::due(&cfg, &no_reset, &marks, NOW + RETRY).is_empty());
        assert!(ping::due(&cfg, &no_reset, &marks, NOW + SESSION - 1).is_empty());
        assert_eq!(ping::due(&cfg, &no_reset, &marks, NOW + SESSION), vec!["claude"]);

        let reset_after = vec![plan("claude", vec![win(SESSION, 25.0, NOW + 120)])];
        assert_eq!(ping::due(&cfg, &reset_after, &marks, NOW + 120), vec!["claude"]);
    }

    // Succeeded (ok == true): wait SESSION unless window reset strictly after sent and <= now.
    let mut marks = Marks::new();
    marks.insert("claude".into(), Mark { sent: NOW, tries: 1, ok: true });

    let unknown_reset = vec![plan("claude", vec![win(SESSION, 0.0, 0)])];
    assert!(ping::due(&cfg, &unknown_reset, &marks, NOW).is_empty());
    assert!(ping::due(&cfg, &unknown_reset, &marks, NOW + RETRY).is_empty());
    assert!(ping::due(&cfg, &unknown_reset, &marks, NOW + SESSION - 1).is_empty());
    assert_eq!(ping::due(&cfg, &unknown_reset, &marks, NOW + SESSION), vec!["claude"]);

    // Boundary: resets_at == sent or resets_at < sent does NOT count as reset after sent.
    for old_reset in [NOW, NOW - 10] {
        let p = vec![plan("claude", vec![win(SESSION, 0.0, old_reset)])];
        assert!(ping::due(&cfg, &p, &marks, NOW + 600).is_empty(), "old_reset={old_reset}");
    }

    // Boundary: resets_at > now (future) does NOT count yet.
    let future_reset = vec![plan("claude", vec![win(SESSION, 0.0, NOW + 1000)])];
    assert!(ping::due(&cfg, &future_reset, &marks, NOW + 500).is_empty());

    // Reset after sent: sent < resets_at <= now -> due immediately at resets_at and after.
    let reset_after = vec![plan("claude", vec![win(SESSION, 40.0, NOW + 500)])];
    assert_eq!(ping::due(&cfg, &reset_after, &marks, NOW + 500), vec!["claude"]);
    assert_eq!(ping::due(&cfg, &reset_after, &marks, NOW + 501), vec!["claude"]);
}

#[test]
fn started_and_finished_transitions() {
    let mut marks = Marks::new();

    // finished on an unknown id is a no-op.
    ping::finished(&mut marks, "claude", true);
    ping::finished(&mut marks, "claude", false);
    assert!(marks.is_empty());

    // First attempt starts at tries = 1, ok = false.
    ping::started(&mut marks, "claude", 100);
    assert_eq!(marks.get("claude"), Some(&Mark { sent: 100, tries: 1, ok: false }));

    // Consecutive failures increment tries up to TRIES, then wrap back to 1.
    ping::started(&mut marks, "claude", 400);
    assert_eq!(marks.get("claude"), Some(&Mark { sent: 400, tries: 2, ok: false }));
    ping::started(&mut marks, "claude", 700);
    assert_eq!(marks.get("claude"), Some(&Mark { sent: 700, tries: 3, ok: false }));
    ping::started(&mut marks, "claude", 20_000);
    assert_eq!(marks.get("claude"), Some(&Mark { sent: 20_000, tries: 1, ok: false }));

    // finished updates ok without altering sent/tries or other plans.
    ping::started(&mut marks, "codex", 500);
    ping::finished(&mut marks, "claude", true);
    assert_eq!(marks.get("claude"), Some(&Mark { sent: 20_000, tries: 1, ok: true }));
    assert_eq!(marks.get("codex"), Some(&Mark { sent: 500, tries: 1, ok: false }));

    // Starting again after a successful send resets tries to 1.
    ping::started(&mut marks, "claude", 40_000);
    assert_eq!(marks.get("claude"), Some(&Mark { sent: 40_000, tries: 1, ok: false }));

    // finished(..., false) keeps sent and tries.
    ping::finished(&mut marks, "claude", false);
    assert_eq!(marks.get("claude"), Some(&Mark { sent: 40_000, tries: 1, ok: false }));

    // If a mark somehow has tries > TRIES and failed, started resets tries to 1.
    marks.insert("codex".into(), Mark { sent: 10, tries: TRIES + 2, ok: false });
    ping::started(&mut marks, "codex", 99_000);
    assert_eq!(marks.get("codex"), Some(&Mark { sent: 99_000, tries: 1, ok: false }));
}

#[test]
fn marks_round_trip_and_invalid_json() {
    // Empty round-trip.
    let empty = Marks::new();
    assert_eq!(ping::marks(&ping::marks_text(&empty)), empty);

    // Populated round-trip.
    let mut m = Marks::new();
    m.insert("claude".into(), Mark { sent: NOW, tries: 1, ok: true });
    m.insert("codex".into(), Mark { sent: 0, tries: 3, ok: false });
    m.insert("antigravity-gemini".into(), Mark { sent: -42, tries: u8::MAX, ok: false });
    let text = ping::marks_text(&m);
    assert_eq!(ping::marks(&text), m);

    // Malformed / wrong-type JSON returns empty without panicking.
    for bad in ["", "   ", "{bad", "[]", "null", "123", "\"hello\"", r#"{"claude": 123}"#, r#"{"claude": {"sent": "nope"}}"#] {
        assert!(ping::marks(bad).is_empty(), "expected empty for {bad:?}");
    }

    // Seeded damage fuzzing must never panic.
    let mut d = Dice(0x517C_C1B7_2722_0A95);
    let chars: Vec<char> = text.chars().collect();
    for _ in 0..300 {
        let mut s = chars.clone();
        let at = d.pick(s.len() + 1);
        match d.pick(3) {
            0 => s.truncate(at),
            1 if at < s.len() => drop(s.remove(at)),
            _ => s.insert(at, ['{', '}', '"', ':', '\0', '9'][d.pick(6)]),
        }
        let damaged: String = s.into_iter().collect();
        let _ = ping::marks(&damaged);
    }
}

#[test]
fn invariants_with_seeded_inputs() {
    const IDS: &[&str] = &["claude", "codex", "antigravity-gemini", "antigravity-claude", "cursor", "other"];
    const LENGTHS: &[i64] = &[0, 3600, SESSION - 1, SESSION, SESSION + 1, WEEK];
    const USES: &[f32] = &[0.0, 0.5, 50.0, 99.9, 100.0];

    let mut d = Dice(0x9E37_79B9_7F4A_7C15);
    for case in 0..500 {
        let cfg = Ai { ping_claude: d.bit(), ping_codex: d.bit(), ping_antigravity: d.bit(), ..Ai::default() };
        let now = NOW + (d.pick(100_000) as i64) - 50_000;

        // Build a shuffled subset of plans.
        let mut order: Vec<usize> = (0..IDS.len()).collect();
        for i in (1..order.len()).rev() {
            let j = d.pick(i + 1);
            order.swap(i, j);
        }
        let count = d.pick(IDS.len() + 1);
        let plans: Vec<Plan> = order[..count]
            .iter()
            .map(|&idx| {
                let nwin = d.pick(4);
                let windows = (0..nwin)
                    .map(|_| {
                        let length = LENGTHS[d.pick(LENGTHS.len())];
                        let used = USES[d.pick(USES.len())];
                        let resets_at = match d.pick(5) {
                            0 => 0,
                            1 => now - (d.pick(SESSION as usize * 2) as i64),
                            2 => now,
                            3 => now + 1 + (d.pick(SESSION as usize) as i64),
                            _ => now - (d.pick(500) as i64),
                        };
                        win(length, used, resets_at)
                    })
                    .collect();
                plan(IDS[idx], windows)
            })
            .collect();

        let mut marks = Marks::new();
        for &id in IDS {
            if d.bit() {
                let sent = now - (d.pick((SESSION * 2) as usize) as i64) + 100;
                marks.insert(id.into(), Mark { sent, tries: d.pick(5) as u8, ok: d.bit() });
            }
        }

        let due_ids = ping::due(&cfg, &plans, &marks, now);

        // Invariant 1: every returned id is enabled.
        for id in &due_ids {
            assert!(ping::enabled(&cfg, id), "case {case}: disabled id {id} returned");
        }

        // Invariant 2: returned ids follow the exact order of `plans`.
        let mut last_pos = None;
        for id in &due_ids {
            let pos = plans.iter().position(|p| &p.id == id).expect("returned id must exist in plans");
            if let Some(prev) = last_pos {
                assert!(pos > prev, "case {case}: order broken for {due_ids:?}");
            }
            last_pos = Some(pos);
        }

        // Invariant 3: calling `due` immediately after `started(..., id, now)` never returns `id`.
        for id in &due_ids {
            let mut next_marks = marks.clone();
            ping::started(&mut next_marks, id, now);
            let after = ping::due(&cfg, &plans, &next_marks, now);
            assert!(!after.contains(id), "case {case}: {id} still due immediately after started at now={now}");
        }
    }
}

#[test]
fn due_waits_for_slack_window_but_not_rolling_reset() {
    let cfg = all_on();
    let mut marks = Marks::new();
    marks.insert("claude".into(), Mark { sent: 10_000, tries: 1, ok: true });

    let slack_plan = vec![plan("claude", vec![win(SESSION, 0.0, 28_020)])];
    assert!(ping::due(&cfg, &slack_plan, &marks, 28_000).is_empty(), "window opened by sent=10000 is still running within SLACK");
    assert_eq!(ping::due(&cfg, &slack_plan, &marks, 28_020), vec!["claude"]);

    ping::started(&mut marks, "claude", 28_020);
    assert!(ping::due(&cfg, &slack_plan, &marks, 28_080).is_empty(), "must not re-send 60s after started(28020)");

    // Rolling resets_at (now + SESSION, beyond sent + SESSION + SLACK) must be due once now >= sent + SESSION.
    let mut rolling_marks = Marks::new();
    rolling_marks.insert("claude".into(), Mark { sent: 10_000, tries: 1, ok: true });
    for now in [10_000 + SESSION, 10_000 + SESSION + SLACK + 60] {
        let rolling = vec![plan("claude", vec![win(SESSION, 0.0, now + SESSION)])];
        assert_eq!(ping::due(&cfg, &rolling, &rolling_marks, now), vec!["claude"], "rolling resets_at at now={now}");
    }
}

#[test]
fn due_treats_future_mark_as_none() {
    let cfg = all_on();
    let plans = vec![plan("claude", vec![win(SESSION, 0.0, NOW + 3600)])];

    for mark in
        [Mark { sent: NOW + 1, tries: 1, ok: true }, Mark { sent: NOW + 3600, tries: 1, ok: true }, Mark { sent: NOW + 1, tries: 1, ok: false }, Mark { sent: NOW + 3600, tries: TRIES, ok: false }]
    {
        let mut marks = Marks::new();
        marks.insert("claude".into(), mark.clone());
        assert_eq!(ping::due(&cfg, &plans, &marks, NOW), vec!["claude"], "future mark {mark:?} must count as none");
    }
}

#[test]
fn due_prefers_unlabelled_session_window() {
    let cfg = all_on();
    let marks = Marks::new();

    let opus_zero_unlabelled_used = vec![plan(
        "claude",
        vec![Window { label: "Opus".into(), used: 0.0, resets_at: NOW + 3600, length: SESSION }, Window { label: String::new(), used: 40.0, resets_at: NOW + 3600, length: SESSION }],
    )];
    assert!(ping::due(&cfg, &opus_zero_unlabelled_used, &marks, NOW).is_empty());

    let opus_used_unlabelled_zero = vec![plan(
        "claude",
        vec![Window { label: "Opus".into(), used: 40.0, resets_at: NOW + 3600, length: SESSION }, Window { label: String::new(), used: 0.0, resets_at: NOW + 3600, length: SESSION }],
    )];
    assert_eq!(ping::due(&cfg, &opus_used_unlabelled_zero, &marks, NOW), vec!["claude"]);
}

#[test]
fn due_simulation_no_double_send_within_hour() {
    let cfg = all_on();
    let mut d = Dice(0xD1B5_4A32_D192_ED03);
    let start = 10_000;

    for trial in 0..50 {
        let resets_at = match d.pick(4) {
            0 => 0,
            1 => start - (d.pick(SESSION as usize) as i64),
            2 => start + 3600 + (d.pick((SESSION - 3600) as usize) as i64),
            _ => start + SESSION + 1 + (d.pick(SLACK as usize) as i64),
        };
        let plans = vec![plan("claude", vec![win(SESSION, 0.0, resets_at)])];
        let mut marks = Marks::new();
        let mut last_ok: Option<i64> = None;

        for step in 0..=(24 * 60) {
            let now = start + step * 60;
            if ping::due(&cfg, &plans, &marks, now).iter().any(|id| id == "claude") {
                ping::started(&mut marks, "claude", now);
                ping::finished(&mut marks, "claude", true);
                if let Some(prev) = last_ok {
                    assert!(now - prev >= 3600, "trial {trial} (resets_at={resets_at}): sent twice at {prev} and {now} (gap {}s < 3600s)", now - prev);
                }
                last_ok = Some(now);
            }
        }
    }
}
