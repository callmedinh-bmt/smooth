//! When to send an AI a message so that its next 5-hour window starts counting at once.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::config::Ai;
use crate::usage::Plan;

/// Length of the windows this is about, in seconds.
pub const SESSION: i64 = 5 * 3600;
/// Wait before trying again after a failure.
pub const RETRY: i64 = 300;
/// Failures in a row before waiting for the next window.
pub const TRIES: u8 = 3;
/// How much later than the message its window may seem to have opened.
pub const SLACK: i64 = 600;

/// The last message sent for one plan.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mark {
    pub sent: i64,
    pub tries: u8,
    pub ok: bool,
}
/// By plan id.
pub type Marks = BTreeMap<String, Mark>;

/// Is this switched on for the plan with this id? Only `claude`, `codex`, `antigravity-gemini` and
/// `antigravity-claude` can be.
pub fn enabled(cfg: &Ai, id: &str) -> bool {
    match id {
        "claude" => cfg.ping_claude,
        "codex" => cfg.ping_codex,
        "antigravity-gemini" | "antigravity-claude" => cfg.ping_antigravity,
        _ => false,
    }
}

/// The ids of the plans to send a message to now, in the order of `plans`.
///
/// A plan is due when it is enabled, has a window of length `SESSION` (the unlabelled one if there is
/// one) whose `current(now)` use is 0, no longer window of it is at 100, and its mark allows it
/// (a mark from the future, after the clock was set back, counts as none):
/// * no mark: yes;
/// * failed (`!ok`) with `tries < TRIES`: once `now - sent >= RETRY`;
/// * otherwise: once the window says it started over after the message (`sent < resets_at <= now`),
///   or once `now >= sent + SESSION` unless the window that message opened is still running
///   (`now < resets_at <= sent + SESSION + SLACK`; a later `resets_at` is one that rolls along
///   while nothing is used).
pub fn due(cfg: &Ai, plans: &[Plan], marks: &Marks, now: i64) -> Vec<String> {
    let mut out = Vec::new();
    for p in plans {
        if !enabled(cfg, &p.id) {
            continue;
        }
        let Some(session) = p.windows.iter().filter(|w| w.length == SESSION).min_by_key(|w| !w.label.is_empty()) else { continue };
        if session.current(now).used != 0.0 {
            continue;
        }
        if p.windows.iter().any(|w| w.length > SESSION && w.current(now).used >= 100.0) {
            continue;
        }
        let reset = session.resets_at;
        let ready = match marks.get(&p.id).filter(|m| m.sent <= now) {
            None => true,
            Some(m) if !m.ok && m.tries < TRIES => now - m.sent >= RETRY,
            Some(m) => {
                let started_over = m.sent < reset && reset <= now;
                // Waiting out the window the message opened keeps a second one from following right behind.
                let still_ours = now < reset && reset <= m.sent + SESSION + SLACK;
                started_over || (now >= m.sent + SESSION && !still_ours)
            }
        };
        if ready {
            out.push(p.id.clone());
        }
    }
    out
}

/// A message is on its way: `sent = now`, `ok = false`; `tries` counts up while the last one failed
/// and `tries < TRIES`, else starts at 1 again.
pub fn started(marks: &mut Marks, id: &str, now: i64) {
    let tries = match marks.get(id) {
        Some(m) if !m.ok && m.tries < TRIES => m.tries + 1,
        _ => 1,
    };
    marks.insert(id.into(), Mark { sent: now, tries, ok: false });
}

/// How the message went. Nothing happens for an id without a mark.
pub fn finished(marks: &mut Marks, id: &str, ok: bool) {
    if let Some(m) = marks.get_mut(id) {
        m.ok = ok;
    }
}

/// Reads what `marks_text` wrote; anything else is empty.
pub fn marks(text: &str) -> Marks {
    serde_json::from_str(text).unwrap_or_default()
}

pub fn marks_text(marks: &Marks) -> String {
    serde_json::to_string_pretty(marks).unwrap_or_else(|_| "{}".into())
}
