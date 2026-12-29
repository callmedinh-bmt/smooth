//! Reads the token counts the AI tools keep on this PC. Only what is new since the last look is read.
use ruzstd::decoding::StreamingDecoder;
use smooth_core::tokens::{self, Days, Ledger, Spent, Tokens, Use};
use smooth_platform::sqlite::Db;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Where each tool keeps its history; `None` or empty when it is not to be counted.
#[derive(Clone, Debug, Default)]
pub struct Roots {
    /// `.claude/projects`, with transcripts at any depth.
    pub claude: Option<PathBuf>,
    /// `.codex/sessions`, with `.jsonl` files at any depth.
    pub codex: Option<PathBuf>,
    /// The `conversations` folders, with one SQLite database per conversation.
    pub antigravity: Vec<PathBuf>,
}

struct JsonlEntry {
    len: u64,
    mtime: i64,
    offset: u64,
    uses: Vec<Use>,
}

type DbStamp = (u64, i64, Option<(u64, i64)>);

struct DbEntry {
    stamp: DbStamp,
    uses: Vec<Use>,
}

/// What was read already, so that the next look is cheap.
#[derive(Default)]
pub struct Cache {
    claude: HashMap<PathBuf, JsonlEntry>,
    codex: HashMap<PathBuf, JsonlEntry>,
    antigravity: HashMap<PathBuf, DbEntry>,
}

fn file_stamp(path: &Path) -> Option<(u64, i64)> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let mtime = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs() as i64;
    Some((meta.len(), mtime))
}

fn collect_files(root: &Path, ext: &str, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(root) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if let Ok(ft) = entry.file_type() {
            if ft.is_dir() {
                collect_files(&path, ext, out);
            } else if ft.is_file() && path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case(ext)) {
                out.push(path);
            }
        }
    }
}

fn wal_path(db: &Path) -> PathBuf {
    let mut os = db.as_os_str().to_os_string();
    os.push("-wal");
    PathBuf::from(os)
}

fn read_jsonl_new(entry: &mut JsonlEntry, path: &Path, len: u64, mtime: i64, parse: impl Fn(&str) -> Option<Use>, prefix_key: bool) {
    if len < entry.offset {
        // File was truncated or replaced with shorter content; re-read from the start.
        entry.offset = 0;
        entry.uses.clear();
    }
    if len > entry.offset {
        let Ok(mut file) = File::open(path) else { return };
        if file.seek(SeekFrom::Start(entry.offset)).is_err() {
            return;
        }
        let path_key = prefix_key.then(|| path.to_string_lossy().into_owned());
        let mut reader = BufReader::new(file);
        let mut buf = Vec::new();
        let mut pos = entry.offset;
        loop {
            buf.clear();
            match reader.read_until(b'\n', &mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    // Only consume complete lines; a trailing partial line will be read on the next scan.
                    if !buf.ends_with(b"\n") {
                        break;
                    }
                    pos += n as u64;
                    let line = String::from_utf8_lossy(&buf);
                    if let Some(mut u) = parse(&line) {
                        if let Some(ref pk) = path_key {
                            u.key = format!("{pk}\0{}", u.key);
                        }
                        entry.uses.push(u);
                    }
                }
                Err(_) => break,
            }
        }
        entry.offset = pos;
    }
    entry.len = len;
    entry.mtime = mtime;
}

fn is_zst(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("zst"))
}

fn collect_codex_files(root: &Path, out: &mut Vec<PathBuf>) {
    let mut zst = Vec::new();
    let mut plain = Vec::new();
    fn walk(dir: &Path, zst: &mut Vec<PathBuf>, plain: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            if let Ok(ft) = entry.file_type() {
                if ft.is_dir() {
                    walk(&path, zst, plain);
                } else if ft.is_file() {
                    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                    let lower = name.to_ascii_lowercase();
                    if lower.ends_with(".jsonl.zst") {
                        zst.push(path);
                    } else if lower.ends_with(".jsonl") {
                        plain.push(path);
                    }
                }
            }
        }
    }
    walk(root, &mut zst, &mut plain);
    // If both `x.jsonl` and `x.jsonl.zst` exist for the same session, prefer the immutable archive.
    let zst_stems: HashSet<PathBuf> = zst.iter().map(|p| p.with_extension("")).collect();
    out.extend(zst);
    for p in plain {
        if !zst_stems.contains(&p) {
            out.push(p);
        }
    }
}

fn read_zst_uses(path: &Path, parse: impl Fn(&str) -> Option<Use>, prefix_key: bool) -> Vec<Use> {
    let Ok(file) = File::open(path) else { return Vec::new() };
    let Ok(decoder) = StreamingDecoder::new(file) else { return Vec::new() };
    let path_key = prefix_key.then(|| path.with_extension("").to_string_lossy().into_owned());
    let mut reader = BufReader::new(decoder);
    let mut buf = Vec::new();
    let mut uses = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) => break,
            Ok(_) => {
                let line = String::from_utf8_lossy(&buf);
                if let Some(mut u) = parse(&line) {
                    if let Some(ref pk) = path_key {
                        u.key = format!("{pk}\0{}", u.key);
                    }
                    uses.push(u);
                }
            }
            Err(_) => break,
        }
    }
    uses
}

fn scan_jsonl(
    cache: &mut HashMap<PathBuf, JsonlEntry>,
    root: Option<&Path>,
    stored: &mut Days,
    today: i64,
    day_of: &impl Fn(i64) -> i64,
    parse: impl Fn(&str) -> Option<Use>,
    codex: bool,
) -> Option<[Tokens; 4]> {
    let root = root.filter(|p| p.is_dir())?;
    let mut files = Vec::new();
    if codex {
        collect_codex_files(root, &mut files);
    } else {
        collect_files(root, "jsonl", &mut files);
    }
    let mut seen = HashSet::with_capacity(files.len());
    for path in files {
        let Some((len, mtime)) = file_stamp(&path) else { continue };
        seen.insert(path.clone());
        if codex && is_zst(&path) {
            // Compressed archives do not grow; read once per stamp.
            let entry = cache.entry(path.clone()).or_insert_with(|| JsonlEntry { len: 0, mtime: 0, offset: 0, uses: Vec::new() });
            if entry.len != len || entry.mtime != mtime {
                entry.uses = read_zst_uses(&path, &parse, codex);
                entry.len = len;
                entry.mtime = mtime;
            }
            continue;
        }
        let entry = cache.entry(path.clone()).or_insert_with(|| JsonlEntry { len: 0, mtime: 0, offset: 0, uses: Vec::new() });
        if entry.len != len || entry.mtime != mtime {
            read_jsonl_new(entry, &path, len, mtime, &parse, codex);
        }
    }
    cache.retain(|p, _| seen.contains(p));
    let fresh = tokens::by_day(cache.values().flat_map(|e| e.uses.iter()), day_of);
    tokens::keep(stored, &fresh);
    Some(tokens::spans(stored, today))
}

fn read_antigravity_db(path: &Path, fallback_mtime: i64) -> Vec<Use> {
    // With a `-wal` file the newest rows are in there; without one, opening it the usual way would create it.
    let db = if wal_path(path).exists() { Db::open(path) } else { Db::open_closed(path) };
    let Some(db) = db else { return Vec::new() };
    let Some(gen_rows) = db.rows(c"SELECT idx, hex(data) FROM gen_metadata WHERE idx >= ?1", 0) else { return Vec::new() };
    let mut step_times = HashMap::new();
    if let Some(step_rows) = db.rows(c"SELECT idx, hex(substr(metadata,1,32)) FROM steps WHERE idx >= ?1", 0) {
        for row in step_rows {
            if let [idx_s, hex_s] = row.as_slice() {
                if let (Ok(idx), Some(bytes)) = (idx_s.parse::<u64>(), tokens::unhex(hex_s)) {
                    if let Some(t) = tokens::step_time(&bytes) {
                        step_times.insert(idx, t);
                    }
                }
            }
        }
    }
    let pk = path.to_string_lossy();
    let mut uses = Vec::new();
    for row in gen_rows {
        if let [idx_s, hex_s] = row.as_slice() {
            let Some(bytes) = tokens::unhex(hex_s) else { continue };
            let Some((toks, step_idx)) = tokens::antigravity(&bytes) else { continue };
            let at = step_idx.and_then(|si| step_times.get(&si).copied()).unwrap_or(fallback_mtime);
            uses.push(Use { key: format!("{pk}\0{idx_s}"), at, tokens: toks });
        }
    }
    uses
}

fn scan_antigravity(cache: &mut HashMap<PathBuf, DbEntry>, roots: &[PathBuf], stored: &mut Days, today: i64, day_of: &impl Fn(i64) -> i64) -> Option<[Tokens; 4]> {
    let existing: Vec<&Path> = roots.iter().map(PathBuf::as_path).filter(|p| p.is_dir()).collect();
    if existing.is_empty() {
        cache.clear();
        return None;
    }
    let mut files = Vec::new();
    for root in existing {
        collect_files(root, "db", &mut files);
    }
    let mut seen = HashSet::with_capacity(files.len());
    for path in files {
        let Some((db_len, db_mtime)) = file_stamp(&path) else { continue };
        let wal = file_stamp(&wal_path(&path));
        let effective_mtime = wal.map_or(db_mtime, |(_, wm)| db_mtime.max(wm));
        let stamp: DbStamp = (db_len, db_mtime, wal);
        seen.insert(path.clone());
        match cache.get_mut(&path) {
            Some(entry) if entry.stamp == stamp => {}
            Some(entry) => {
                entry.uses = read_antigravity_db(&path, effective_mtime);
                entry.stamp = stamp;
            }
            None => {
                let uses = read_antigravity_db(&path, effective_mtime);
                cache.insert(path, DbEntry { stamp, uses });
            }
        }
    }
    cache.retain(|p, _| seen.contains(p));
    let fresh = tokens::by_day(cache.values().flat_map(|e| e.uses.iter()), day_of);
    tokens::keep(stored, &fresh);
    Some(tokens::spans(stored, today))
}

/// Counts tokens across all files, keeping past days in `ledger` so deleted logs are never lost.
/// A tool whose folder does not exist is `None`.
pub fn scan(cache: &mut Cache, roots: &Roots, ledger: &mut Ledger, now: i64, day_of: impl Fn(i64) -> i64) -> Spent {
    let today = day_of(now);
    let claude = scan_jsonl(&mut cache.claude, roots.claude.as_deref(), &mut ledger[0], today, &day_of, |line| line.contains("\"usage\"").then(|| tokens::claude(line)).flatten(), false);
    let codex = scan_jsonl(&mut cache.codex, roots.codex.as_deref(), &mut ledger[1], today, &day_of, |line| line.contains("token_count").then(|| tokens::codex(line)).flatten(), true);
    let antigravity = scan_antigravity(&mut cache.antigravity, &roots.antigravity, &mut ledger[2], today, &day_of);
    [claude, codex, antigravity]
}

#[cfg(test)]
#[path = "spend_tests.rs"]
mod tests;
