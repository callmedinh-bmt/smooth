//! How much of an AI plan is used up, read from what the tools leave on this PC.
use crate::config::{Ai, Number, Seat};
use crate::date::{Date, DAY};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    /// What is limited, when it is not simply everything: a model, a feature.
    pub label: String,
    /// Per cent.
    pub used: f32,
    /// Unix seconds; 0 when nobody said.
    pub resets_at: i64,
    pub length: i64,
}

/// One account somewhere.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    /// Stays the same from one reading to the next, whoever did the reading.
    pub id: String,
    pub name: String,
    /// Whose service it is; may be the same as the name.
    pub maker: String,
    pub windows: Vec<Window>,
    /// When the numbers were written, Unix seconds.
    pub seen: i64,
    /// How often a limit can still be reset by hand.
    pub spare: u32,
}

/// Something worth telling.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    NearlyOut,
    Fresh,
}
const NEARLY: f32 = 90.0;

/// What happened between two readings of the same limit, in per cent.
pub fn turn(was: f32, is: f32) -> Option<Turn> {
    match (was >= NEARLY, is >= NEARLY) {
        (false, true) => Some(Turn::NearlyOut),
        (true, false) if is < was / 2.0 => Some(Turn::Fresh),
        _ => None,
    }
}

impl Window {
    /// The window as of `now`: after its reset nothing is used.
    pub fn current(&self, now: i64) -> Window {
        let over = self.resets_at > 0 && now >= self.resets_at;
        Window { used: if over { 0.0 } else { self.used }, ..self.clone() }
    }
    /// How much of its time has gone by, 0–1.
    pub fn gone(&self, now: i64) -> Option<f32> {
        let left = self.resets_at - now;
        (self.length > 0 && left > 0 && left <= self.length).then_some(1.0 - left as f32 / self.length as f32)
    }
    /// In how many seconds it will be used up, if things go on like this and that is before the reset.
    pub fn runs_out(&self, now: i64) -> Option<i64> {
        let left = self.resets_at - now;
        let gone = self.length - left;
        // The first moments of a window say little about the rest.
        if left <= 0 || gone <= self.length / 20 || self.used <= 1.0 {
            return None;
        }
        let empty = ((100.0 - self.used) * gone as f32 / self.used) as i64;
        (empty < left).then_some(empty.max(0))
    }
}

/// How worried to be about a limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// Under 60 per cent used.
    Calm,
    /// 60 to 80, both included.
    Busy,
    /// Over 80.
    High,
    /// Over 92, or at this pace used up before the reset.
    Critical,
}

impl Window {
    pub fn level(&self, now: i64) -> Level {
        let cur = self.current(now);
        if cur.used > 92.0 || self.runs_out(now).is_some() {
            Level::Critical
        } else if cur.used < 60.0 {
            Level::Calm
        } else if cur.used <= 80.0 {
            Level::Busy
        } else {
            Level::High
        }
    }
}

/// Which critical limits have been looked at, so that they stop calling for attention.
/// A limit is told apart by its plan's id, its label and its length.
#[derive(Default)]
pub struct Alarm {
    /// Per cent used when it was looked at.
    seen: std::collections::HashMap<(String, String, i64), f32>,
}

impl Alarm {
    /// Is any of these (plan id, limit) critical and not looked at? Forgets a look once less than
    /// half of what was used then is used, as after a reset.
    pub fn ringing(&mut self, shown: &[(&str, Window)], now: i64) -> bool {
        let mut ring = false;
        for (id, w) in shown {
            let key = ((*id).to_string(), w.label.clone(), w.length);
            let cur = w.current(now);
            if self.seen.get(&key).is_some_and(|&was| cur.used < was / 2.0) {
                self.seen.remove(&key);
            }
            if w.level(now) == Level::Critical && !self.seen.contains_key(&key) {
                ring = true;
            }
        }
        ring
    }
    /// The critical ones among these have been looked at.
    pub fn acknowledge(&mut self, shown: &[(&str, Window)], now: i64) {
        for (id, w) in shown {
            if w.level(now) == Level::Critical {
                self.seen.insert(((*id).to_string(), w.label.clone(), w.length), w.current(now).used);
            }
        }
    }
}

impl Plan {
    /// The one number that stands for the whole plan.
    pub fn main(&self, which: Number, now: i64) -> Option<Window> {
        // A limit on everything says more than one on a single model.
        let whole: Vec<_> = self.windows.iter().filter(|w| w.label.is_empty()).collect();
        let from = if whole.is_empty() { self.windows.iter().collect() } else { whole };
        let from = from.into_iter().map(|w| w.current(now));
        match which {
            Number::Fullest => from.max_by(|a, b| a.used.total_cmp(&b.used)),
            Number::Session => from.min_by_key(|w| w.length),
            Number::Week => from.min_by_key(|w| (w.length - 7 * DAY).abs()),
        }
    }
}

/// Where each account is shown. Unless told otherwise, the first account of each of the first three
/// services is on the bar.
pub fn seats(cfg: &Ai, plans: &[Plan]) -> Vec<Seat> {
    let mut makers: Vec<&str> = vec![];
    plans
        .iter()
        .map(|p| {
            let first = !makers.contains(&p.maker.as_str());
            if first {
                makers.push(&p.maker);
            }
            cfg.accounts.get(&p.id).copied().unwrap_or(if first && makers.len() <= 3 { Seat::Bar } else { Seat::Panel })
        })
        .collect()
}

/// The same account can be read in more than one way: keep the newest numbers, in the order of first sight. When a limit starts over is
/// as true as before if only an older reading says it.
pub fn merge(all: Vec<Plan>) -> Vec<Plan> {
    let mut out: Vec<Plan> = vec![];
    for p in all {
        match out.iter_mut().find(|o| o.id == p.id) {
            Some(o) => {
                let old = if p.seen > o.seen { std::mem::replace(o, p) } else { p };
                for w in o.windows.iter_mut().filter(|w| w.resets_at == 0) {
                    let same = old.windows.iter().find(|x| x.label == w.label && x.length == w.length && x.resets_at > o.seen);
                    w.resets_at = same.map_or(0, |x| x.resets_at);
                }
            }
            None => out.push(p),
        }
    }
    out
}

fn num(v: &Value, keys: &[&str]) -> Option<f64> {
    keys.iter().find_map(|k| v.get(k)).and_then(|x| x.as_f64().or_else(|| x.as_str()?.parse().ok()))
}
/// Whole seconds, within reason: what is read may be anything.
fn secs(n: f64) -> i64 {
    n.clamp(0.0, 1e11) as i64
}
fn length(minutes: Option<f64>) -> i64 {
    secs(minutes.unwrap_or(0.0) * 60.0)
}
/// A moment as Unix seconds, or written out: `2026-12-26T17:50:51.000Z`.
fn moment(v: &Value) -> Option<i64> {
    if let Some(n) = v.as_f64() {
        // Some count in thousandths.
        return Some(secs(if n > 1e11 { n / 1000.0 } else { n }));
    }
    let s = v.as_str()?;
    let day = Date::parse(s.get(..10)?)?;
    let part = |r: std::ops::Range<usize>| s.get(r).and_then(|x| x.parse::<i64>().ok());
    let mut t = day.days() * DAY;
    if s.len() > 10 {
        t += part(11..13)? * 3600 + part(14..16)? * 60 + part(17..19).unwrap_or(0);
    }
    // `+02:00` at the end.
    let zone = s.len().checked_sub(6).and_then(|i| s.get(i..)).filter(|z| s.len() > 19 && z.starts_with(['+', '-']) && z.as_bytes()[3] == b':');
    if let Some(z) = zone {
        let away = z.get(1..3)?.parse::<i64>().ok()? * 3600 + z.get(4..6)?.parse::<i64>().ok()? * 60;
        t -= if z.starts_with('-') { -away } else { away };
    }
    Some(t)
}

/// What Claude Code passes to a status line command on stdin.
pub fn claude(json: &str, seen: i64) -> Option<Plan> {
    let v: Value = serde_json::from_str(json).ok()?;
    claude_plan(v.get("rate_limits")?, seen, |w, length| Some(Window { label: String::new(), used: num(w, &["used_percentage"])? as f32, resets_at: secs(num(w, &["resets_at"])?), length }))
}

/// The five hours and the week of a Claude plan, if at least one of them can be read.
fn claude_plan(limits: &Value, seen: i64, read: impl Fn(&Value, i64) -> Option<Window>) -> Option<Plan> {
    let kinds = [("five_hour", 5 * 3600), ("seven_day", 7 * DAY)];
    let given = |k: &str| limits.get(k).filter(|w| !w.is_null());
    let known = kinds.iter().any(|&(k, length)| given(k).and_then(|w| read(w, length)).is_some());
    // Claude Code leaves a window out once it has reset, until the next answer: nothing is used then, the limit is still there.
    let windows: Vec<_> = kinds
        .iter()
        .filter_map(|&(k, length)| match given(k) {
            Some(w) => read(w, length),
            None => Some(Window { label: String::new(), used: 0.0, resets_at: 0, length }),
        })
        .collect();
    known.then(|| Plan { id: "claude".into(), name: "Claude".into(), maker: "Claude".into(), windows, seen, spare: 0 })
}

/// The access token in Claude Code's `.credentials.json`, unless it has run out. It is never refreshed here: that would sign Claude Code out.
pub fn claude_token(json: &str, now: i64) -> Option<String> {
    let v: Value = serde_json::from_str(json).ok()?;
    let login = v.get("claudeAiOauth")?;
    if (login.get("expiresAt")?.as_f64()? / 1000.0) as i64 <= now {
        return None;
    }
    // It goes into a header line: nothing that could end it or start another.
    let token = login.get("accessToken")?.as_str()?;
    (!token.is_empty() && token.chars().all(|c| c.is_ascii_graphic() && c != '"' && c != '\\')).then(|| token.to_string())
}

/// What `api.anthropic.com/api/oauth/usage` answers.
pub fn claude_api(json: &str, seen: i64) -> Option<Plan> {
    let v: Value = serde_json::from_str(json).ok()?;
    claude_plan(&v, seen, |w, length| {
        let resets_at = w.get("resets_at").and_then(moment).unwrap_or(0).max(0);
        Some(Window { label: String::new(), used: w.get("utilization")?.as_f64()?.clamp(0.0, 100.0) as f32, resets_at, length })
    })
}

/// Session files arrive in descending modification order. A later write can be
/// unrelated to limits, so compare the readings themselves until no newer one can fit.
pub fn newest_codex<T>(files: &[(i64, T)], signed_in: Option<i64>, read: impl Fn(&T) -> Option<Vec<u8>>) -> Option<Plan> {
    let mut best: Option<Plan> = None;
    for (at, file) in files {
        if signed_in.is_some_and(|t| *at <= t) || best.as_ref().is_some_and(|p| p.seen >= *at) {
            break;
        }
        let Some(bytes) = read(file) else { continue };
        // File timestamps alone cannot establish which side of a sign-in a reading belongs to.
        let fallback = if signed_in.is_some() { 0 } else { *at };
        let Some(plan) = codex(&String::from_utf8_lossy(&bytes), fallback) else { continue };
        if signed_in.is_some_and(|t| plan.seen <= t) {
            continue;
        }
        if best.as_ref().is_none_or(|p| p.seen < plan.seen) {
            best = Some(plan);
        }
    }
    best
}
/// The history the Claude app keeps of the limits of the plan. It does not say when they start over, so a limit counts as over once all
/// of its time has gone by since.
pub fn claude_app(json: &str, now: i64) -> Option<Plan> {
    let v: Value = serde_json::from_str(json).ok()?;
    let (seen, last) = v.get("samples")?.as_array()?.iter().filter_map(|s| Some((secs(num(s, &["t"])? / 1000.0), s.get("u")?))).max_by_key(|s| s.0)?;
    let win = |k: &str, length: i64| {
        let used = num(last, &[k])?.clamp(0.0, 100.0) as f32;
        Some(Window { label: String::new(), used: if now - seen >= length { 0.0 } else { used }, resets_at: 0, length })
    };
    let windows: Vec<_> = [win("fh", 5 * 3600), win("sd", 7 * DAY)].into_iter().flatten().collect();
    (!windows.is_empty()).then(|| Plan { id: "claude".into(), name: "Claude".into(), maker: "Claude".into(), windows, seen, spare: 0 })
}

/// What `agy usage` prints: group, limit, what remains and when it starts over, with tabs between.
pub fn antigravity(out: &str, seen: i64) -> Vec<Plan> {
    let mut plans: Vec<Plan> = vec![];
    for line in out.lines() {
        let mut cols = line.split('\t');
        let (Some(group), Some(limit), Some(rem)) = (cols.next(), cols.next(), cols.next()) else { continue };
        let Some(short) = group.split_whitespace().next() else { continue };
        let length = match limit.trim() {
            "Five Hour Limit Remaining" => 5 * 3600,
            "Weekly Limit Remaining" => 7 * DAY,
            _ => continue,
        };
        let Some(pct) = rem.trim().strip_suffix('%').and_then(|s| s.parse::<f32>().ok()).filter(|n| n.is_finite()) else { continue };
        let used = (100.0 - pct.clamp(0.0, 100.0)).clamp(0.0, 100.0);
        let resets_at = cols.next().map(str::trim).filter(|s| !s.is_empty()).and_then(|s| moment(&Value::String(s.into()))).unwrap_or(0);
        let id = format!("antigravity-{}", short.to_lowercase());
        let win = Window { label: String::new(), used, resets_at, length };
        match plans.iter_mut().find(|p| p.id == id) {
            Some(p) => p.windows.push(win),
            None => plans.push(Plan { id, name: format!("Antigravity {}", crate::i18n::capital(short)), maker: "Antigravity".into(), windows: vec![win], seen, spare: 0 }),
        }
    }
    for p in &mut plans {
        p.windows.sort_by_key(|w| w.length);
    }
    plans
}

/// The last limits recorded in a Codex session file (one JSON object per line).
pub fn codex(jsonl: &str, seen: i64) -> Option<Plan> {
    jsonl.lines().rev().filter(|l| l.contains("rate_limits")).find_map(|l| {
        let v: Value = serde_json::from_str(l).ok()?;
        if v.get("type").is_some_and(|t| t != "event_msg") || v.pointer("/payload/type").is_some_and(|t| t != "token_count") {
            return None;
        }
        let limits = v.pointer("/payload/rate_limits").or_else(|| v.get("rate_limits"))?;
        // Extra limits (for example, a single model) can follow the plan in the same session.
        if limits.get("limit_id").and_then(Value::as_str).is_some_and(|id| !id.is_empty() && id != "codex") {
            return None;
        }
        // Later writes to the session do not make this reading newer.
        let seen = v.get("timestamp").and_then(moment).unwrap_or(seen);
        let mut windows = vec![];
        for k in ["primary", "secondary"] {
            let Some(w) = limits.get(k).filter(|w| w.is_object()) else { continue };
            let long = num(w, &["window_minutes"]).map(|m| length(Some(m))).unwrap_or(if k == "primary" { 5 * 3600 } else { 7 * DAY });
            let resets_at = num(w, &["resets_at", "resetsAt", "reset_at"]).map(secs).or_else(|| num(w, &["resets_in_seconds"]).map(|t| seen + secs(t))).unwrap_or(0);
            windows.push(Window { label: String::new(), used: num(w, &["used_percent", "usedPercent"])? as f32, resets_at, length: long });
        }
        (!windows.is_empty()).then(|| Plan { id: "codex".into(), name: "Codex".into(), maker: "Codex".into(), windows, seen, spare: 0 })
    })
}

/// One of the files in which T3 Code keeps what it knows about a provider.
pub fn t3(json: &str) -> Option<Plan> {
    let v: Value = serde_json::from_str(json).ok()?;
    let text = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default();
    if v.get("enabled").and_then(Value::as_bool) == Some(false) {
        return None;
    }
    let limits = v.get("usageLimits")?;
    let windows: Vec<_> = limits
        .get("windows")?
        .as_array()?
        .iter()
        .filter_map(|w| {
            let label = w.get("label").and_then(Value::as_str).unwrap_or_default();
            Some(Window {
                label: if ["", "Session", "Weekly", "Monthly", "Overall"].contains(&label) { String::new() } else { label.into() },
                used: num(w, &["usedPercent"])? as f32,
                resets_at: w.get("resetsAt").and_then(moment).unwrap_or(0),
                length: length(num(w, &["windowDurationMins"])),
            })
        })
        .collect();
    let (driver, instance) = (text("driver"), text("instanceId"));
    let maker = match driver {
        "claudeAgent" => "Claude".into(),
        "opencode" => "OpenCode".into(),
        d => crate::i18n::capital(d),
    };
    let id = match instance {
        "claudeAgent" => "claude",
        "" => driver,
        i => i,
    };
    if windows.is_empty() || id.is_empty() {
        return None;
    }
    Some(Plan {
        id: id.into(),
        name: if text("displayName").is_empty() { maker.clone() } else { text("displayName").into() },
        maker,
        windows,
        seen: limits.get("checkedAt").and_then(moment).unwrap_or(0),
        spare: limits.pointer("/resetCredits/availableCount").and_then(Value::as_u64).unwrap_or(0) as u32,
    })
}

/// Numbers somebody writes down for us: one account, a list of them, or `{"accounts": […]}`.
/// `{"name": "…", "windows": [{"label": "…", "used": 42, "of": 100, "resets_at": …, "minutes": 10080}]}`
pub fn own(json: &str, from: &str, seen: i64) -> Vec<Plan> {
    if let Some(p) = t3(json) {
        return vec![p];
    }
    let Ok(v) = serde_json::from_str::<Value>(json) else { return vec![] };
    let list = match v.get("accounts").unwrap_or(&v) {
        Value::Array(a) => a.clone(),
        one => vec![one.clone()],
    };
    let plan = |v: &Value| {
        let name = v.get("name")?.as_str()?.to_string();
        let one = |w: &Value| {
            let of = num(w, &["of"]).filter(|o| *o > 0.0).unwrap_or(100.0);
            Some(Window {
                label: w.get("label").and_then(Value::as_str).unwrap_or_default().into(),
                used: (num(w, &["used"])? / of * 100.0).clamp(0.0, 100.0) as f32,
                resets_at: w.get("resets_at").and_then(moment).unwrap_or(0),
                length: length(num(w, &["minutes"])),
            })
        };
        let windows: Vec<_> = v.get("windows")?.as_array()?.iter().filter_map(one).collect();
        let seen = v.get("seen").and_then(moment).unwrap_or(seen);
        (!windows.is_empty()).then(|| Plan { id: format!("{from}#{name}"), maker: name.clone(), name, windows, seen, spare: 0 })
    };
    list.iter().filter_map(plan).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn win(used: f32, resets_at: i64, length: i64) -> Window {
        Window { label: String::new(), used, resets_at, length }
    }
    #[test]
    fn reads_claude() {
        let p = claude(r#"{"model":{},"rate_limits":{"five_hour":{"used_percentage":34,"resets_at":1000},"seven_day":{"used_percentage":58.5,"resets_at":2000}}}"#, 5).unwrap();
        assert_eq!(p.windows, [win(34.0, 1000, 18000), win(58.5, 2000, 7 * DAY)]);
        assert_eq!(claude(r#"{"rate_limits":{}}"#, 0), None);
        assert_eq!(claude("nope", 0), None);
    }
    const APP: &str = r#"{"version":2,"samples":[{"t":100000000,"org":"a","u":{"fh":9,"sd":28}},{"t":101000000,"org":"a","u":{"fh":12,"sd":28}},{"t":99000000,"u":{}}]}"#;
    #[test]
    fn reads_the_claude_app() {
        let used = |now| claude_app(APP, now).unwrap().windows.iter().map(|w| w.used).collect::<Vec<_>>();
        let p = claude_app(APP, 101_000).unwrap();
        assert_eq!((p.id.as_str(), p.seen), ("claude", 101_000));
        assert_eq!(p.windows, [win(12.0, 0, 18000), win(28.0, 0, 7 * DAY)]);
        assert_eq!((used(101_000 + 17_999), used(101_000 + 18_000), used(101_000 + 7 * DAY)), (vec![12.0, 28.0], vec![0.0, 28.0], vec![0.0, 0.0]));
        for bad in ["", "[]", "{}", r#"{"samples":[]}"#, r#"{"samples":[{"t":1,"u":{}}]}"#, r#"{"samples":[{"t":"x","u":{"fh":1}}]}"#] {
            assert_eq!(claude_app(bad, 0), None, "{bad}");
        }
    }
    #[test]
    fn an_older_reading_can_know_when_it_starts_over() {
        let line = |resets: i64, seen| claude(&format!(r#"{{"rate_limits":{{"five_hour":{{"used_percentage":5,"resets_at":{resets}}}}}}}"#), seen).unwrap();
        let app = || claude_app(APP, 101_000).unwrap();
        for all in [vec![line(110_000, 95_000), app()], vec![app(), line(110_000, 95_000)]] {
            let m = merge(all);
            assert_eq!((m.len(), &m[0].windows[..]), (1, &[win(12.0, 110_000, 18000), win(28.0, 0, 7 * DAY)][..]));
        }
        assert_eq!(merge(vec![line(100_500, 95_000), app()])[0].windows[0].resets_at, 0, "that one was over before");
        assert_eq!(merge(vec![app(), line(120_000, 102_000)])[0].windows, [win(5.0, 120_000, 18000), win(0.0, 0, 7 * DAY)], "a newer one counts whole");
    }
    #[test]
    fn claude_fills_missing_or_null_window_when_other_is_present() {
        let only_7d = claude(r#"{"rate_limits":{"seven_day":{"used_percentage":42.5,"resets_at":2000}}}"#, 10).unwrap();
        assert_eq!(only_7d.windows, [win(0.0, 0, 5 * 3600), win(42.5, 2000, 7 * DAY)]);

        let only_5h = claude(r#"{"rate_limits":{"five_hour":{"used_percentage":15,"resets_at":1000}}}"#, 11).unwrap();
        assert_eq!(only_5h.windows, [win(15.0, 1000, 5 * 3600), win(0.0, 0, 7 * DAY)]);

        let null_5h = claude(r#"{"rate_limits":{"five_hour":null,"seven_day":{"used_percentage":80,"resets_at":3000}}}"#, 12).unwrap();
        assert_eq!(null_5h.windows, [win(0.0, 0, 5 * 3600), win(80.0, 3000, 7 * DAY)]);

        let null_7d = claude(r#"{"rate_limits":{"five_hour":{"used_percentage":64,"resets_at":1500},"seven_day":null}}"#, 13).unwrap();
        assert_eq!(null_7d.windows, [win(64.0, 1500, 5 * 3600), win(0.0, 0, 7 * DAY)]);

        for none_case in [
            r#"{"rate_limits":{}}"#,
            r#"{"rate_limits":{"five_hour":null,"seven_day":null}}"#,
            r#"{"rate_limits":{"spend_limit":{"used_percentage":10,"resets_at":5000}}}"#,
            r#"{"rate_limits":{"five_hour":null,"spend_limit":{"used_percentage":10,"resets_at":5000}}}"#,
        ] {
            assert_eq!(claude(none_case, 14), None, "{none_case}");
        }
    }
    #[test]
    fn claude_window_combinations_property() {
        #[derive(Clone, Copy)]
        enum Spec {
            Missing,
            Null,
            Present(f32, i64),
        }
        let used_vals = [0.0f32, 0.5, 37.25, 99.9, 100.0];
        let reset_vals = [0i64, 1, 1_700_000_000];
        let mut specs = vec![Spec::Missing, Spec::Null];
        for &u in &used_vals {
            for &r in &reset_vals {
                specs.push(Spec::Present(u, r));
            }
        }
        let mut seen = 1000;
        for &fh in &specs {
            for &sd in &specs {
                seen += 1;
                let mut entries = Vec::new();
                match fh {
                    Spec::Missing => {}
                    Spec::Null => entries.push(r#""five_hour":null"#.to_string()),
                    Spec::Present(u, r) => entries.push(format!(r#""five_hour":{{"used_percentage":{u},"resets_at":{r}}}"#)),
                }
                match sd {
                    Spec::Missing => {}
                    Spec::Null => entries.push(r#""seven_day":null"#.to_string()),
                    Spec::Present(u, r) => entries.push(format!(r#""seven_day":{{"used_percentage":{u},"resets_at":{r}}}"#)),
                }
                let json = format!(r#"{{"rate_limits":{{{}}}}}"#, entries.join(","));
                let got = claude(&json, seen);
                match (fh, sd) {
                    (Spec::Missing | Spec::Null, Spec::Missing | Spec::Null) => {
                        assert_eq!(got, None, "{json}");
                    }
                    _ => {
                        let expected_fh = match fh {
                            Spec::Present(u, r) => win(u, r, 5 * 3600),
                            Spec::Missing | Spec::Null => win(0.0, 0, 5 * 3600),
                        };
                        let expected_sd = match sd {
                            Spec::Present(u, r) => win(u, r, 7 * DAY),
                            Spec::Missing | Spec::Null => win(0.0, 0, 7 * DAY),
                        };
                        let plan = got.unwrap_or_else(|| panic!("expected Some for {json}"));
                        assert_eq!((plan.id.as_str(), plan.seen), ("claude", seen));
                        assert_eq!(plan.windows, [expected_fh, expected_sd], "{json}");
                    }
                }
            }
        }
    }
    #[test]
    fn merge_newer_statusline_without_five_hour_keeps_zero_five_hour_window() {
        let app = || claude_app(APP, 101_000).unwrap();
        let newer = || claude(r#"{"rate_limits":{"seven_day":{"used_percentage":40,"resets_at":200000}}}"#, 102_000).unwrap();
        for all in [vec![app(), newer()], vec![newer(), app()]] {
            let m = merge(all);
            assert_eq!(m.len(), 1);
            assert_eq!(m[0].seen, 102_000);
            assert_eq!(m[0].windows, [win(0.0, 0, 5 * 3600), win(40.0, 200_000, 7 * DAY)]);
        }
    }
    #[test]
    fn reads_the_last_codex_line() {
        let f = "{\"payload\":{\"type\":\"token_count\",\"rate_limits\":{\"primary\":{\"used_percent\":10.0,\"window_minutes\":300,\"resets_at\":50}}}}\n{\"x\":1}\n{\"payload\":{\"rate_limits\":{\"primary\":{\"used_percent\":46.0,\"window_minutes\":300,\"resets_at\":99},\"secondary\":{\"used_percent\":61.0,\"window_minutes\":10080,\"resets_in_seconds\":10}}}}\nbroken rate_limits";
        assert_eq!(codex(f, 100).unwrap().windows, [win(46.0, 99, 18000), win(61.0, 110, 7 * DAY)]);
    }
    #[test]
    fn switching_accounts_waits_for_a_new_reading() {
        let line = r#"{"timestamp":90,"payload":{"type":"token_count","rate_limits":{"primary":{"used_percent":99,"resets_at":700}}}}"#;
        let files = [(130, line), (119, line)];
        let read = |s: &&str| Some(s.as_bytes().to_vec());
        assert_eq!(newest_codex(&files, None, read).unwrap().seen, 90);
        assert_eq!(newest_codex(&files, Some(100), read), None);
        assert_eq!(newest_codex(&files, Some(90), read), None);
        let missing = line.replace(r#""timestamp":90,"#, "");
        assert_eq!(newest_codex(&[(130, missing.as_str())], Some(100), read), None);
        let fresh =
            r#"{"timestamp":115,"type":"event_msg","payload":{"type":"token_count","rate_limits":{"primary":{"used_percent":53,"resets_at":700},"secondary":{"used_percent":8,"resets_at":800}}}}"#;
        let plan = newest_codex(&[(130, line), (119, fresh)], Some(100), read).unwrap();
        assert_eq!(plan.seen, 115);
        let ai = Ai::default();
        let left = |which| (ai.shown(plan.main(which, 120).unwrap().used / 100.0) * 100.0).round() as i32;
        assert_eq!((left(Number::Session), left(Number::Week)), (47, 92));
    }
    #[test]
    fn unrelated_session_events_are_not_usage_readings() {
        let quoted = r#"{"type":"response_item","payload":{"rate_limits":{"primary":{"used_percent":1,"resets_at":900}}}}"#;
        assert_eq!(codex(quoted, 135), None);
    }
    #[test]
    fn a_separate_limit_is_not_the_codex_plan() {
        let plan = r#"{"payload":{"rate_limits":{"limit_id":"codex","primary":{"used_percent":46,"resets_at":600}}}}"#;
        let other = r#"{"payload":{"rate_limits":{"limit_id":"codex_other","primary":{"used_percent":98,"resets_at":700}}}}"#;
        assert_eq!(codex(&format!("{plan}\n{other}"), 100).unwrap().windows, [win(46.0, 600, 18000)]);
        assert_eq!(codex(other, 100), None);
    }
    #[test]
    fn writing_to_a_session_does_not_refresh_its_limits() {
        let line = r#"{"timestamp":"1970-01-01T00:01:00.500Z","payload":{"rate_limits":{"primary":{"used_percent":80,"resets_in_seconds":30}}}}"#;
        let p = codex(line, 120).unwrap();
        assert_eq!(p.seen, 60);
        assert_eq!(p.windows, [win(80.0, 90, 18000)]);
        let files = [(120, Some(line.to_string())), (100, None), (80, Some(line.replace("01:00", "01:15"))), (70, None)];
        let newest = newest_codex(&files, None, |file| Some(file.as_ref()?.as_bytes().to_vec())).unwrap();
        assert_eq!((newest.seen, newest.windows[0].resets_at), (75, 105));
    }
    const T3: &str = r#"{"displayName":"Work","driver":"cursor","instanceId":"cursor_work","enabled":true,"auth":{"x":1},"usageLimits":{"checkedAt":"1970-01-02T00:00:10.500Z","windows":[
        {"id":"a","kind":"monthly","label":"Other Models","usedPercent":100,"resetsAt":"1970-01-03T01:00:00.000Z","windowDurationMins":44640},
        {"id":"t","kind":"monthly","label":"Overall","usedPercent":66.6,"resetsAt":"1970-01-03T01:00:00.000Z","windowDurationMins":44640}],"resetCredits":{"availableCount":2}}}"#;
    #[test]
    fn reads_t3_code() {
        let p = t3(T3).unwrap();
        assert_eq!((p.id.as_str(), p.name.as_str(), p.maker.as_str(), p.seen, p.spare), ("cursor_work", "Work", "Cursor", DAY + 10, 2));
        assert_eq!(p.windows[1], win(66.6, 2 * DAY + 3600, 44640 * 60));
        assert_eq!(p.main(Number::Fullest, 0).unwrap().used, 66.6, "one model being used up is not the whole plan");
        assert_eq!(t3(r#"{"driver":"claudeAgent","instanceId":"claudeAgent","usageLimits":{"windows":[{"label":"Weekly","usedPercent":3}]}}"#).unwrap().id, "claude");
        for bad in ["", "[]", "{}", r#"{"driver":"x","usageLimits":{"windows":[],"unavailable":{}}}"#, &T3.replace("true", "false")] {
            assert_eq!(t3(bad), None, "{bad}");
        }
    }
    #[test]
    fn reads_what_people_write() {
        let p = own(r#"[{"name":"Budget","windows":[{"label":"Tokens","used":5,"of":20,"resets_at":"1970-01-02","minutes":60}]},{"name":"empty","windows":[]},7]"#, "f", 9);
        assert_eq!((p.len(), p[0].id.as_str(), p[0].windows[0].used, p[0].windows[0].resets_at, p[0].seen), (1, "f#Budget", 25.0, DAY, 9));
        assert_eq!(own(r#"{"accounts":[{"name":"A","windows":[{"used":300}]}]}"#, "f", 0)[0].windows[0].used, 100.0);
        assert_eq!(own(T3, "f", 0)[0].id, "cursor_work");
        assert!(own("{", "f", 0).is_empty() && own("{}", "f", 0).is_empty());
    }
    #[test]
    fn knows_moments() {
        let m = |s: &str| moment(&Value::String(s.into()));
        assert_eq!(m("1970-01-01T02:00:00+02:00"), Some(0));
        assert_eq!(m("1970-01-01T00:00:05.250Z"), Some(5));
        assert_eq!(moment(&serde_json::json!(1_700_000_000_000i64)), Some(1_700_000_000));
        assert_eq!((m("soon"), m("1970-01-01T"), m("ąęśćżźółnń")), (None, None, None));
    }
    #[test]
    fn the_newest_reading_counts() {
        let p = |id: &str, seen| Plan { id: id.into(), seen, ..Default::default() };
        let m = merge(vec![p("a", 1), p("b", 5), p("a", 3), p("b", 2)]);
        assert_eq!(m.iter().map(|p| (p.id.as_str(), p.seen)).collect::<Vec<_>>(), [("a", 3), ("b", 5)]);
    }
    #[test]
    fn one_account_of_each_service_is_on_the_bar() {
        let p = |id: &str, maker: &str| Plan { id: id.into(), maker: maker.into(), ..Default::default() };
        let all = [p("a", "A"), p("a2", "A"), p("b", "B"), p("c", "C"), p("d", "D")];
        let mut cfg = Ai::default();
        assert_eq!(seats(&cfg, &all), [Seat::Bar, Seat::Panel, Seat::Bar, Seat::Bar, Seat::Panel]);
        cfg.accounts = [("a".to_string(), Seat::Hidden), ("a2".to_string(), Seat::Bar)].into();
        assert_eq!(seats(&cfg, &all)[..2], [Seat::Hidden, Seat::Bar]);
    }
    #[test]
    fn predicts() {
        let w = win(80.0, 18000, 18000);
        assert!(w.runs_out(9000).is_some_and(|s| (s - 2250).abs() < 3));
        assert_eq!((w.current(18000).used, win(80.0, 0, 0).current(5).used), (0.0, 80.0));
        assert_eq!((w.gone(9000), w.gone(-1), w.gone(18000)), (Some(0.5), None, None));
        assert_eq!((win(30.0, 7 * DAY, 7 * DAY).runs_out(5 * DAY), win(9.0, 18000, 18000).runs_out(10), win(50.0, 0, 0).runs_out(5)), (None, None, None));
    }
    #[test]
    fn codex_keeps_usage_without_reset_time() {
        let older = r#"{"payload":{"rate_limits":{"primary":{"used_percent":12,"resets_at":400},"secondary":{"used_percent":22,"resets_at":800}}}}"#;
        let latest = r#"{"payload":{"rate_limits":{"primary":{"used_percent":91,"window_minutes":300,"resets_at":null},"secondary":{"used_percent":53,"window_minutes":10080,"resets_at":900}}}}"#;
        let plan = codex(&format!("{older}\n{latest}"), 100).unwrap();
        assert_eq!(plan.windows, [win(91.0, 0, 18000), win(53.0, 900, 7 * DAY)]);
        assert_eq!(plan.windows[0].current(1000).used, 91.0);
        assert_eq!(plan.windows[0].runs_out(100), None);
    }
    #[test]
    fn says_it_once() {
        assert_eq!([turn(89.0, 91.0), turn(91.0, 95.0), turn(95.0, 89.0), turn(95.0, 0.0), turn(0.0, 10.0)], [Some(Turn::NearlyOut), None, None, Some(Turn::Fresh), None]);
    }
    #[test]
    fn reads_antigravity_sample() {
        let out = concat!(
            "Gemini Models\tWeekly Limit Remaining\t64%\t2027-01-03T05:50:20Z\n",
            "Gemini Models\tFive Hour Limit Remaining\t100%\t2026-12-28T20:53:08Z\n",
            "Claude and GPT models\tWeekly Limit Remaining\t0%\t2027-01-02T06:45:52Z\n",
            "Claude and GPT models\tFive Hour Limit Remaining\tdisabled\n",
        );
        let plans = antigravity(out, 12345);
        assert_eq!(plans.len(), 2);

        let r_gem_w = Date::new(2027, 1, 3).days() * DAY + 5 * 3600 + 50 * 60 + 20;
        let r_gem_5 = Date::new(2026, 12, 28).days() * DAY + 20 * 3600 + 53 * 60 + 8;
        let r_cla_w = Date::new(2027, 1, 2).days() * DAY + 6 * 3600 + 45 * 60 + 52;

        assert_eq!(
            plans[0],
            Plan {
                id: "antigravity-gemini".into(),
                name: "Antigravity Gemini".into(),
                maker: "Antigravity".into(),
                windows: vec![win(0.0, r_gem_5, 5 * 3600), win(36.0, r_gem_w, 7 * DAY)],
                seen: 12345,
                spare: 0,
            }
        );
        assert_eq!(
            plans[1],
            Plan { id: "antigravity-claude".into(), name: "Antigravity Claude".into(), maker: "Antigravity".into(), windows: vec![win(100.0, r_cla_w, 7 * DAY)], seen: 12345, spare: 0 }
        );
    }
    #[test]
    fn antigravity_skips_invalid_lines_and_handles_edge_cases() {
        assert!(antigravity("", 1).is_empty());
        assert!(antigravity("   \n\t\t\r\n", 1).is_empty());
        let out = concat!(
            "\tWeekly Limit Remaining\t50%\t2027-01-03T00:00:00Z\r\n",
            "   \tFive Hour Limit Remaining\t50%\t2027-01-03T00:00:00Z\r\n",
            "OnlyOneCol\r\n",
            "TwoCols\tWeekly Limit Remaining\r\n",
            "Ghost Models\tFive Hour Limit Remaining\tdisabled\r\n",
            "Ghost Models\tMonthly Limit Remaining\t50%\t2027-01-03T00:00:00Z\r\n",
            "BadPct Models\tWeekly Limit Remaining\t50\t2027-01-03T00:00:00Z\r\n",
            "BadPct Models\tWeekly Limit Remaining\t%\t2027-01-03T00:00:00Z\r\n",
            "BadPct Models\tWeekly Limit Remaining\tabc%\t2027-01-03T00:00:00Z\r\n",
            "Alpha Models\tWeekly Limit Remaining\t150%\tnot-a-date\r\n",
            "Beta Models\tFive Hour Limit Remaining\t25%\r\n",
            "Alpha Models\tFive Hour Limit Remaining\t0%\t1970-01-01T00:01:00Z\r\n",
        );
        let plans = antigravity(out, 99);
        assert_eq!(plans.len(), 2, "{plans:?}");
        assert_eq!((plans[0].id.as_str(), plans[0].name.as_str()), ("antigravity-alpha", "Antigravity Alpha"));
        assert_eq!(plans[0].windows, [win(100.0, 60, 5 * 3600), win(0.0, 0, 7 * DAY)]);
        assert_eq!((plans[1].id.as_str(), plans[1].name.as_str()), ("antigravity-beta", "Antigravity Beta"));
        assert_eq!(plans[1].windows, [win(75.0, 0, 5 * 3600)]);
    }
    #[test]
    fn antigravity_never_panics_and_keeps_invariants() {
        for weird in [
            "🔥\tWeekly Limit Remaining\t50%\t2027-01-01T00:00:00Z",
            "Tiếng Việt\tFive Hour Limit Remaining\t100%\tąęśćżźółnń",
            "\t\t\t\t\t",
            "A\tWeekly\t99999999999999999999999999%\t9999-99-99T99:99:99Z",
            "Łódź Models\tFive Hour Limit Remaining\t-10%\t",
        ] {
            let _ = antigravity(weird, 0);
        }
        let mut seed = 0x5eed_cafe_1234_5678u64;
        let mut next = || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            seed >> 32
        };
        let groups = ["Gemini Models", "Claude and GPT models", "OpenAI Codex", "", "   ", "Łódź Models"];
        let limits = ["Five Hour Limit Remaining", "Weekly Limit Remaining", "Monthly Limit Remaining", "Other"];
        let vals = ["0%", "37%", "100%", "140%", "disabled", "N/A", "50", "%", ""];
        let resets = ["2027-01-03T05:50:20Z", "1970-01-02T00:00:00Z", "bad", ""];
        for case in 0..80 {
            let mut out = String::from("Gemini Models\tWeekly Limit Remaining\t50%\t2027-01-03T05:50:20Z\n");
            let lines = (next() % 12) as usize;
            for _ in 0..lines {
                let g = groups[(next() as usize) % groups.len()];
                let l = limits[(next() as usize) % limits.len()];
                let v = vals[(next() as usize) % vals.len()];
                let r = resets[(next() as usize) % resets.len()];
                match next() % 5 {
                    0 => out.push_str(&format!("{g}\t{l}\t{v}\t{r}\n")),
                    1 => out.push_str(&format!("{g}\t{l}\t{v}\r\n")),
                    2 => out.push_str(&format!("{g}\t{l}\n")),
                    3 => out.push_str("garbage\n"),
                    _ => out.push_str(&format!("{g}\t{l}\t{v}\t{r}\textra\n")),
                }
            }
            let seen = 1000 + case as i64;
            let plans = antigravity(&out, seen);
            assert!(!plans.is_empty(), "seed case {case} had a valid Gemini line");
            for p in &plans {
                assert_eq!((p.maker.as_str(), p.spare, p.seen), ("Antigravity", 0, seen));
                assert!(p.id.starts_with("antigravity-") && p.id.len() > "antigravity-".len());
                assert_eq!(p.id, p.id.to_lowercase());
                assert!(p.name.starts_with("Antigravity ") && p.name.len() > "Antigravity ".len());
                assert!(!p.windows.is_empty());
                assert!(p.windows.windows(2).all(|w| w[0].length <= w[1].length), "{p:?}");
                for w in &p.windows {
                    assert!(w.label.is_empty());
                    assert!((0.0..=100.0).contains(&w.used), "{w:?}");
                    assert!(w.length == 5 * 3600 || w.length == 7 * DAY, "{w:?}");
                    assert!(w.resets_at >= 0, "{w:?}");
                }
            }
        }
    }
    #[test]
    fn antigravity_handles_non_finite_fractional_and_timezone_offsets() {
        let out = concat!(
            "  Gemini Models  \tWeekly Limit Remaining\t64.5%\t2027-01-03T12:50:20+07:00\n",
            "BadNan Models\tWeekly Limit Remaining\tNaN%\t2027-01-03T05:50:20Z\n",
            "BadInf Models\tWeekly Limit Remaining\tinf%\t2027-01-03T05:50:20Z\n",
            "BadNegInf Models\tFive Hour Limit Remaining\t-inf%\t2027-01-03T05:50:20Z\n",
        );
        let plans = antigravity(out, 42);
        assert_eq!(plans.len(), 1, "{plans:?}");
        let expected_reset = Date::new(2027, 1, 3).days() * DAY + 5 * 3600 + 50 * 60 + 20;
        assert_eq!(plans[0].id, "antigravity-gemini");
        assert_eq!(plans[0].windows, [win(35.5, expected_reset, 7 * DAY)]);
    }
    #[test]
    fn level_percentage_boundaries_and_reset() {
        for (resets_at, length, now) in [(0, 0, 500), (0, 10_000, 500), (10_000, 0, 5_000), (10_000, 10_000, 9_500)] {
            assert_eq!(win(0.0, resets_at, length).level(now), Level::Calm);
            assert_eq!(win(59.9, resets_at, length).level(now), Level::Calm);
            assert_eq!(win(60.0, resets_at, length).level(now), Level::Busy);
            assert_eq!(win(80.0, resets_at, length).level(now), Level::Busy);
            assert_eq!(win(80.1, resets_at, length).level(now), Level::High);
            assert_eq!(win(92.0, resets_at, length).level(now), Level::High);
            assert_eq!(win(92.1, resets_at, length).level(now), Level::Critical);
            assert_eq!(win(100.0, resets_at, length).level(now), Level::Critical);
            assert_eq!(win(125.0, resets_at, length).level(now), Level::Critical);
        }
        // Past reset: nothing is used, so even >100% becomes Calm.
        for used in [95.0, 100.0, 150.0] {
            assert_eq!(win(used, 10_000, 10_000).level(10_000), Level::Calm);
            assert_eq!(win(used, 10_000, 10_000).level(12_000), Level::Calm);
        }
    }
    #[test]
    fn level_pace_and_early_window_guard() {
        // First 5% of window (gone == length / 20 = 500) never counts as pace-critical.
        assert_eq!(win(50.0, 10_000, 10_000).level(500), Level::Calm);
        assert_eq!(win(75.0, 10_000, 10_000).level(500), Level::Busy);
        assert_eq!(win(95.0, 10_000, 10_000).level(500), Level::Critical);
        // Just past 5%: ahead of even pace is Critical, unless used <= 1%.
        assert_eq!(win(50.0, 10_000, 10_000).level(501), Level::Critical);
        assert_eq!(win(1.0, 10_000, 10_000).level(501), Level::Calm);
        // Mid-window: exact even pace is not ahead; slightly ahead is Critical.
        assert_eq!(win(50.0, 10_000, 10_000).level(5_000), Level::Calm);
        assert_eq!(win(51.0, 10_000, 10_000).level(5_000), Level::Critical);
    }
    #[test]
    fn level_critical_invariant_exhaustive() {
        let cases = [
            (10_000, 10_000, 0),
            (10_000, 10_000, 100),
            (10_000, 10_000, 500),
            (10_000, 10_000, 501),
            (10_000, 10_000, 2_000),
            (10_000, 10_000, 5_000),
            (10_000, 10_000, 8_000),
            (10_000, 10_000, 9_500),
            (10_000, 10_000, 9_999),
            (10_000, 10_000, 10_000),
            (10_000, 10_000, 12_000),
            (0, 10_000, 5_000),
            (10_000, 0, 5_000),
            (0, 0, 5_000),
        ];
        for (resets_at, length, now) in cases {
            for used in 0..=100 {
                let w = win(used as f32, resets_at, length);
                let cur = w.current(now);
                let lvl = w.level(now);
                let expected_critical = cur.used > 92.0 || w.runs_out(now).is_some();
                assert_eq!(lvl == Level::Critical, expected_critical, "used={used}, resets_at={resets_at}, length={length}, now={now}, lvl={lvl:?}");
                if !expected_critical {
                    let expected = if cur.used < 60.0 {
                        Level::Calm
                    } else if cur.used <= 80.0 {
                        Level::Busy
                    } else {
                        Level::High
                    };
                    assert_eq!(lvl, expected, "used={used}, resets_at={resets_at}, length={length}, now={now}");
                }
            }
        }
    }
    #[test]
    fn alarm_empty_and_acknowledge_lifecycle() {
        let mut alarm = Alarm::default();
        assert!(!alarm.ringing(&[], 100));
        alarm.acknowledge(&[], 100);
        assert!(!alarm.ringing(&[], 100));

        // Critical rings, then stays quiet after acknowledge on same or higher reading.
        let crit = win(96.0, 1_000, 1_000);
        assert!(alarm.ringing(&[("claude", crit.clone())], 950));
        alarm.acknowledge(&[("claude", crit.clone())], 950);
        assert!(!alarm.ringing(&[("claude", crit.clone())], 950));
        assert!(!alarm.ringing(&[("claude", win(99.0, 1_000, 1_000))], 960));

        // Past reset drops current used to 0 (< half of 96), forgetting the ack; next critical rings again.
        assert!(!alarm.ringing(&[("claude", crit)], 1_000));
        assert!(alarm.ringing(&[("claude", win(95.0, 2_000, 1_000))], 1_950));

        // Half-threshold check without reset: exactly half (48.0) keeps ack; below half (47.9) forgets it.
        let mut half_alarm = Alarm::default();
        let w96 = win(96.0, 0, 18_000);
        half_alarm.acknowledge(&[("codex", w96.clone())], 100);
        assert!(!half_alarm.ringing(&[("codex", win(48.0, 0, 18_000))], 110));
        assert!(!half_alarm.ringing(&[("codex", w96.clone())], 120));
        assert!(!half_alarm.ringing(&[("codex", win(47.9, 0, 18_000))], 130));
        assert!(half_alarm.ringing(&[("codex", w96)], 140));
    }
    #[test]
    fn alarm_keys_plans_labels_lengths_and_non_critical_ack() {
        let labeled = |label: &str, used: f32, length: i64| Window { label: label.into(), used, resets_at: 0, length };

        // Multiple plans with the same label and length are tracked separately.
        let mut alarm = Alarm::default();
        let a = ("plan_a", labeled("sonnet", 95.0, 18_000));
        let b = ("plan_b", labeled("sonnet", 95.0, 18_000));
        assert!(alarm.ringing(&[a.clone(), b.clone()], 100));
        alarm.acknowledge(std::slice::from_ref(&a), 100);
        assert!(!alarm.ringing(std::slice::from_ref(&a), 100));
        assert!(alarm.ringing(std::slice::from_ref(&b), 100));
        assert!(alarm.ringing(&[a.clone(), b.clone()], 100));

        // Same plan with different label or different length is a distinct key.
        let diff_label = ("plan_a", labeled("opus", 95.0, 18_000));
        let diff_length = ("plan_a", labeled("sonnet", 95.0, 7 * DAY));
        assert!(alarm.ringing(&[diff_label], 100));
        assert!(alarm.ringing(&[diff_length], 100));

        // Acknowledging a non-critical entry does not silence it when it later becomes critical.
        let mut non_crit = Alarm::default();
        non_crit.acknowledge(&[("plan_c", labeled("", 85.0, 18_000))], 100);
        assert!(non_crit.ringing(&[("plan_c", labeled("", 95.0, 18_000))], 110));
    }
    #[test]
    fn claude_token_reads_valid_credentials_and_checks_expiry() {
        let json = r#"{"claudeAiOauth":{"accessToken":"sk-ant-oat01-AbC_123.xyz-+/=","refreshToken":"ref","expiresAt":1798583966160,"scopes":["user:profile"]}}"#;
        assert_eq!(claude_token(json, 1_798_583_965), Some("sk-ant-oat01-AbC_123.xyz-+/=".to_string()));
        assert_eq!(claude_token(json, 0), Some("sk-ant-oat01-AbC_123.xyz-+/=".to_string()));
        // Boundary: expiresAt / 1000 must be strictly greater than now.
        assert_eq!(claude_token(json, 1_798_583_966), None);
        assert_eq!(claude_token(json, 1_798_583_967), None);

        let exact = r#"{"claudeAiOauth":{"accessToken":"tok","expiresAt":1000999}}"#;
        assert_eq!(claude_token(exact, 999), Some("tok".to_string()));
        assert_eq!(claude_token(exact, 1000), None);

        for expired in [r#"{"claudeAiOauth":{"accessToken":"tok","expiresAt":0}}"#, r#"{"claudeAiOauth":{"accessToken":"tok","expiresAt":-5000}}"#] {
            assert_eq!(claude_token(expired, 0), None, "{expired}");
        }
    }
    #[test]
    fn claude_token_rejects_header_injection_and_malformed_inputs() {
        // Empty, whitespace, quotes, backslash, control chars, and non-ASCII must be rejected.
        for bad_tok in ["", " ", "a b", "a\tb", "a\nb", "a\rb", "tok\r\nX-Injected: 1", "a\"b", "a\\b", "a\u{0000}b", "a\u{001f}b", "a\u{007f}b", "tokén", "tok😀en"] {
            let json = serde_json::json!({
                "claudeAiOauth": { "accessToken": bad_tok, "expiresAt": 2_000_000_000_000i64 }
            })
            .to_string();
            assert_eq!(claude_token(&json, 1_000_000_000), None, "token={bad_tok:?}");
        }

        for bad_json in [
            "",
            "{",
            "nope",
            "[]",
            "null",
            "{}",
            r#"{"claudeAiOauth":null}"#,
            r#"{"claudeAiOauth":[]}"#,
            r#"{"claudeAiOauth":"abc"}"#,
            r#"{"claudeAiOauth":{"expiresAt":2000000000000}}"#,
            r#"{"claudeAiOauth":{"accessToken":null,"expiresAt":2000000000000}}"#,
            r#"{"claudeAiOauth":{"accessToken":12345,"expiresAt":2000000000000}}"#,
            r#"{"claudeAiOauth":{"accessToken":"abc"}}"#,
            r#"{"claudeAiOauth":{"accessToken":"abc","expiresAt":null}}"#,
            r#"{"claudeAiOauth":{"accessToken":"abc","expiresAt":"2000000000000"}}"#,
            r#"{"claudeAiOauth":{"accessToken":"abc","expiresAt":true}}"#,
            r#"{"claudeAiOauth":{"accessToken":"abc","expiresAt":{}}}"#,
        ] {
            assert_eq!(claude_token(bad_json, 1_000), None, "{bad_json}");
        }
    }
    #[test]
    fn claude_token_never_panics_on_truncated_extreme_or_unicode_inputs() {
        let sample = r#"{"claudeAiOauth":{"accessToken":"sk-ant-oat01-valid","expiresAt":1798583966160}}"#;
        for (idx, _) in sample.char_indices() {
            let _ = claude_token(&sample[..idx], 1_000);
        }
        for weird in [
            r#"{"claudeAiOauth":{"accessToken":"abc","expiresAt":99999999999999999999999999999}}"#,
            r#"{"claudeAiOauth":{"accessToken":"abc","expiresAt":-99999999999999999999999999999}}"#,
            r#"{"claudeAiOauth":{"accessToken":"abc","expiresAt":1e308}}"#,
            r#"{"claudeAiOauth":{"accessToken":"abc","expiresAt":-1e308}}"#,
            "🔥 Tiếng Việt ąęśćżźółnń",
        ] {
            for now in [i64::MIN, -1, 0, 1_700_000_000, i64::MAX] {
                let _ = claude_token(weird, now);
            }
        }
    }
    #[test]
    fn claude_api_reads_sample_and_clamps_utilization() {
        let sample = r#"{"five_hour":{"utilization":14.0,"resets_at":"2026-12-29T21:40:00+00:00"},"seven_day":{"utilization":79.0,"resets_at":null},"seven_day_opus":null,"limits":[{"id":"x"}],"extra_usage":{"is_enabled":false}}"#;
        let expected_5h_reset = Date::new(2026, 12, 29).days() * DAY + 21 * 3600 + 40 * 60;
        let plan = claude_api(sample, 1_798_500_000).unwrap();
        assert_eq!(
            plan,
            Plan { id: "claude".into(), name: "Claude".into(), maker: "Claude".into(), windows: vec![win(14.0, expected_5h_reset, 5 * 3600), win(79.0, 0, 7 * DAY)], seen: 1_798_500_000, spare: 0 }
        );

        // Timezone offsets and fractional seconds produce the same Unix timestamp.
        for iso in ["2026-12-29T21:40:00Z", "2026-12-29T21:40:00.500Z", "2026-12-30T04:40:00+07:00", "2026-12-29T16:40:00-05:00"] {
            let json = format!(r#"{{"five_hour":{{"utilization":25.5,"resets_at":"{iso}"}}}}"#);
            let p = claude_api(&json, 10).unwrap();
            assert_eq!(p.windows, [win(25.5, expected_5h_reset, 5 * 3600), win(0.0, 0, 7 * DAY)], "{iso}");
        }

        // Clamping to 0..=100 and invalid/missing resets_at -> 0.
        let clamped = r#"{"five_hour":{"utilization":-12.5,"resets_at":"not-a-date"},"seven_day":{"utilization":145.5}}"#;
        let p = claude_api(clamped, 20).unwrap();
        assert_eq!(p.windows, [win(0.0, 0, 5 * 3600), win(100.0, 0, 7 * DAY)]);
    }
    #[test]
    fn claude_api_handles_missing_null_invalid_windows_and_errors() {
        // Missing or null window becomes 0 when the other window is readable.
        let only_5h = claude_api(r#"{"five_hour":{"utilization":33.0,"resets_at":"1970-01-01T01:00:00Z"}}"#, 1).unwrap();
        assert_eq!(only_5h.windows, [win(33.0, 3600, 5 * 3600), win(0.0, 0, 7 * DAY)]);

        let null_5h = claude_api(r#"{"five_hour":null,"seven_day":{"utilization":60.0,"resets_at":"1970-01-02T00:00:00+00:00"}}"#, 2).unwrap();
        assert_eq!(null_5h.windows, [win(0.0, 0, 5 * 3600), win(60.0, DAY, 7 * DAY)]);

        // Present window with non-numeric or missing utilization is dropped (not filled with 0).
        for bad_5h in [
            r#"{"five_hour":{},"seven_day":{"utilization":50.0,"resets_at":null}}"#,
            r#"{"five_hour":{"utilization":null,"resets_at":null},"seven_day":{"utilization":50.0,"resets_at":null}}"#,
            r#"{"five_hour":{"utilization":"abc","resets_at":null},"seven_day":{"utilization":50.0,"resets_at":null}}"#,
            r#"{"five_hour":{"utilization":true,"resets_at":null},"seven_day":{"utilization":50.0,"resets_at":null}}"#,
            r#"{"five_hour":[],"seven_day":{"utilization":50.0,"resets_at":null}}"#,
        ] {
            let p = claude_api(bad_5h, 3).unwrap();
            assert_eq!(p.windows, [win(50.0, 0, 7 * DAY)], "{bad_5h}");
        }

        let bad_7d = claude_api(r#"{"five_hour":{"utilization":20.0,"resets_at":null},"seven_day":{"utilization":{}}}"#, 4).unwrap();
        assert_eq!(bad_7d.windows, [win(20.0, 0, 5 * 3600)]);

        // Errors, HTML, malformed JSON, and unreadable windows -> None.
        for none_case in [
            "",
            "{",
            "[]",
            "null",
            "{}",
            "<html><body>502 Bad Gateway</body></html>",
            "<!DOCTYPE html><html><title>Cloudflare</title></html>",
            r#"{"error":{"type":"authentication_error","message":"OAuth token expired"}}"#,
            r#"{"type":"error","error":{"type":"rate_limit_error"}}"#,
            r#"{"five_hour":null,"seven_day":null}"#,
            r#"{"five_hour":{},"seven_day":{"utilization":"nan"}}"#,
            r#"{"seven_day_opus":{"utilization":40.0,"resets_at":null}}"#,
        ] {
            assert_eq!(claude_api(none_case, 5), None, "{none_case}");
        }
    }
    #[test]
    fn claude_api_property_and_no_panic() {
        #[derive(Clone, Copy)]
        enum Spec {
            Missing,
            Null,
            Invalid,
            Valid(f32, Option<&'static str>, i64),
        }
        let specs = [
            Spec::Missing,
            Spec::Null,
            Spec::Invalid,
            Spec::Valid(-5.0, None, 0),
            Spec::Valid(0.0, Some("1970-01-01T00:01:00Z"), 60),
            Spec::Valid(42.5, Some("2026-12-29T21:40:00+00:00"), Date::new(2026, 12, 29).days() * DAY + 21 * 3600 + 40 * 60),
            Spec::Valid(125.0, Some("bad-date"), 0),
        ];
        let mut seen = 500;
        for &fh in &specs {
            for &sd in &specs {
                seen += 1;
                let mut entries = Vec::new();
                for (name, spec) in [("five_hour", fh), ("seven_day", sd)] {
                    match spec {
                        Spec::Missing => {}
                        Spec::Null => entries.push(format!(r#""{name}":null"#)),
                        Spec::Invalid => entries.push(format!(r#""{name}":{{"utilization":"bad","resets_at":null}}"#)),
                        Spec::Valid(u, None, _) => entries.push(format!(r#""{name}":{{"utilization":{u},"resets_at":null}}"#)),
                        Spec::Valid(u, Some(r), _) => entries.push(format!(r#""{name}":{{"utilization":{u},"resets_at":"{r}"}}"#)),
                    }
                }
                let json = format!("{{{}}}", entries.join(","));
                let got = claude_api(&json, seen);
                let is_valid = |s| matches!(s, Spec::Valid(..));
                if !is_valid(fh) && !is_valid(sd) {
                    assert_eq!(got, None, "{json}");
                    continue;
                }
                let plan = got.unwrap_or_else(|| panic!("expected Some for {json}"));
                assert_eq!((plan.id.as_str(), plan.name.as_str(), plan.maker.as_str(), plan.seen, plan.spare), ("claude", "Claude", "Claude", seen, 0));
                let mut expected = Vec::new();
                for (spec, len) in [(fh, 5 * 3600), (sd, 7 * DAY)] {
                    match spec {
                        Spec::Valid(u, _, ts) => expected.push(win(u.clamp(0.0, 100.0), ts, len)),
                        Spec::Missing | Spec::Null => expected.push(win(0.0, 0, len)),
                        Spec::Invalid => {}
                    }
                }
                assert_eq!(plan.windows, expected, "{json}");
            }
        }

        // Truncation, extreme numbers, and Unicode never panic and always preserve invariants.
        let sample = r#"{"five_hour":{"utilization":14.0,"resets_at":"2026-12-29T21:40:00+00:00"},"seven_day":{"utilization":79.0,"resets_at":null}}"#;
        for (idx, _) in sample.char_indices() {
            let _ = claude_api(&sample[..idx], 100);
        }
        for weird in [
            r#"{"five_hour":{"utilization":1e308,"resets_at":"9999-99-99T99:99:99+99:99"}}"#,
            r#"{"five_hour":{"utilization":-1e308,"resets_at":"-0001-01-01T00:00:00Z"}}"#,
            r#"{"five_hour":{"utilization":9999999999999999999999999999,"resets_at":99999999999999999999999}}"#,
            r#"{"five_hour":{"utilization":-999999.5,"resets_at":-1}}"#,
            r#"{"five_hour":{"utilization":50,"resets_at":"🔥ąęśćżźółnń"}}"#,
            "🔥 Tiếng Việt ąęśćżźółnń \u{0000}",
        ] {
            if let Some(p) = claude_api(weird, 100) {
                assert_eq!((p.id.as_str(), p.name.as_str(), p.maker.as_str(), p.spare), ("claude", "Claude", "Claude", 0));
                for w in &p.windows {
                    assert!(w.label.is_empty());
                    assert!((0.0..=100.0).contains(&w.used), "{w:?}");
                    assert!(w.resets_at >= 0, "{w:?}");
                }
            }
        }
    }
    #[test]
    fn merge_newer_claude_api_wins_over_older_statusline() {
        let old = || claude(r#"{"rate_limits":{"five_hour":{"used_percentage":10,"resets_at":5000},"seven_day":{"used_percentage":70,"resets_at":200000}}}"#, 1000).unwrap();
        let api_null_7d_reset = || claude_api(r#"{"five_hour":{"utilization":14.0,"resets_at":"1970-01-01T02:00:00+00:00"},"seven_day":{"utilization":79.0,"resets_at":null}}"#, 1200).unwrap();
        for all in [vec![old(), api_null_7d_reset()], vec![api_null_7d_reset(), old()]] {
            let m = merge(all);
            assert_eq!(m.len(), 1);
            assert_eq!(m[0].seen, 1200);
            assert_eq!(m[0].windows, [win(14.0, 7200, 5 * 3600), win(79.0, 200_000, 7 * DAY)]);
        }

        let api_full = || claude_api(r#"{"five_hour":{"utilization":22.0,"resets_at":"1970-01-01T03:00:00Z"},"seven_day":{"utilization":81.0,"resets_at":"1970-01-04T00:00:00Z"}}"#, 1500).unwrap();
        for all in [vec![old(), api_full()], vec![api_full(), old()]] {
            let m = merge(all);
            assert_eq!(m.len(), 1);
            assert_eq!(m[0].seen, 1500);
            assert_eq!(m[0].windows, [win(22.0, 10_800, 5 * 3600), win(81.0, 3 * DAY, 7 * DAY)]);
        }
    }
}
