use super::*;
use smooth_core::date::{Date, DAY};
use smooth_core::tokens::{Ledger, Tokens};
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("smooth_spend_test_{}_{}", std::process::id(), name));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }
    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn tok(input: u64, output: u64, cached: u64) -> Tokens {
    Tokens { input, output, cached }
}

fn day_of(t: i64) -> i64 {
    t / 86_400
}

fn now_fixed() -> i64 {
    Date::new(2026, 12, 29).days() * DAY + 12 * 3600
}

fn set_mtime(path: &Path, unix_secs: i64) {
    let f = OpenOptions::new().write(true).open(path).expect("open for set_modified");
    let t = UNIX_EPOCH + Duration::from_secs(unix_secs.max(0) as u64);
    f.set_modified(t).expect("set_modified");
}

fn write_file_mtime(path: &Path, content: &[u8], mtime: i64) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent dirs");
    }
    let mut f = File::create(path).expect("create file");
    f.write_all(content).expect("write file");
    drop(f);
    set_mtime(path, mtime);
}

fn append_file_mtime(path: &Path, content: &[u8], mtime: i64) {
    let mut f = OpenOptions::new().append(true).open(path).expect("open append");
    f.write_all(content).expect("append file");
    drop(f);
    set_mtime(path, mtime);
}

fn copy_fixture(name: &str, dst: &Path, mtime: i64) {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("res").join("test").join(name);
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).expect("create parent dirs");
    }
    fs::copy(&src, dst).unwrap_or_else(|e| panic!("copy fixture {src:?} -> {dst:?}: {e}"));
    set_mtime(dst, mtime);
}

fn claude_line(iso: &str, msg_id: &str, req_id: &str, inp: u64, cw: u64, out: u64, cr: u64) -> String {
    format!(
        r#"{{"type":"assistant","timestamp":"{iso}","requestId":"{req_id}","message":{{"id":"{msg_id}","usage":{{"input_tokens":{inp},"cache_creation_input_tokens":{cw},"output_tokens":{out},"cache_read_input_tokens":{cr}}}}}}}"#
    )
}

fn codex_line(iso: &str, total: u64, inp: u64, cached: u64, out: u64, reasoning: u64) -> String {
    format!(
        r#"{{"timestamp":"{iso}","type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{{"total_tokens":{total}}},"last_token_usage":{{"input_tokens":{inp},"cached_input_tokens":{cached},"output_tokens":{out},"reasoning_output_tokens":{reasoning}}}}}}}}}"#
    )
}

#[test]
fn roots_none_missing_and_empty_dirs() {
    let now = now_fixed();
    let mut cache = Cache::default();
    let mut ledger = Ledger::default();

    // All None / empty Vec => [None, None, None].
    assert_eq!(scan(&mut cache, &Roots::default(), &mut ledger, now, day_of), [None, None, None]);

    // Pre-populated ledger must stay untouched when roots are None or missing.
    let hist_day = day_of(now) - 40;
    ledger[0].insert(hist_day, tok(1, 2, 3));
    ledger[1].insert(hist_day, tok(4, 5, 6));
    ledger[2].insert(hist_day, tok(7, 8, 9));
    let snapshot = ledger.clone();

    assert_eq!(scan(&mut cache, &Roots::default(), &mut ledger, now, day_of), [None, None, None]);
    assert_eq!(ledger, snapshot, "None roots must not alter ledger");

    // Non-existent directories => [None, None, None] and ledger untouched.
    let tmp = TempDir::new("missing_and_empty");
    let missing = Roots { claude: Some(tmp.path().join("no_claude")), codex: Some(tmp.path().join("no_codex")), antigravity: vec![tmp.path().join("no_ag1"), tmp.path().join("no_ag2")] };
    assert_eq!(scan(&mut cache, &missing, &mut ledger, now, day_of), [None, None, None]);
    assert_eq!(ledger, snapshot, "missing roots must not alter ledger");

    // Existing empty directories (or only unrelated file extensions) => Some([0; 4]) on fresh ledger.
    let c_dir = tmp.path().join("claude");
    let x_dir = tmp.path().join("codex");
    let a_dir = tmp.path().join("ag");
    fs::create_dir_all(&c_dir).unwrap();
    fs::create_dir_all(&x_dir).unwrap();
    fs::create_dir_all(&a_dir).unwrap();
    write_file_mtime(&c_dir.join("ignore.txt"), b"not jsonl\n", now);
    write_file_mtime(&x_dir.join("ignore.json"), b"{}\n", now);
    write_file_mtime(&a_dir.join("ignore.txt"), b"not db", now);

    let empty = Roots { claude: Some(c_dir), codex: Some(x_dir), antigravity: vec![tmp.path().join("missing_ag"), a_dir] };
    let mut fresh_ledger = Ledger::default();
    let zeros = [Tokens::default(); 4];
    assert_eq!(scan(&mut cache, &empty, &mut fresh_ledger, now, day_of), [Some(zeros), Some(zeros), Some(zeros)]);

    // With existing empty dirs and pre-populated ledger, historical all-time data is returned.
    let z = Tokens::default();
    assert_eq!(scan(&mut cache, &empty, &mut ledger, now, day_of), [Some([z, z, z, tok(1, 2, 3)]), Some([z, z, z, tok(4, 5, 6)]), Some([z, z, z, tok(7, 8, 9)])]);
}

#[test]
fn claude_recursive_spans_and_cross_file_dedup() {
    let now = now_fixed();
    let tmp = TempDir::new("claude_spans");
    let root = tmp.path().join("projects");

    // File 1 at depth 1: today (smaller copy of shared key) + 4 days ago + 35 days ago (all-time only).
    let f1 = [
        claude_line("2026-12-29T08:00:00Z", "m_shared", "r_shared", 10, 0, 5, 0),
        claude_line("2026-12-25T08:00:00Z", "m_week", "r_week", 200, 50, 40, 10),
        claude_line("2026-11-24T08:00:00Z", "m_old", "r_old", 999, 0, 999, 0),
    ]
    .join("\n")
        + "\n";
    write_file_mtime(&root.join("p1/session.jsonl"), f1.as_bytes(), now);

    // File 2 at depth 3: larger copy of shared key + 15 days ago.
    let f2 = [claude_line("2026-12-29T08:00:01Z", "m_shared", "r_shared", 100, 20, 30, 40), claude_line("2026-12-14T08:00:00Z", "m_month", "r_month", 300, 0, 60, 20)].join("\n") + "\n";
    write_file_mtime(&root.join("p2/a/b/sub.jsonl"), f2.as_bytes(), now);

    let roots = Roots { claude: Some(root), ..Default::default() };
    let mut cache = Cache::default();
    let mut ledger = Ledger::default();
    let spent = scan(&mut cache, &roots, &mut ledger, now, day_of);

    let today = tok(120, 30, 40);
    let week = tok(120 + 250, 30 + 40, 40 + 10);
    let month = tok(370 + 300, 70 + 60, 50 + 20);
    let all = tok(670 + 999, 130 + 999, 70);
    assert_eq!(spent, [Some([today, week, month, all]), None, None]);
    assert_eq!(ledger[0].len(), 4);
    assert!(ledger[1].is_empty());
    assert!(ledger[2].is_empty());
}

#[test]
fn codex_same_total_across_files_not_merged_and_within_file_deduped() {
    let now = now_fixed();
    let tmp = TempDir::new("codex_keys");
    let root = tmp.path().join("sessions");

    // Session A: duplicate token_count with total_tokens=5000 (should count once) + an info:null line.
    let sa = [
        codex_line("2026-12-29T09:00:00Z", 5000, 100, 20, 30, 10),
        codex_line("2026-12-29T09:00:01Z", 5000, 100, 20, 30, 10),
        r#"{"timestamp":"2026-12-29T09:00:02Z","type":"event_msg","payload":{"type":"token_count","info":null}}"#.to_string(),
    ]
    .join("\n")
        + "\n";
    write_file_mtime(&root.join("2026/12/29/session_a.jsonl"), sa.as_bytes(), now);

    // Session B: DIFFERENT file, SAME total_tokens=5000 => must NOT be merged with Session A.
    let sb = codex_line("2026-12-29T10:00:00Z", 5000, 200, 50, 40, 5) + "\n";
    write_file_mtime(&root.join("2026/12/29/session_b.jsonl"), sb.as_bytes(), now);

    let roots = Roots { codex: Some(root), ..Default::default() };
    let mut cache = Cache::default();
    let mut ledger = Ledger::default();
    let spent = scan(&mut cache, &roots, &mut ledger, now, day_of);

    // Session A: input=80, output=30, cached=20; Session B: input=150, output=40, cached=50.
    let expected = tok(230, 70, 70);
    assert_eq!(spent, [None, Some([expected; 4]), None]);
}

#[test]
fn cache_incremental_append_partial_line_truncate_and_delete() {
    let now = now_fixed();
    let tmp = TempDir::new("cache_lifecycle");
    let c_root = tmp.path().join("claude");
    let x_root = tmp.path().join("codex");
    let c_file = c_root.join("proj/chat.jsonl");
    let x_file = x_root.join("2026/sess.jsonl");

    let c1 = claude_line("2026-12-29T08:00:00Z", "m1", "r1", 100, 0, 10, 5);
    let c2 = claude_line("2026-12-29T08:05:00Z", "m2", "r2", 200, 0, 20, 10);
    let c3 = claude_line("2026-12-29T08:10:00Z", "m3", "r3", 300, 0, 30, 15);

    let x1 = codex_line("2026-12-29T08:00:00Z", 1000, 50, 10, 5, 0);
    let x2 = codex_line("2026-12-29T08:05:00Z", 2000, 80, 20, 10, 0);

    // Step 1: line 1 complete ('\n'), line 2 partial (no trailing '\n').
    let c2_split = c2.len() / 2;
    let x2_split = x2.len() / 2;
    write_file_mtime(&c_file, format!("{c1}\n{}", &c2[..c2_split]).as_bytes(), now);
    write_file_mtime(&x_file, format!("{x1}\n{}", &x2[..x2_split]).as_bytes(), now);

    let roots = Roots { claude: Some(c_root), codex: Some(x_root), antigravity: vec![] };
    let mut cache = Cache::default();
    let mut ledger = Ledger::default();

    let s1 = scan(&mut cache, &roots, &mut ledger, now, day_of);
    assert_eq!(s1[0], Some([tok(100, 10, 5); 4]), "partial trailing line must not be counted yet");
    assert_eq!(s1[1], Some([tok(40, 5, 10); 4]), "partial trailing codex line must not be counted yet");

    // Step 2: rescan unchanged => identical result.
    let s2 = scan(&mut cache, &roots, &mut ledger, now, day_of);
    assert_eq!(s2, s1);

    // Step 3: finish line 2 + '\n' and append line 3 + '\n'.
    append_file_mtime(&c_file, format!("{}\n{c3}\n", &c2[c2_split..]).as_bytes(), now + 10);
    append_file_mtime(&x_file, format!("{}\n", &x2[x2_split..]).as_bytes(), now + 10);

    let s3 = scan(&mut cache, &roots, &mut ledger, now + 10, day_of);
    assert_eq!(s3[0], Some([tok(600, 60, 30); 4]), "incremental append must count each line once");
    assert_eq!(s3[1], Some([tok(100, 15, 30); 4]), "incremental codex append must count each line once");

    // Step 4: truncate file to a shorter new content.
    // Persistent ledger keeps the higher count; a fresh ledger with the same cache proves re-read from start.
    let c_short = claude_line("2026-12-29T09:00:00Z", "m_new", "r_new", 7, 0, 3, 1) + "\n";
    let x_short = codex_line("2026-12-29T09:00:00Z", 50, 12, 2, 4, 0) + "\n";
    write_file_mtime(&c_file, c_short.as_bytes(), now + 20);
    write_file_mtime(&x_file, x_short.as_bytes(), now + 20);

    let s4_kept = scan(&mut cache, &roots, &mut ledger, now + 20, day_of);
    assert_eq!(s4_kept[0], Some([tok(600, 60, 30); 4]), "ledger must not decrease when file is truncated");
    assert_eq!(s4_kept[1], Some([tok(100, 15, 30); 4]), "codex ledger must not decrease when file is truncated");

    let mut fresh_ledger = Ledger::default();
    let s4_fresh = scan(&mut cache, &roots, &mut fresh_ledger, now + 20, day_of);
    assert_eq!(s4_fresh[0], Some([tok(7, 3, 1); 4]), "truncated claude file must re-read from start");
    assert_eq!(s4_fresh[1], Some([tok(10, 4, 2); 4]), "truncated codex file must re-read from start");

    // Step 5: delete files => persistent ledger retains counts, while cache evicts deleted files.
    fs::remove_file(&c_file).unwrap();
    fs::remove_file(&x_file).unwrap();
    let s5_kept = scan(&mut cache, &roots, &mut ledger, now + 30, day_of);
    assert_eq!(s5_kept[0], Some([tok(600, 60, 30); 4]), "deleted claude file counts remain in ledger");
    assert_eq!(s5_kept[1], Some([tok(100, 15, 30); 4]), "deleted codex file counts remain in ledger");

    let mut fresh_ledger2 = Ledger::default();
    let s5_fresh = scan(&mut cache, &roots, &mut fresh_ledger2, now + 30, day_of);
    assert_eq!(s5_fresh[0], Some([Tokens::default(); 4]));
    assert_eq!(s5_fresh[1], Some([Tokens::default(); 4]));
}

#[test]
fn reads_files_older_than_31_days_mtime() {
    let now = now_fixed();
    let old_mtime = now - 32 * DAY;
    let ancient_mtime = now - 400 * DAY;
    let tmp = TempDir::new("no_mtime_cutoff");
    let c_root = tmp.path().join("claude");
    let x_root = tmp.path().join("codex");
    let a_root = tmp.path().join("ag");

    // Files whose mtime is older than 31 days must still be read for all-time totals.
    let c_old = claude_line("2026-11-19T08:00:00Z", "m_old", "r_old", 500, 0, 50, 0) + "\n";
    let c_today_old_mtime = claude_line("2026-12-29T08:00:00Z", "m_today", "r_today", 11, 0, 2, 3) + "\n";
    let x_old = codex_line("2026-11-19T08:00:00Z", 500, 500, 0, 50, 0) + "\n";
    write_file_mtime(&c_root.join("ancient.jsonl"), c_old.as_bytes(), ancient_mtime);
    write_file_mtime(&c_root.join("old_mtime_today.jsonl"), c_today_old_mtime.as_bytes(), old_mtime);
    write_file_mtime(&x_root.join("old.jsonl"), x_old.as_bytes(), old_mtime);
    copy_fixture("ag_sample.db", &a_root.join("old.db"), old_mtime);

    let roots = Roots { claude: Some(c_root), codex: Some(x_root), antigravity: vec![a_root] };
    let mut cache = Cache::default();
    let mut ledger = Ledger::default();
    let spent = scan(&mut cache, &roots, &mut ledger, now, day_of);

    let c_t = tok(11, 2, 3);
    let c_all = tok(511, 52, 3);
    assert_eq!(spent[0], Some([c_t, c_t, c_t, c_all]));

    let z = Tokens::default();
    assert_eq!(spent[1], Some([z, z, z, tok(500, 50, 0)]));

    // ag_sample.db with fallback mtime = 32d ago:
    // gen 0 (today): (150, 40, 20); gen 1 (5d): (200, 80, 10); gen 2 (fallback 32d): (300, 90, 5);
    // gen 4 (20d): (500, 100, 0); gen 5 (39d): (999, 999, 0).
    let ag_today = tok(150, 40, 20);
    let ag_week = tok(350, 120, 30);
    let ag_month = tok(850, 220, 30);
    let ag_all = tok(850 + 300 + 999, 220 + 90 + 999, 30 + 5);
    assert_eq!(spent[2], Some([ag_today, ag_week, ag_month, ag_all]));
}

#[test]
fn antigravity_sqlite_fixtures_step_time_mtime_fallback_and_corrupt_db() {
    let now = now_fixed();
    // Place sample db mtime at 5 days ago so gen 2 (missing step 99) falls back to 5 days ago:
    // included in 7d, 30d, and all-time, excluded from today.
    let fallback_mtime = Date::new(2026, 12, 24).days() * DAY + 10 * 3600;

    let tmp = TempDir::new("antigravity_db");
    let root1 = tmp.path().join("ag_one");
    let root2 = tmp.path().join("ag_two");

    let sample_dst = root1.join("nested/ag_sample.db");
    copy_fixture("ag_sample.db", &sample_dst, fallback_mtime);
    copy_fixture("ag_corrupt.db", &root1.join("ag_corrupt.db"), now);
    copy_fixture("ag_no_tables.db", &root2.join("ag_no_tables.db"), now);

    let roots = Roots { antigravity: vec![root1, root2], ..Default::default() };
    let mut cache = Cache::default();
    let mut ledger = Ledger::default();
    let spent = scan(&mut cache, &roots, &mut ledger, now, day_of);

    // From ag_sample.db:
    // - gen 0 (today): input=100+50=150, output=40, cached=20
    // - gen 1 (5d ago): input=200, output=80, cached=10
    // - gen 2 (missing step 99 -> fallback_mtime = 5d ago): input=300, output=90, cached=5
    // - gen 3 (no usage): ignored
    // - gen 4 (20d ago): input=500, output=100, cached=0
    // - gen 5 (39d ago): input=999, output=999, cached=0 (all-time only)
    let today = tok(150, 40, 20);
    let week = tok(150 + 200 + 300, 40 + 80 + 90, 20 + 10 + 5);
    let month = tok(650 + 500, 210 + 100, 35);
    let all = tok(1150 + 999, 310 + 999, 35);
    assert_eq!(spent, [None, None, Some([today, week, month, all])]);

    // Rescan with unchanged db uses cache and returns identical result.
    assert_eq!(scan(&mut cache, &roots, &mut ledger, now, day_of), spent);

    // Deleting the sample db: persistent ledger retains its tokens, fresh ledger drops to 0.
    fs::remove_file(&sample_dst).unwrap();
    assert_eq!(scan(&mut cache, &roots, &mut ledger, now, day_of), spent);
    let mut fresh_ledger = Ledger::default();
    assert_eq!(scan(&mut cache, &roots, &mut fresh_ledger, now, day_of), [None, None, Some([Tokens::default(); 4])]);
}

#[test]
fn antigravity_clean_wal_db_leaves_no_new_files() {
    let now = now_fixed();
    let tmp = TempDir::new("ag_wal_clean");
    let root = tmp.path().join("conversations");
    let dst = root.join("conv_clean.db");
    copy_fixture("ag_wal_clean.db", &dst, now);

    let list_files = |dir: &Path| -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    };
    let before = list_files(&root);
    assert_eq!(before, vec!["conv_clean.db"]);

    let roots = Roots { antigravity: vec![root.clone()], ..Default::default() };
    let mut cache = Cache::default();
    let mut ledger = Ledger::default();
    let spent = scan(&mut cache, &roots, &mut ledger, now, day_of);

    // Must read tokens from the clean WAL database (input=120+30=150, output=45, cached=15).
    let expected = tok(150, 45, 15);
    assert_eq!(spent, [None, None, Some([expected; 4])]);

    // Scanning a cleanly closed WAL db must not leave behind -wal or -shm files.
    let after = list_files(&root);
    assert_eq!(after, before, "scan() created unexpected files in conversations dir: {after:?}");
}

#[test]
fn antigravity_open_wal_db_reads_uncheckpointed_wal_data() {
    let now = now_fixed();
    let tmp = TempDir::new("ag_wal_open");
    let root = tmp.path().join("conversations");
    let db_dst = root.join("conv_open.db");
    let wal_dst = root.join("conv_open.db-wal");
    copy_fixture("ag_wal_open.db", &db_dst, now);
    copy_fixture("ag_wal_open.db-wal", &wal_dst, now);

    let roots = Roots { antigravity: vec![root], ..Default::default() };
    let mut cache = Cache::default();
    let mut ledger = Ledger::default();
    let spent = scan(&mut cache, &roots, &mut ledger, now, day_of);

    // Row 0 in main db: (100, 20, 5); Row 1 only in -wal: (250, 60, 15) => total (350, 80, 20).
    let expected = tok(350, 80, 20);
    assert_eq!(spent, [None, None, Some([expected; 4])]);
}

#[test]
fn codex_zst_reads_and_ignores_corrupt() {
    let now = now_fixed();
    let tmp = TempDir::new("codex_zst");
    let root = tmp.path().join("sessions");

    copy_fixture("codex_sample.jsonl.zst", &root.join("2026/12/29/sess1.jsonl.zst"), now);
    copy_fixture("codex_corrupt.jsonl.zst", &root.join("2026/12/29/corrupt.jsonl.zst"), now);

    let roots = Roots { codex: Some(root), ..Default::default() };
    let mut cache = Cache::default();
    let mut ledger = Ledger::default();
    let spent = scan(&mut cache, &roots, &mut ledger, now, day_of);

    // codex_sample.jsonl.zst:
    // - today (deduped total=5000): input=80, output=30, cached=20
    // - 40d ago (total=9000): input=350, output=60, cached=50
    let today = tok(80, 30, 20);
    let all = tok(430, 90, 70);
    assert_eq!(spent, [None, Some([today, today, today, all]), None]);

    // Rescan unchanged uses cache and returns identical result.
    assert_eq!(scan(&mut cache, &roots, &mut ledger, now, day_of), spent);
}

#[test]
fn codex_zst_and_plain_same_session_counted_once() {
    let now = now_fixed();
    let tmp = TempDir::new("codex_zst_dedup");
    let root = tmp.path().join("sessions");
    let dir = root.join("2026/12/29");

    // Both `same.jsonl` and `same.jsonl.zst` exist for the same session -> must be counted once.
    copy_fixture("codex_sample.jsonl.zst", &dir.join("same.jsonl.zst"), now);
    let plain = [codex_line("2026-12-29T09:00:00Z", 5000, 100, 20, 30, 10), codex_line("2026-12-29T09:00:01Z", 5000, 100, 20, 30, 10), codex_line("2026-11-19T09:00:00Z", 9000, 400, 50, 60, 0)]
        .join("\n")
        + "\n";
    write_file_mtime(&dir.join("same.jsonl"), plain.as_bytes(), now);

    let roots = Roots { codex: Some(root), ..Default::default() };
    let mut cache = Cache::default();
    let mut ledger = Ledger::default();
    let spent = scan(&mut cache, &roots, &mut ledger, now, day_of);

    let today = tok(80, 30, 20);
    let all = tok(430, 90, 70);
    assert_eq!(spent, [None, Some([today, today, today, all]), None]);
}

#[test]
fn ledger_preserves_deleted_files_and_keeps_none_root_unchanged() {
    let now = now_fixed();
    let tmp = TempDir::new("ledger_persist");
    let c_root = tmp.path().join("claude");
    let x_root = tmp.path().join("codex");
    let c_file = c_root.join("p/a.jsonl");
    let x_file = x_root.join("2026/b.jsonl");

    let c_content = [claude_line("2026-12-29T08:00:00Z", "mc1", "rc1", 50, 0, 10, 5), claude_line("2026-11-14T08:00:00Z", "mc2", "rc2", 200, 0, 40, 20)].join("\n") + "\n";
    let x_content = codex_line("2026-12-29T08:00:00Z", 1000, 80, 20, 15, 0) + "\n";
    write_file_mtime(&c_file, c_content.as_bytes(), now);
    write_file_mtime(&x_file, x_content.as_bytes(), now);

    let mut cache = Cache::default();
    let mut ledger = Ledger::default();
    ledger[2].insert(day_of(now) - 100, tok(11, 22, 33));

    let both = Roots { claude: Some(c_root.clone()), codex: Some(x_root), antigravity: vec![tmp.path().join("no_ag")] };
    let s1 = scan(&mut cache, &both, &mut ledger, now, day_of);
    assert_eq!(s1[0], Some([tok(50, 10, 5), tok(50, 10, 5), tok(50, 10, 5), tok(250, 50, 25)]));
    assert_eq!(s1[1], Some([tok(60, 15, 20); 4]));
    assert_eq!(s1[2], None);

    let codex_ledger_before = ledger[1].clone();
    let ag_ledger_before = ledger[2].clone();

    // Delete Claude transcript and turn off Codex (root = None).
    fs::remove_file(&c_file).unwrap();
    let claude_only = Roots { claude: Some(c_root), codex: None, antigravity: vec![tmp.path().join("no_ag")] };
    let s2 = scan(&mut cache, &claude_only, &mut ledger, now + 10, day_of);

    assert_eq!(s2[0], s1[0], "Claude counts must persist in ledger after file deletion");
    assert_eq!(s2[1], None, "disabled Codex root must return None");
    assert_eq!(s2[2], None, "missing Antigravity root must return None");
    assert_eq!(ledger[1], codex_ledger_before, "Codex ledger must remain unchanged when root is None");
    assert_eq!(ledger[2], ag_ledger_before, "Antigravity ledger must remain unchanged when root is missing");
}
