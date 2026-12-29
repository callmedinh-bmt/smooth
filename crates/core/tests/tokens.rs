use smooth_core::date::{Date, DAY};
use smooth_core::tokens::{antigravity, by_day, claude, codex, compact, keep, ledger, ledger_text, spans, step_time, sum, unhex, Days, Ledger, Tokens, Use, SPANS};

fn ts(y: i32, m: u8, d: u8, h: i64, min: i64, s: i64) -> i64 {
    Date::new(y, m, d).days() * DAY + h * 3600 + min * 60 + s
}

fn tok(input: u64, output: u64, cached: u64) -> Tokens {
    Tokens { input, output, cached }
}

// --- Protobuf encoding helpers for tests ---

fn pb_varint(mut v: u64) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let byte = (v & 0x7f) as u8;
        v >>= 7;
        if v != 0 {
            out.push(byte | 0x80);
        } else {
            out.push(byte);
            break;
        }
    }
    out
}

fn pb_tag(field: u32, wire_type: u8) -> Vec<u8> {
    pb_varint(((field as u64) << 3) | (wire_type as u64))
}

fn pb_field_varint(field: u32, val: u64) -> Vec<u8> {
    let mut out = pb_tag(field, 0);
    out.extend(pb_varint(val));
    out
}

fn pb_field_fixed64(field: u32, val: u64) -> Vec<u8> {
    let mut out = pb_tag(field, 1);
    out.extend_from_slice(&val.to_le_bytes());
    out
}

fn pb_field_bytes(field: u32, data: &[u8]) -> Vec<u8> {
    let mut out = pb_tag(field, 2);
    out.extend(pb_varint(data.len() as u64));
    out.extend_from_slice(data);
    out
}

fn pb_field_fixed32(field: u32, val: u32) -> Vec<u8> {
    let mut out = pb_tag(field, 5);
    out.extend_from_slice(&val.to_le_bytes());
    out
}

fn pb_field_packed_varints(field: u32, vals: &[u64]) -> Vec<u8> {
    let mut payload = Vec::new();
    for &v in vals {
        payload.extend(pb_varint(v));
    }
    pb_field_bytes(field, &payload)
}

// --- Deterministic PRNG for property tests (no external crate) ---

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed)
    }
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        self.0
    }
    fn next_u32(&mut self) -> u32 {
        (self.next_u64() >> 32) as u32
    }
    fn range(&mut self, upper: usize) -> usize {
        (self.next_u32() as usize) % upper
    }
}

#[test]
fn tokens_total_and_add_basic_and_saturating() {
    assert_eq!(Tokens::default().total(), 0);
    assert_eq!(tok(10, 20, 30).total(), 60);
    assert_eq!(tok(u64::MAX, 1, 0).total(), u64::MAX);
    assert_eq!(tok(u64::MAX / 2 + 1, u64::MAX / 2 + 1, 5).total(), u64::MAX);

    let mut a = tok(10, 20, 30);
    a.add(tok(5, 15, 25));
    assert_eq!(a, tok(15, 35, 55));

    let mut b = tok(u64::MAX - 2, u64::MAX, 100);
    b.add(tok(10, 1, u64::MAX));
    assert_eq!(b, tok(u64::MAX, u64::MAX, u64::MAX));
}

#[test]
fn claude_parses_valid_lines_and_dedup_keys() {
    let l1 = r#"{"type":"assistant","timestamp":"2026-12-29T06:47:53.620Z","requestId":"req_01","message":{"id":"msg_01","content":"Xin chào 🚀","usage":{"input_tokens":120,"cache_creation_input_tokens":80,"output_tokens":45,"cache_read_input_tokens":300}}}"#;
    let u1 = claude(l1).expect("valid assistant line");
    assert_eq!(u1.at, ts(2026, 12, 29, 6, 47, 53));
    assert_eq!(u1.tokens, tok(200, 45, 300));
    assert!(!u1.key.is_empty());

    // Same message.id and requestId => same key (even if usage grows in a later streaming chunk).
    let l1_dup = r#"{"type":"assistant","timestamp":"2026-12-29T06:47:54Z","requestId":"req_01","message":{"id":"msg_01","usage":{"input_tokens":120,"cache_creation_input_tokens":80,"output_tokens":90,"cache_read_input_tokens":300}}}"#;
    let u1_dup = claude(l1_dup).expect("valid duplicate line");
    assert_eq!(u1_dup.key, u1.key);
    assert_eq!(u1_dup.at, ts(2026, 12, 29, 6, 47, 54));
    assert_eq!(u1_dup.tokens, tok(200, 90, 300));

    // Different requestId or different message.id => different key.
    let l2 = r#"{"type":"assistant","timestamp":"2026-12-29T06:47:53Z","requestId":"req_02","message":{"id":"msg_01","usage":{"output_tokens":10}}}"#;
    let l3 = r#"{"type":"assistant","timestamp":"2026-12-29T06:47:53Z","requestId":"req_01","message":{"id":"msg_02","usage":{}}}"#;
    let u2 = claude(l2).expect("missing optional usage fields default to 0");
    let u3 = claude(l3).expect("empty usage object defaults to all 0");
    assert_ne!(u2.key, u1.key);
    assert_ne!(u3.key, u1.key);
    assert_ne!(u2.key, u3.key);
    assert_eq!(u2.tokens, tok(0, 10, 0));
    assert_eq!(u3.tokens, tok(0, 0, 0));

    // Large counts saturate instead of overflowing.
    let huge = format!(
        r#"{{"type":"assistant","timestamp":"2026-12-29T00:00:00Z","requestId":"r","message":{{"id":"m","usage":{{"input_tokens":{},"cache_creation_input_tokens":100,"output_tokens":1}}}}}}"#,
        u64::MAX
    );
    let u_huge = claude(&huge).expect("huge usage saturates");
    assert_eq!(u_huge.tokens, tok(u64::MAX, 1, 0));
}

#[test]
fn claude_rejects_invalid_and_non_assistant_lines() {
    let cases = [
        "",
        "   ",
        "not json",
        "{",
        "[]",
        "null",
        "Tiếng Việt 🔥",
        // Wrong type
        r#"{"type":"user","timestamp":"2026-12-29T06:47:53Z","requestId":"r","message":{"id":"m","usage":{"input_tokens":1}}}"#,
        r#"{"type":"system","timestamp":"2026-12-29T06:47:53Z","requestId":"r","message":{"id":"m","usage":{"input_tokens":1}}}"#,
        r#"{"timestamp":"2026-12-29T06:47:53Z","requestId":"r","message":{"id":"m","usage":{"input_tokens":1}}}"#,
        // Missing or bad usage
        r#"{"type":"assistant","timestamp":"2026-12-29T06:47:53Z","requestId":"r","message":{"id":"m"}}"#,
        r#"{"type":"assistant","timestamp":"2026-12-29T06:47:53Z","requestId":"r","message":{"id":"m","usage":null}}"#,
        r#"{"type":"assistant","timestamp":"2026-12-29T06:47:53Z","requestId":"r","message":{"id":"m","usage":123}}"#,
        // Missing or bad timestamp
        r#"{"type":"assistant","requestId":"r","message":{"id":"m","usage":{"input_tokens":1}}}"#,
        r#"{"type":"assistant","timestamp":"not-a-date","requestId":"r","message":{"id":"m","usage":{"input_tokens":1}}}"#,
        r#"{"type":"assistant","timestamp":"","requestId":"r","message":{"id":"m","usage":{"input_tokens":1}}}"#,
        // Missing or bad message.id
        r#"{"type":"assistant","timestamp":"2026-12-29T06:47:53Z","requestId":"r","message":{"usage":{"input_tokens":1}}}"#,
        r#"{"type":"assistant","timestamp":"2026-12-29T06:47:53Z","requestId":"r","message":{"id":"","usage":{"input_tokens":1}}}"#,
        r#"{"type":"assistant","timestamp":"2026-12-29T06:47:53Z","requestId":"r","message":{"id":42,"usage":{"input_tokens":1}}}"#,
    ];
    for line in cases {
        assert_eq!(claude(line), None, "expected None for: {line}");
    }
}

#[test]
fn codex_parses_valid_lines_and_edges() {
    let line = r#"{"timestamp":"2026-12-29T06:47:53.620Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"total_tokens":123456,"input_tokens":99999},"last_token_usage":{"input_tokens":1000,"cached_input_tokens":350,"output_tokens":220,"reasoning_output_tokens":80}}}}"#;
    let u = codex(line).expect("valid codex token_count");
    assert_eq!(u.key, "123456");
    assert_eq!(u.at, ts(2026, 12, 29, 6, 47, 53));
    // input = input_tokens - cached_input_tokens; output already includes reasoning.
    assert_eq!(u.tokens, tok(650, 220, 350));

    // cached_input_tokens > input_tokens must clamp input to 0 (no underflow).
    let clamped = r#"{"timestamp":"2026-12-29T00:00:00Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"total_tokens":77},"last_token_usage":{"input_tokens":100,"cached_input_tokens":250,"output_tokens":15}}}}"#;
    let u_clamped = codex(clamped).expect("clamped codex line");
    assert_eq!(u_clamped.key, "77");
    assert_eq!(u_clamped.tokens, tok(0, 15, 250));

    // Missing optional fields in last_token_usage default to 0.
    let minimal = r#"{"timestamp":"2026-12-29T00:00:01Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"total_tokens":0},"last_token_usage":{"input_tokens":42}}}}"#;
    let u_min = codex(minimal).expect("minimal codex line");
    assert_eq!(u_min.key, "0");
    assert_eq!(u_min.tokens, tok(42, 0, 0));
}

#[test]
fn codex_rejects_invalid_lines() {
    let cases = [
        "",
        "not json",
        "{}",
        // info is null or missing
        r#"{"timestamp":"2026-12-29T06:47:53Z","type":"event_msg","payload":{"type":"token_count","info":null}}"#,
        r#"{"timestamp":"2026-12-29T06:47:53Z","type":"event_msg","payload":{"type":"token_count"}}"#,
        // wrong outer or payload type
        r#"{"timestamp":"2026-12-29T06:47:53Z","type":"response_item","payload":{"type":"token_count","info":{"total_token_usage":{"total_tokens":1},"last_token_usage":{"input_tokens":1}}}}"#,
        r#"{"timestamp":"2026-12-29T06:47:53Z","type":"event_msg","payload":{"type":"agent_message","info":{"total_token_usage":{"total_tokens":1},"last_token_usage":{"input_tokens":1}}}}"#,
        // missing last_token_usage, total_token_usage, total_tokens, or timestamp
        r#"{"timestamp":"2026-12-29T06:47:53Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"total_tokens":1}}}}"#,
        r#"{"timestamp":"2026-12-29T06:47:53Z","type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":1}}}}"#,
        r#"{"timestamp":"2026-12-29T06:47:53Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{},"last_token_usage":{"input_tokens":1}}}}"#,
        r#"{"type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"total_tokens":1},"last_token_usage":{"input_tokens":1}}}}"#,
        r#"{"timestamp":"bad-time","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"total_tokens":1},"last_token_usage":{"input_tokens":1}}}}"#,
    ];
    for line in cases {
        assert_eq!(codex(line), None, "expected None for: {line}");
    }
}

#[test]
fn antigravity_parses_protobuf_fields_and_skips_unknown_wire_types() {
    // Build usage (field 1.4) with unknown fields of all wire types (0, 1, 2, 5).
    let mut usage = Vec::new();
    usage.extend(pb_field_varint(99, 12345));
    usage.extend(pb_field_fixed64(98, 0x1122334455667788));
    usage.extend(pb_field_varint(2, 1000)); // input
    usage.extend(pb_field_bytes(97, b"ignored"));
    usage.extend(pb_field_varint(3, 250)); // output
    usage.extend(pb_field_fixed32(96, 0xAABBCCDD));
    usage.extend(pb_field_varint(4, 400)); // cache write -> added to input
    usage.extend(pb_field_varint(5, 700)); // cache read -> cached

    let mut f1 = Vec::new();
    f1.extend(pb_field_fixed64(10, 42));
    f1.extend(pb_field_fixed32(11, 7));
    f1.extend(pb_field_bytes(4, &usage));
    f1.extend(pb_field_varint(12, 999));

    let mut msg = Vec::new();
    msg.extend(pb_field_fixed32(20, 1));
    msg.extend(pb_field_bytes(1, &f1));
    msg.extend(pb_field_fixed64(21, 2));
    msg.extend(pb_field_varint(22, 3));
    msg.extend(pb_field_packed_varints(2, &[42, 43, 44]));
    msg.extend(pb_field_bytes(23, b"tail"));

    assert_eq!(antigravity(&msg), Some((tok(1400, 250, 700), Some(42))));

    // Field 2 before field 1, and missing optional fields in usage default to 0.
    let mut msg_rev = Vec::new();
    msg_rev.extend(pb_field_packed_varints(2, &[9]));
    msg_rev.extend(pb_field_bytes(1, &pb_field_bytes(4, &pb_field_varint(3, 55))));
    assert_eq!(antigravity(&msg_rev), Some((tok(0, 55, 0), Some(9))));

    // No field 2 => step index is None.
    let no_steps = pb_field_bytes(1, &pb_field_bytes(4, &pb_field_varint(2, 12)));
    assert_eq!(antigravity(&no_steps), Some((tok(12, 0, 0), None)));

    // Empty packed field 2 => step index is None.
    let mut empty_steps = pb_field_bytes(1, &pb_field_bytes(4, &[]));
    empty_steps.extend(pb_field_packed_varints(2, &[]));
    assert_eq!(antigravity(&empty_steps), Some((tok(0, 0, 0), None)));

    // Saturating addition for input + cache_write.
    let mut sat_usage = pb_field_varint(2, u64::MAX);
    sat_usage.extend(pb_field_varint(4, 10));
    let sat_msg = pb_field_bytes(1, &pb_field_bytes(4, &sat_usage));
    assert_eq!(antigravity(&sat_msg), Some((tok(u64::MAX, 0, 0), None)));
}

#[test]
fn antigravity_rejects_missing_usage_and_malformed_protobuf() {
    assert_eq!(antigravity(&[]), None);
    // Field 1 present, but no field 4 inside it.
    let no_usage = pb_field_bytes(1, &pb_field_varint(1, 123));
    assert_eq!(antigravity(&no_usage), None);
    // Only field 2, no field 1.
    let only_steps = pb_field_packed_varints(2, &[1, 2]);
    assert_eq!(antigravity(&only_steps), None);

    // Truncated / out-of-bounds length / unterminated varint / invalid wire types.
    let malformed: &[&[u8]] = &[
        &[0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80],
        &[0x0a, 0xff, 0x01], // field 1 len=255, 0 bytes follow
        &[0x0b, 0x01],       // wire type 3 (invalid)
        &[0x0c, 0x01],       // wire type 4 (invalid)
        &[0x0e, 0x01],       // wire type 6 (invalid)
        &[0x0f, 0x01],       // wire type 7 (invalid)
        &[0x09, 0x01, 0x02], // wire type 1 (fixed64) truncated
        &[0x0d, 0x01, 0x02], // wire type 5 (fixed32) truncated
    ];
    for bytes in malformed {
        assert_eq!(antigravity(bytes), None, "expected None for {bytes:?}");
    }
}

#[test]
fn step_time_parses_valid_truncated_and_invalid() {
    let want = ts(2026, 12, 29, 8, 30, 0);
    let valid = pb_field_bytes(1, &pb_field_varint(1, want as u64));
    assert_eq!(step_time(&valid), Some(want));

    // Truncated after field 1 (trailing incomplete field 2).
    let mut with_truncated_tail = valid.clone();
    with_truncated_tail.extend_from_slice(&[0x12, 0x80, 0x02, 0xaa, 0xbb]);
    assert_eq!(step_time(&with_truncated_tail), Some(want));

    // Unknown fields before field 1 and inside field 1 before sub-field 1.
    let mut inner = pb_field_fixed64(5, 111);
    inner.extend(pb_field_fixed32(6, 222));
    inner.extend(pb_field_bytes(7, b"skip"));
    inner.extend(pb_field_varint(1, want as u64));
    let mut outer = pb_field_varint(9, 1);
    outer.extend(pb_field_bytes(1, &inner));
    assert_eq!(step_time(&outer), Some(want));

    // Missing field 1 or missing field 1.1 or empty/garbage.
    assert_eq!(step_time(&[]), None);
    assert_eq!(step_time(&pb_field_bytes(2, &pb_field_varint(1, 100))), None);
    assert_eq!(step_time(&pb_field_bytes(1, &pb_field_varint(2, 100))), None);
    assert_eq!(step_time(&[0x0a, 0x50, 0x08]), None);
}

#[test]
fn unhex_valid_and_invalid_inputs() {
    assert_eq!(unhex(""), Some(vec![]));
    assert_eq!(unhex("00ff"), Some(vec![0x00, 0xff]));
    assert_eq!(unhex("DEADBEEF"), Some(vec![0xde, 0xad, 0xbe, 0xef]));
    assert_eq!(unhex("0aBcEf09"), Some(vec![0x0a, 0xbc, 0xef, 0x09]));

    let all_hex: String = (0u8..=255).map(|b| format!("{b:02x}")).collect();
    assert_eq!(unhex(&all_hex), Some((0u8..=255).collect()));

    for bad in ["a", "abc", "gg", "0x12", " 00", "00 ", "00\n", "áé", "🔥", "1g", "g1"] {
        assert_eq!(unhex(bad), None, "expected None for {bad:?}");
    }
}

#[test]
fn sum_spans_dedup_timezone_and_saturation() {
    assert_eq!(SPANS, [1, 7, 30, i64::MAX]);
    let day_of = |t: i64| t.div_euclid(DAY);
    let today = 20_000i64;

    assert_eq!(sum(std::iter::empty::<&Use>(), today, day_of), [Tokens::default(); 4]);

    let mk = |key: &str, day_offset: i64, tokens: Tokens| Use { key: key.to_string(), at: (today - day_offset) * DAY + 3600, tokens };

    let uses = [
        mk("future", -1, tok(999, 999, 999)), // future: ignored in all spans including all-time
        mk("d0_a", 0, tok(10, 5, 2)),         // today: in all 4
        mk("d0_dup", 0, tok(1, 1, 1)),        // smaller duplicate before larger
        mk("d0_dup", 0, tok(50, 20, 10)),     // larger duplicate wins
        mk("d1", 1, tok(100, 10, 0)),         // yesterday: 7d, 30d, all
        mk("d6", 6, tok(200, 20, 5)),         // boundary of 7d (0 <= 6 < 7)
        mk("d7", 7, tok(300, 30, 10)),        // outside 7d, inside 30d
        mk("d29", 29, tok(400, 40, 20)),      // boundary of 30d (0 <= 29 < 30)
        mk("d30", 30, tok(500, 50, 30)),      // outside 30d, inside all-time
        mk("d400", 400, tok(600, 60, 40)),    // ancient: inside all-time
        mk("d0_dup2", 0, tok(30, 10, 5)),     // larger before smaller
        mk("d0_dup2", 0, tok(2, 2, 2)),       // smaller duplicate after larger
    ];

    let res = sum(uses.iter(), today, day_of);
    assert_eq!(res[0], tok(10 + 50 + 30, 5 + 20 + 10, 2 + 10 + 5));
    assert_eq!(res[1], tok(90 + 100 + 200, 35 + 10 + 20, 17 + 5));
    assert_eq!(res[2], tok(390 + 300 + 400, 65 + 30 + 40, 22 + 10 + 20));
    assert_eq!(res[3], tok(1090 + 500 + 600, 135 + 50 + 60, 52 + 30 + 40));

    // Custom timezone (+7h): 2026-12-28 20:00 UTC is 2026-12-29 03:00 local (+7).
    let utc_late = ts(2026, 12, 28, 20, 0, 0);
    let local_today = Date::new(2026, 12, 29).days();
    let tz_use = [Use { key: "tz".into(), at: utc_late, tokens: tok(7, 8, 9) }];
    let tz_res = sum(tz_use.iter(), local_today, |t| (t + 7 * 3600).div_euclid(DAY));
    assert_eq!(tz_res[0], tok(7, 8, 9));
    assert_eq!(tz_res[3], tok(7, 8, 9));

    // Saturation on overflow.
    let big = [mk("b1", 0, tok(u64::MAX, u64::MAX, u64::MAX)), mk("b2", 0, tok(10, 20, 30))];
    let big_res = sum(big.iter(), today, day_of);
    assert_eq!(big_res, [tok(u64::MAX, u64::MAX, u64::MAX); 4]);
}

#[test]
fn by_day_groups_dedups_timezone_and_saturation() {
    let day_of = |t: i64| t.div_euclid(DAY);
    let today = 20_000i64;

    assert_eq!(by_day(std::iter::empty::<&Use>(), day_of), Days::new());

    let mk = |key: &str, day: i64, tokens: Tokens| Use { key: key.to_string(), at: day * DAY + 3600, tokens };
    let uses = [
        mk("a", today, tok(10, 5, 2)),
        mk("b", today, tok(20, 10, 3)),
        // Duplicate key on same day: larger wins regardless of order.
        mk("dup_same", today, tok(1, 1, 1)),
        mk("dup_same", today, tok(50, 20, 10)),
        mk("dup_same2", today, tok(40, 15, 5)),
        mk("dup_same2", today, tok(2, 2, 2)),
        // Duplicate key across different days: largest reading wins and lands on its own day.
        mk("dup_cross", today - 1, tok(5, 5, 5)),
        mk("dup_cross", today - 2, tok(100, 30, 20)),
        // Old, negative, and future days are all preserved by `by_day`.
        mk("old", today - 500, tok(7, 8, 9)),
        mk("neg", -10, tok(3, 4, 5)),
        mk("fut", today + 2, tok(11, 12, 13)),
    ];

    let days = by_day(uses.iter(), day_of);
    assert_eq!(days.get(&today), Some(&tok(10 + 20 + 50 + 40, 5 + 10 + 20 + 15, 2 + 3 + 10 + 5)));
    assert_eq!(days.get(&(today - 1)), None);
    assert_eq!(days.get(&(today - 2)), Some(&tok(100, 30, 20)));
    assert_eq!(days.get(&(today - 500)), Some(&tok(7, 8, 9)));
    assert_eq!(days.get(&-10), Some(&tok(3, 4, 5)));
    assert_eq!(days.get(&(today + 2)), Some(&tok(11, 12, 13)));

    // Custom timezone (+7h): 2026-12-28 20:00 UTC belongs to 2026-12-29 local.
    let utc_late = ts(2026, 12, 28, 20, 0, 0);
    let local_day = Date::new(2026, 12, 29).days();
    let tz_use = [Use { key: "tz".into(), at: utc_late, tokens: tok(7, 8, 9) }];
    let tz_days = by_day(tz_use.iter(), |t| (t + 7 * 3600).div_euclid(DAY));
    assert_eq!(tz_days.get(&local_day), Some(&tok(7, 8, 9)));
    assert_eq!(tz_days.len(), 1);

    // Saturation on overflow within a day.
    let sat = [mk("s1", today, tok(u64::MAX, u64::MAX, u64::MAX)), mk("s2", today, tok(5, 6, 7))];
    let sat_days = by_day(sat.iter(), day_of);
    assert_eq!(sat_days.get(&today), Some(&tok(u64::MAX, u64::MAX, u64::MAX)));
}

#[test]
fn keep_merges_and_never_decreases() {
    let mut stored = Days::new();
    let mut fresh = Days::new();
    fresh.insert(100, tok(10, 20, 30));
    fresh.insert(101, tok(5, 5, 5));

    // Empty stored takes everything from fresh.
    keep(&mut stored, &fresh);
    assert_eq!(stored, fresh);

    // Empty fresh leaves stored untouched (files deleted).
    keep(&mut stored, &Days::new());
    assert_eq!(stored, fresh);

    // Day 100 smaller in fresh -> kept; day 101 larger in fresh -> updated; day 102 new -> added.
    let mut next = Days::new();
    next.insert(100, tok(1, 2, 3));
    next.insert(101, tok(50, 60, 70));
    next.insert(102, tok(9, 8, 7));
    keep(&mut stored, &next);

    assert_eq!(stored.get(&100), Some(&tok(10, 20, 30)));
    assert_eq!(stored.get(&101), Some(&tok(50, 60, 70)));
    assert_eq!(stored.get(&102), Some(&tok(9, 8, 7)));

    // Zero in fresh must not wipe a stored day.
    let mut zero = Days::new();
    zero.insert(100, Tokens::default());
    keep(&mut stored, &zero);
    assert_eq!(stored.get(&100), Some(&tok(10, 20, 30)));
}

#[test]
fn spans_boundaries_future_ancient_and_saturation() {
    let today = 20_000i64;
    assert_eq!(spans(&Days::new(), today), [Tokens::default(); 4]);

    let mut days = Days::new();
    days.insert(today + 1, tok(999, 999, 999)); // future: ignored
    days.insert(today, tok(10, 1, 2)); // age 0: 1d, 7d, 30d, all
    days.insert(today - 1, tok(20, 2, 3)); // age 1: 7d, 30d, all
    days.insert(today - 6, tok(30, 3, 4)); // age 6: 7d, 30d, all
    days.insert(today - 7, tok(40, 4, 5)); // age 7: 30d, all
    days.insert(today - 29, tok(50, 5, 6)); // age 29: 30d, all
    days.insert(today - 30, tok(60, 6, 7)); // age 30: all only
    days.insert(today - 10_000, tok(70, 7, 8)); // ancient: all only
    days.insert(-500, tok(80, 8, 9)); // negative day: all only

    let res = spans(&days, today);
    assert_eq!(res[0], tok(10, 1, 2));
    assert_eq!(res[1], tok(60, 6, 9));
    assert_eq!(res[2], tok(150, 15, 20));
    assert_eq!(res[3], tok(360, 36, 44));

    // Saturation on overflow across days.
    let mut big = Days::new();
    big.insert(today, tok(u64::MAX, u64::MAX, u64::MAX));
    big.insert(today - 100, tok(1, 2, 3));
    assert_eq!(spans(&big, today), [tok(u64::MAX, u64::MAX, u64::MAX); 4]);
}

#[test]
fn ledger_text_and_ledger_roundtrip_and_invalid() {
    // Empty ledger round-trips.
    let empty: Ledger = Default::default();
    assert_eq!(ledger(&ledger_text(&empty)), empty);
    assert_eq!(ledger(""), empty);
    assert_eq!(ledger("   \n\r\n\t  "), empty);

    // Populated ledger across all 3 tools, negative/zero/large days, 0 and u64::MAX counts.
    let mut full: Ledger = Default::default();
    full[0].insert(-10, tok(1, 2, 3));
    full[0].insert(0, tok(0, 5, 0));
    full[0].insert(20_500, tok(u64::MAX, 0, u64::MAX));
    full[1].insert(19_999, tok(100, 200, 300));
    full[2].insert(20_000, tok(42, 0, 1));
    full[2].insert(100_000, tok(1, 1, 1));

    let text = ledger_text(&full);
    assert_eq!(ledger(&text), full);

    // Garbage inputs do not panic and yield empty ledger.
    for garbage in ["not a ledger", "{{{}}}", "9999999999999999999999999999999", "claude\tbad\t1\t2\t3\n", "3 20000 1 2 3\n", "-1 20000 1 2 3\n", "Tiếng Việt 🔥\0\r\n"] {
        assert_eq!(ledger(garbage), empty, "expected empty for garbage: {garbage:?}");
    }
}

#[test]
fn compact_exact_examples_and_boundaries() {
    let cases = [
        (0, "0", "0"),
        (1, "1", "1"),
        (999, "999", "999"),
        (1_000, "1k", "1k"),
        (1_049, "1k", "1k"),
        (1_050, "1.1k", "1,1k"),
        (1_200, "1.2k", "1,2k"),
        (1_250, "1.3k", "1,3k"),
        (9_949, "9.9k", "9,9k"),
        (9_950, "10k", "10k"),
        (9_960, "10k", "10k"),
        (10_000, "10k", "10k"),
        (35_400, "35k", "35k"),
        (35_500, "36k", "36k"),
        (999_499, "999k", "999k"),
        (999_500, "1M", "1M"),
        (999_999, "1M", "1M"),
        (1_000_000, "1M", "1M"),
        (1_250_000, "1.3M", "1,3M"),
        (999_499_999, "999M", "999M"),
        (999_500_000, "1B", "1B"),
        (999_999_999, "1B", "1B"),
        (3_400_000_000, "3.4B", "3,4B"),
        (10_000_000_000, "10B", "10B"),
    ];
    for (n, dot, comma) in cases {
        assert_eq!(compact(n, false), dot, "n={n} dot");
        assert_eq!(compact(n, true), comma, "n={n} comma");
    }

    let max_s = compact(u64::MAX, false);
    assert!(max_s.ends_with('B'), "u64::MAX => {max_s}");
}

#[test]
fn property_sum_invariants() {
    let mut rng = Rng::new(0x5eed_0001_cafe_babe);
    let today = 20_500i64;
    let day_of = |t: i64| t.div_euclid(DAY);

    for case in 0..120 {
        let key_count = 1 + rng.range(12);
        let mut uses = Vec::new();
        for k in 0..key_count {
            let day_off = (rng.range(45) as i64) - 5; // -5..40
            let at = (today - day_off) * DAY + (rng.range(86_400) as i64);
            let copies = 1 + rng.range(4);
            for c in 0..copies {
                // Strictly increasing total per copy so the max for each key is unique
                // regardless of iteration order.
                let base = (c as u64 + 1) * 100;
                let tokens = tok(base + (rng.next_u32() as u64 % 50), base + (rng.next_u32() as u64 % 50), base + (rng.next_u32() as u64 % 50));
                uses.push(Use { key: format!("k{k}"), at, tokens });
            }
        }

        let r = sum(uses.iter(), today, day_of);
        assert_eq!(spans(&by_day(uses.iter(), day_of), today), r, "sum == spans(by_day) case {case}");

        // Monotonicity: today <= 7d <= 30d <= all-time component-wise and by total.
        for pair in [(r[0], r[1]), (r[1], r[2]), (r[2], r[3])] {
            assert!(pair.0.input <= pair.1.input, "case {case}: {r:?}");
            assert!(pair.0.output <= pair.1.output, "case {case}: {r:?}");
            assert!(pair.0.cached <= pair.1.cached, "case {case}: {r:?}");
            assert!(pair.0.total() <= pair.1.total(), "case {case}: {r:?}");
        }

        // Order independence: reverse and Fisher-Yates shuffle give identical result.
        let mut shuffled = uses.clone();
        shuffled.reverse();
        assert_eq!(sum(shuffled.iter(), today, day_of), r, "reverse case {case}");
        for i in (1..shuffled.len()).rev() {
            let j = rng.range(i + 1);
            shuffled.swap(i, j);
        }
        assert_eq!(sum(shuffled.iter(), today, day_of), r, "shuffle case {case}");

        // Idempotence under duplicating readings.
        let mut doubled = uses.clone();
        doubled.extend(uses.iter().cloned());
        assert_eq!(sum(doubled.iter(), today, day_of), r, "doubled case {case}");
    }
}

#[test]
fn property_parsers_never_panic_on_random_inputs() {
    let mut rng = Rng::new(0x5eed_0002_dead_beef);
    let alphabet: &[char] = &['{', '}', '[', ']', '"', ':', ',', '0', '1', '9', 'a', 'f', 'A', 'F', 'z', 'T', 'Z', '-', '+', ' ', '\n', '\\', 'é', 'ư', '🔥'];

    for _ in 0..300 {
        let len = rng.range(160);
        let s: String = (0..len).map(|_| alphabet[rng.range(alphabet.len())]).collect();
        let _ = claude(&s);
        let _ = codex(&s);
        if let Some(bytes) = unhex(&s) {
            assert_eq!(bytes.len() * 2, s.len());
            let reencoded: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
            assert_eq!(reencoded, s.to_ascii_lowercase());
        }

        let blen = rng.range(200);
        let bytes: Vec<u8> = (0..blen).map(|_| (rng.next_u32() & 0xff) as u8).collect();
        let _ = antigravity(&bytes);
        let _ = step_time(&bytes);
    }

    // Also test adversarial all-0x80 / all-0xff buffers of various sizes.
    for len in [0, 1, 2, 10, 16, 64] {
        let a = vec![0x80u8; len];
        let b = vec![0xffu8; len];
        let _ = antigravity(&a);
        let _ = antigravity(&b);
        let _ = step_time(&a);
        let _ = step_time(&b);
    }
}

#[test]
fn property_compact_length_and_format() {
    let mut rng = Rng::new(0x5eed_0003_1234_5678);
    let limit = 1_000_000_000_000u64; // 1e12

    let mut samples: Vec<u64> = vec![
        0,
        1,
        9,
        10,
        99,
        999,
        1_000,
        1_049,
        1_050,
        9_949,
        9_950,
        9_999,
        10_000,
        99_999,
        999_499,
        999_500,
        999_999,
        1_000_000,
        9_949_999,
        9_950_000,
        999_499_999,
        999_500_000,
        999_999_999,
        1_000_000_000,
        9_949_999_999,
        9_950_000_000,
        999_499_999_999,
        999_999_999_999,
    ];
    for _ in 0..800 {
        // Log-uniform across magnitudes 10^0 .. 10^12
        let exp = rng.range(12) as u32;
        let max_for_exp = 10u64.pow(exp + 1).min(limit);
        let n = rng.next_u64() % max_for_exp;
        samples.push(n);
    }

    for n in samples {
        assert!(n < limit);
        let dot = compact(n, false);
        let comma = compact(n, true);
        assert!(dot.len() <= 5, "compact({n}, false) = {dot:?} exceeds 5 chars");
        assert!(comma.len() <= 5, "compact({n}, true) = {comma:?} exceeds 5 chars");
        assert!(!dot.contains(','), "dot format has comma: {dot:?}");
        assert!(!comma.contains('.'), "comma format has dot: {comma:?}");
        assert_eq!(dot.replace('.', ","), comma, "n={n}");
        for bad_suffix in [".0k", ".0M", ".0B", ",0k", ",0M", ",0B"] {
            assert!(!dot.ends_with(bad_suffix), "trailing .0 in {dot:?} for {n}");
            assert!(!comma.ends_with(bad_suffix), "trailing ,0 in {comma:?} for {n}");
        }
    }
}

#[test]
fn iso8601_timezone_offsets_parsed_to_utc() {
    let plus = r#"{"type":"assistant","timestamp":"2026-12-26T17:50:51+02:00","requestId":"r1","message":{"id":"m1","usage":{"input_tokens":1}}}"#;
    let u_plus = claude(plus).expect("positive offset");
    assert_eq!(u_plus.at, ts(2026, 12, 26, 15, 50, 51));

    let minus =
        r#"{"timestamp":"2026-12-26T17:50:51.500-05:30","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"total_tokens":10},"last_token_usage":{"input_tokens":5}}}}"#;
    let u_minus = codex(minus).expect("negative offset with millis");
    assert_eq!(u_minus.at, ts(2026, 12, 26, 23, 20, 51));
}

#[test]
fn property_keep_idempotent_and_never_decreases() {
    let mut rng = Rng::new(0x5eed_0004_a117_11e0);

    let gen_days = |rng: &mut Rng| -> Days {
        let count = rng.range(12);
        let mut d = Days::new();
        for _ in 0..count {
            let day = 19_990 + (rng.range(25) as i64);
            let t = tok(rng.next_u32() as u64 % 5_000, rng.next_u32() as u64 % 5_000, rng.next_u32() as u64 % 5_000);
            d.insert(day, t);
        }
        d
    };

    for case in 0..150 {
        let mut stored = gen_days(&mut rng);
        let fresh = gen_days(&mut rng);
        let before = stored.clone();

        keep(&mut stored, &fresh);

        // Never decreases: every day from `before` and `fresh` is present with total >= prior value.
        for (&day, &prev) in &before {
            let cur = stored.get(&day).unwrap_or_else(|| panic!("case {case}: lost stored day {day}"));
            assert!(cur.total() >= prev.total(), "case {case}: day {day} decreased from {prev:?} to {cur:?}");
        }
        for (&day, &inc) in &fresh {
            let cur = stored.get(&day).unwrap_or_else(|| panic!("case {case}: missing fresh day {day}"));
            assert!(cur.total() >= inc.total(), "case {case}: day {day} below fresh {inc:?}, got {cur:?}");
        }
        // No phantom days introduced.
        for &day in stored.keys() {
            assert!(before.contains_key(&day) || fresh.contains_key(&day), "case {case}: unexpected day {day}");
        }

        // Idempotent: applying `keep` again with the same `fresh` (or itself) changes nothing.
        let after_first = stored.clone();
        keep(&mut stored, &fresh);
        assert_eq!(stored, after_first, "case {case}: keep not idempotent on fresh");
        keep(&mut stored, &after_first);
        assert_eq!(stored, after_first, "case {case}: keep not idempotent on self");
    }
}

#[test]
fn property_ledger_roundtrip_and_never_panics_on_garbage() {
    let mut rng = Rng::new(0x5eed_0005_b00c_f00d);

    for case in 0..150 {
        let mut x: Ledger = Default::default();
        for tool in &mut x {
            let count = rng.range(10);
            for _ in 0..count {
                let day = (rng.range(40_000) as i64) - 5_000;
                let pick = |r: &mut Rng| match r.range(10) {
                    0 => 0,
                    1 => u64::MAX,
                    _ => r.next_u64() % 1_000_000_000,
                };
                let t = tok(pick(&mut rng), pick(&mut rng), pick(&mut rng));
                tool.insert(day, t);
            }
        }

        let text = ledger_text(&x);
        assert_eq!(ledger(&text), x, "case {case}: ledger(ledger_text(x)) != x");

        // Truncated prefixes of valid ledger text must never panic.
        if !text.is_empty() {
            let cut = rng.range(text.len());
            let prefix = &text[..text.floor_char_boundary(cut)];
            let _ = ledger(prefix);
        }
    }

    // Random garbage strings must never panic.
    let alphabet: &[char] = &['0', '1', '9', '-', '+', ' ', '\t', '\n', '\r', ':', ',', ';', '=', '[', ']', '{', '}', '"', 'a', 'z', 'c', 'x', '\0', 'é', '🔥'];
    for _ in 0..300 {
        let len = rng.range(200);
        let s: String = (0..len).map(|_| alphabet[rng.range(alphabet.len())]).collect();
        let _ = ledger(&s);
    }
}
