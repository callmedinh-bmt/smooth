//! How many tokens the AI tools used, counted from what they write down on this PC.
use crate::date::{Date, DAY};
use serde_json::Value;
use std::collections::HashMap;

/// The stretches of time that are shown, in local days, today included.
pub const SPANS: [i64; 4] = [1, 7, 30, i64::MAX];

/// Tokens by local day number.
pub type Days = std::collections::BTreeMap<i64, Tokens>;
/// The days of each tool, in the order of `Spent`. Kept on disk, because the tools delete old transcripts.
pub type Ledger = [Days; 3];

/// Readings added up by day. Of readings with the same key only the largest counts.
pub fn by_day<'a>(uses: impl IntoIterator<Item = &'a Use>, day_of: impl Fn(i64) -> i64) -> Days {
    let mut best: HashMap<&str, (i64, Tokens)> = HashMap::new();
    for u in uses {
        best.entry(u.key.as_str())
            .and_modify(|e| {
                if u.tokens.total() > e.1.total() {
                    *e = (u.at, u.tokens);
                }
            })
            .or_insert((u.at, u.tokens));
    }
    let mut days = Days::new();
    for (at, tokens) in best.into_values() {
        days.entry(day_of(at)).or_default().add(tokens);
    }
    days
}

/// Takes over what was counted now, day by day, unless the day already has more: its files may be gone since.
pub fn keep(stored: &mut Days, fresh: &Days) {
    for (&day, &tokens) in fresh {
        stored
            .entry(day)
            .and_modify(|cur| {
                if tokens.total() > cur.total() {
                    *cur = tokens;
                }
            })
            .or_insert(tokens);
    }
}

/// Adds up each of `SPANS`, days after `today` left out.
pub fn spans(days: &Days, today: i64) -> [Tokens; 4] {
    let mut out = [Tokens::default(); 4];
    for (&day, &tokens) in days {
        let Some(age) = today.checked_sub(day) else { continue };
        if age < 0 {
            continue;
        }
        for (i, &span) in SPANS.iter().enumerate() {
            if age < span {
                out[i].add(tokens);
            }
        }
    }
    out
}

/// The ledger as a file.
pub fn ledger_text(ledger: &Ledger) -> String {
    let rows = ledger.each_ref().map(|d| d.iter().map(|(&day, t)| (day, t.input, t.output, t.cached)).collect::<Vec<_>>());
    serde_json::to_string(&rows).unwrap_or_default()
}

/// The ledger read back; what cannot be understood is left out.
pub fn ledger(text: &str) -> Ledger {
    let mut out = Ledger::default();
    let Ok(Value::Array(tools)) = serde_json::from_str::<Value>(text) else { return out };
    if tools.len() != out.len() {
        return out;
    }
    for (dst, tool) in out.iter_mut().zip(tools) {
        let Value::Array(rows) = tool else { continue };
        for row in rows {
            if let Value::Array(r) = row {
                if let [day, input, output, cached] = r.as_slice() {
                    if let (Some(day), Some(input), Some(output), Some(cached)) = (day.as_i64(), input.as_u64(), output.as_u64(), cached.as_u64()) {
                        dst.insert(day, Tokens { input, output, cached });
                    }
                }
            }
        }
    }
    out
}

/// `input` is what was newly read (written to the cache included), `cached` what came from the cache.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    pub cached: u64,
}

impl Tokens {
    /// All three, never overflowing.
    pub fn total(&self) -> u64 {
        self.input.saturating_add(self.output).saturating_add(self.cached)
    }
    /// Adds another reading, never overflowing.
    pub fn add(&mut self, other: Tokens) {
        self.input = self.input.saturating_add(other.input);
        self.output = self.output.saturating_add(other.output);
        self.cached = self.cached.saturating_add(other.cached);
    }
}

/// One answer of a model. Readings with the same `key` are the same answer written down twice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Use {
    pub key: String,
    /// Unix seconds.
    pub at: i64,
    pub tokens: Tokens,
}

/// What each tool used in each of `SPANS`: Claude, Codex, Antigravity. `None` when the tool is not
/// counted, because it is not on this PC or was turned off.
pub type Spent = [Option<[Tokens; 4]>; 3];

/// ISO 8601 timestamp (`2026-12-26T17:50:51.000Z` or `+02:00`) to Unix seconds.
fn parse_time(s: &str) -> Option<i64> {
    let day = Date::parse(s.get(..10)?)?;
    let part = |r: std::ops::Range<usize>| s.get(r).and_then(|x| x.parse::<i64>().ok());
    let mut t = day.days() * DAY;
    if s.len() > 10 {
        t += part(11..13)? * 3600 + part(14..16)? * 60 + part(17..19).unwrap_or(0);
    }
    let zone = s.len().checked_sub(6).and_then(|i| s.get(i..)).filter(|z| s.len() > 19 && z.starts_with(['+', '-']) && z.as_bytes()[3] == b':');
    if let Some(z) = zone {
        let away = z.get(1..3)?.parse::<i64>().ok()? * 3600 + z.get(4..6)?.parse::<i64>().ok()? * 60;
        t -= if z.starts_with('-') { -away } else { away };
    }
    Some(t)
}

/// One line of a Claude Code transcript.
pub fn claude(line: &str) -> Option<Use> {
    if !line.contains("\"usage\"") {
        return None;
    }
    let v: Value = serde_json::from_str(line).ok()?;
    if v.get("type")?.as_str()? != "assistant" {
        return None;
    }
    let at = parse_time(v.get("timestamp")?.as_str()?)?;
    let msg = v.get("message")?;
    let id = msg.get("id")?.as_str().filter(|s| !s.is_empty())?;
    let usage = msg.get("usage")?.as_object()?;
    let u = |k: &str| usage.get(k).and_then(Value::as_u64).unwrap_or(0);
    let input = u("input_tokens").saturating_add(u("cache_creation_input_tokens"));
    let output = u("output_tokens");
    let cached = u("cache_read_input_tokens");
    let req = v.get("requestId").and_then(Value::as_str).unwrap_or("");
    // Null separator avoids key collisions between different (message.id, requestId) pairs.
    Some(Use { key: format!("{id}\0{req}"), at, tokens: Tokens { input, output, cached } })
}

/// One line of a Codex session. The key is the running total of the session, so the caller has to
/// tell sessions apart.
pub fn codex(line: &str) -> Option<Use> {
    if !line.contains("token_count") {
        return None;
    }
    let v: Value = serde_json::from_str(line).ok()?;
    if v.get("type")?.as_str()? != "event_msg" {
        return None;
    }
    let payload = v.get("payload")?;
    if payload.get("type")?.as_str()? != "token_count" {
        return None;
    }
    let info = payload.get("info")?.as_object()?;
    let total = info.get("total_token_usage")?.get("total_tokens")?.as_u64()?;
    let last = info.get("last_token_usage")?.as_object()?;
    let u = |k: &str| last.get(k).and_then(Value::as_u64).unwrap_or(0);
    let cached = u("cached_input_tokens");
    // Codex's input_tokens includes cached_input_tokens; separate them to match Tokens' contract.
    let input = u("input_tokens").saturating_sub(cached);
    let output = u("output_tokens");
    let at = parse_time(v.get("timestamp")?.as_str()?)?;
    Some(Use { key: total.to_string(), at, tokens: Tokens { input, output, cached } })
}

fn read_varint(data: &[u8], pos: &mut usize) -> Option<u64> {
    let mut val = 0u64;
    let mut shift = 0u32;
    loop {
        let &b = data.get(*pos)?;
        *pos += 1;
        if shift >= 64 {
            return None;
        }
        val |= ((b & 0x7f) as u64) << shift;
        if b & 0x80 == 0 {
            return Some(val);
        }
        shift += 7;
    }
}

fn next_field(data: &[u8], pos: &mut usize) -> Option<(u64, u64)> {
    let tag = read_varint(data, pos)?;
    Some((tag >> 3, tag & 7))
}

fn read_bytes<'a>(data: &'a [u8], pos: &mut usize) -> Option<&'a [u8]> {
    let len = usize::try_from(read_varint(data, pos)?).ok()?;
    let end = pos.checked_add(len)?;
    let slice = data.get(*pos..end)?;
    *pos = end;
    Some(slice)
}

fn skip_field(data: &[u8], pos: &mut usize, wire: u64) -> Option<()> {
    match wire {
        0 => {
            read_varint(data, pos)?;
            Some(())
        }
        1 => {
            *pos = pos.checked_add(8)?;
            (*pos <= data.len()).then_some(())
        }
        2 => {
            read_bytes(data, pos)?;
            Some(())
        }
        5 => {
            *pos = pos.checked_add(4)?;
            (*pos <= data.len()).then_some(())
        }
        _ => None,
    }
}

fn parse_usage_pb(data: &[u8]) -> Option<Tokens> {
    let mut pos = 0;
    let (mut input, mut output, mut cache_write, mut cached) = (0u64, 0u64, 0u64, 0u64);
    while pos < data.len() {
        let (field, wire) = next_field(data, &mut pos)?;
        if wire == 0 && matches!(field, 2..=5) {
            let v = read_varint(data, &mut pos)?;
            match field {
                2 => input = v,
                3 => output = v,
                4 => cache_write = v,
                5 => cached = v,
                _ => {}
            }
        } else {
            skip_field(data, &mut pos, wire)?;
        }
    }
    Some(Tokens { input: input.saturating_add(cache_write), output, cached })
}

/// A row of `gen_metadata` of an Antigravity conversation (protobuf): the tokens, and the first step
/// it belongs to, which tells the time.
pub fn antigravity(data: &[u8]) -> Option<(Tokens, Option<u64>)> {
    let mut pos = 0;
    let mut tokens: Option<Tokens> = None;
    let mut step: Option<u64> = None;
    while pos < data.len() {
        let (field, wire) = next_field(data, &mut pos)?;
        match (field, wire) {
            (1, 2) => {
                let inner = read_bytes(data, &mut pos)?;
                let mut ipos = 0;
                while ipos < inner.len() {
                    let (ifield, iwire) = next_field(inner, &mut ipos)?;
                    if ifield == 4 && iwire == 2 {
                        tokens = Some(parse_usage_pb(read_bytes(inner, &mut ipos)?)?);
                    } else {
                        skip_field(inner, &mut ipos, iwire)?;
                    }
                }
            }
            (2, 2) => {
                let packed = read_bytes(data, &mut pos)?;
                if step.is_none() && !packed.is_empty() {
                    let mut ppos = 0;
                    step = Some(read_varint(packed, &mut ppos)?);
                }
            }
            _ => skip_field(data, &mut pos, wire)?,
        }
    }
    Some((tokens?, step))
}

/// When a step of an Antigravity conversation happened, from the start of its `metadata`, which may be cut off.
pub fn step_time(metadata: &[u8]) -> Option<i64> {
    let mut pos = 0;
    while pos < metadata.len() {
        let (field, wire) = next_field(metadata, &mut pos)?;
        if field == 1 && wire == 2 {
            let inner = read_bytes(metadata, &mut pos)?;
            let mut ipos = 0;
            while ipos < inner.len() {
                let (ifield, iwire) = next_field(inner, &mut ipos)?;
                if ifield == 1 && iwire == 0 {
                    return Some(read_varint(inner, &mut ipos)? as i64);
                }
                skip_field(inner, &mut ipos, iwire)?;
            }
            return None;
        }
        skip_field(metadata, &mut pos, wire)?;
    }
    None
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// What SQLite's `hex()` gives, back to bytes.
pub fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for &[a, b] in bytes.as_chunks::<2>().0 {
        let hi = hex_nibble(a)?;
        let lo = hex_nibble(b)?;
        out.push((hi << 4) | lo);
    }
    Some(out)
}

/// Adds up each of `SPANS`. `today` is the number of the local day, `day_of` gives it for a moment.
/// Of readings with the same key only the largest counts.
pub fn sum<'a>(uses: impl IntoIterator<Item = &'a Use>, today: i64, day_of: impl Fn(i64) -> i64) -> [Tokens; 4] {
    spans(&by_day(uses, day_of), today)
}

/// A count in little room: `999`, `1.2k`, `35k`, `1.2M`, `3.4B`.
pub fn compact(n: u64, decimal_comma: bool) -> String {
    if n < 1_000 {
        return n.to_string();
    }
    let sep = if decimal_comma { ',' } else { '.' };
    let units = [(1_000u64, 'k'), (1_000_000, 'M'), (1_000_000_000, 'B')];
    for (i, &(div, suffix)) in units.iter().enumerate() {
        let is_last = i + 1 == units.len();
        if n < div * 10 {
            let tenths = (n as u128 + (div / 20) as u128) / (div / 10) as u128;
            if tenths >= 100 {
                // e.g. 9,950 rounds to 10k instead of 10.0k.
                return format!("{}{suffix}", tenths / 10);
            }
            let (whole, frac) = (tenths / 10, tenths % 10);
            return if frac == 0 { format!("{whole}{suffix}") } else { format!("{whole}{sep}{frac}{suffix}") };
        }
        let rounded = (n as u128 + (div / 2) as u128) / div as u128;
        if is_last || rounded < 1_000 {
            return format!("{rounded}{suffix}");
        }
    }
    unreachable!()
}
