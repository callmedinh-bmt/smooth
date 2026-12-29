use super::*;
use smooth_core::date::{Date, DAY};
use smooth_core::tokens::Tokens;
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

    // All None / empty Vec => [None, None, None].
    assert_eq!(scan(&mut cache, &Roots::default(), now, day_of), [None, None, None]);

    // Non-existent directories => [None, None, None].
    let tmp = TempDir::new("missing_and_empty");
    let missing = Roots { claude: Some(tmp.path().join("no_claude")), codex: Some(tmp.path().join("no_codex")), antigravity: vec![tmp.path().join("no_ag1"), tmp.path().join("no_ag2")] };
    assert_eq!(scan(&mut cache, &missing, now, day_of), [None, None, None]);

    // Existing empty directories (or only unrelated file extensions) => Some([0; 3]).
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
    let zeros = [Tokens::default(); 3];
    assert_eq!(scan(&mut cache, &empty, now, day_of), [Some(zeros), Some(zeros), Some(zeros)]);
}

#[test]
fn claude_recursive_spans_and_cross_file_dedup() {
    let now = now_fixed();
    let tmp = TempDir::new("claude_spans");
    let root = tmp.path().join("projects");

    // File 1 at depth 1: today (smaller copy of shared key) + 4 days ago + 35 days ago (outside 30d).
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
    let spent = scan(&mut cache, &roots, now, day_of);

    let today = tok(120, 30, 40);
    let week = tok(120 + 250, 30 + 40, 40 + 10);
    let month = tok(370 + 300, 70 + 60, 50 + 20);
    assert_eq!(spent, [Some([today, week, month]), None, None]);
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
    let spent = scan(&mut cache, &roots, now, day_of);

    // Session A: input=80, output=30, cached=20; Session B: input=150, output=40, cached=50.
    let expected = tok(230, 70, 70);
    assert_eq!(spent, [None, Some([expected, expected, expected]), None]);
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

    let s1 = scan(&mut cache, &roots, now, day_of);
    assert_eq!(s1[0], Some([tok(100, 10, 5); 3]), "partial trailing line must not be counted yet");
    assert_eq!(s1[1], Some([tok(40, 5, 10); 3]), "partial trailing codex line must not be counted yet");

    // Step 2: rescan unchanged => identical result.
    let s2 = scan(&mut cache, &roots, now, day_of);
    assert_eq!(s2, s1);

    // Step 3: finish line 2 + '\n' and append line 3 + '\n'.
    append_file_mtime(&c_file, format!("{}\n{c3}\n", &c2[c2_split..]).as_bytes(), now + 10);
    append_file_mtime(&x_file, format!("{}\n", &x2[x2_split..]).as_bytes(), now + 10);

    let s3 = scan(&mut cache, &roots, now + 10, day_of);
    assert_eq!(s3[0], Some([tok(600, 60, 30); 3]), "incremental append must count each line once");
    assert_eq!(s3[1], Some([tok(100, 15, 30); 3]), "incremental codex append must count each line once");

    // Step 4: truncate file to a shorter new content => re-read from start.
    let c_short = claude_line("2026-12-29T09:00:00Z", "m_new", "r_new", 7, 0, 3, 1) + "\n";
    let x_short = codex_line("2026-12-29T09:00:00Z", 50, 12, 2, 4, 0) + "\n";
    write_file_mtime(&c_file, c_short.as_bytes(), now + 20);
    write_file_mtime(&x_file, x_short.as_bytes(), now + 20);

    let s4 = scan(&mut cache, &roots, now + 20, day_of);
    assert_eq!(s4[0], Some([tok(7, 3, 1); 3]), "truncated claude file must re-read from start");
    assert_eq!(s4[1], Some([tok(10, 4, 2); 3]), "truncated codex file must re-read from start");

    // Step 5: delete files => no longer counted.
    fs::remove_file(&c_file).unwrap();
    fs::remove_file(&x_file).unwrap();
    let s5 = scan(&mut cache, &roots, now + 30, day_of);
    assert_eq!(s5[0], Some([Tokens::default(); 3]));
    assert_eq!(s5[1], Some([Tokens::default(); 3]));
}

#[test]
fn ignores_files_older_than_31_days_mtime() {
    let now = now_fixed();
    let stale_mtime = now - 32 * DAY;
    let fresh_mtime = now - 30 * DAY;
    let tmp = TempDir::new("mtime_cutoff");
    let c_root = tmp.path().join("claude");
    let x_root = tmp.path().join("codex");
    let a_root = tmp.path().join("ag");

    // Files whose mtime is 32 days before `now` must be skipped even if content has today's timestamp.
    let c_line = claude_line("2026-12-29T08:00:00Z", "m_stale", "r_stale", 500, 0, 50, 0) + "\n";
    let x_line = codex_line("2026-12-29T08:00:00Z", 500, 500, 0, 50, 0) + "\n";
    write_file_mtime(&c_root.join("stale.jsonl"), c_line.as_bytes(), stale_mtime);
    write_file_mtime(&x_root.join("stale.jsonl"), x_line.as_bytes(), stale_mtime);
    copy_fixture("ag_sample.db", &a_root.join("stale.db"), stale_mtime);

    let roots = Roots { claude: Some(c_root.clone()), codex: Some(x_root.clone()), antigravity: vec![a_root] };
    let mut cache = Cache::default();
    let zeros = [Tokens::default(); 3];
    assert_eq!(scan(&mut cache, &roots, now, day_of), [Some(zeros), Some(zeros), Some(zeros)]);

    // A file at 30 days before `now` is within the 31-day window and must be read.
    let c_fresh = claude_line("2026-12-29T08:00:00Z", "m_ok", "r_ok", 11, 0, 2, 3) + "\n";
    write_file_mtime(&c_root.join("fresh.jsonl"), c_fresh.as_bytes(), fresh_mtime);
    let spent = scan(&mut cache, &roots, now, day_of);
    assert_eq!(spent[0], Some([tok(11, 2, 3); 3]));
}

#[test]
fn antigravity_sqlite_fixtures_step_time_mtime_fallback_and_corrupt_db() {
    let now = now_fixed();
    // Place sample db mtime at 5 days ago so gen 2 (missing step 99) falls back to 5 days ago:
    // included in 7d and 30d, excluded from today.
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
    let spent = scan(&mut cache, &roots, now, day_of);

    // From ag_sample.db:
    // - gen 0 (today): input=100+50=150, output=40, cached=20
    // - gen 1 (5d ago): input=200, output=80, cached=10
    // - gen 2 (missing step 99 -> fallback_mtime = 5d ago): input=300, output=90, cached=5
    // - gen 3 (no usage): ignored
    // - gen 4 (20d ago): input=500, output=100, cached=0
    // - gen 5 (39d ago): outside 30d
    let today = tok(150, 40, 20);
    let week = tok(150 + 200 + 300, 40 + 80 + 90, 20 + 10 + 5);
    let month = tok(650 + 500, 210 + 100, 35);
    assert_eq!(spent, [None, None, Some([today, week, month])]);

    // Rescan with unchanged db uses cache and returns identical result.
    assert_eq!(scan(&mut cache, &roots, now, day_of), spent);

    // Deleting the sample db removes its tokens on next scan.
    fs::remove_file(&sample_dst).unwrap();
    assert_eq!(scan(&mut cache, &roots, now, day_of), [None, None, Some([Tokens::default(); 3])]);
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
    let spent = scan(&mut cache, &roots, now, day_of);

    // Must read tokens from the clean WAL database (input=120+30=150, output=45, cached=15).
    let expected = tok(150, 45, 15);
    assert_eq!(spent, [None, None, Some([expected, expected, expected])]);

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
    let spent = scan(&mut cache, &roots, now, day_of);

    // Row 0 in main db: (100, 20, 5); Row 1 only in -wal: (250, 60, 15) => total (350, 80, 20).
    let expected = tok(350, 80, 20);
    assert_eq!(spent, [None, None, Some([expected, expected, expected])]);
}
