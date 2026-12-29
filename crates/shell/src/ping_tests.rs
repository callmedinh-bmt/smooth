use super::*;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

fn unique(label: &str) -> String {
    let n = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    format!("smooth_ping_test_{}_{n}_{label}", std::process::id())
}

struct TempFile(PathBuf);
impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write_cmd(label: &str, body: &str) -> TempFile {
    let p = std::env::temp_dir().join(format!("{}.cmd", unique(label)));
    std::fs::write(&p, body).unwrap();
    TempFile(p)
}

fn temp_dir(label: &str) -> TempDir {
    TempDir(std::env::temp_dir().join(unique(label)))
}

struct EnvGuard {
    key: &'static str,
    prev: Option<std::ffi::OsString>,
}
impl EnvGuard {
    fn set(key: &'static str, val: &str) -> Self {
        let prev = std::env::var_os(key);
        std::env::set_var(key, val);
        Self { key, prev }
    }
}
impl Drop for EnvGuard {
    fn drop(&mut self) {
        match &self.prev {
            Some(v) => std::env::set_var(self.key, v),
            None => std::env::remove_var(self.key),
        }
    }
}

#[test]
fn model_picks_first_low_matching_prefix() {
    let sample = concat!(
        "gemini-2.5-pro\tGemini 2.5 Pro (-low)\r\n",
        "\r\n",
        "gemini-3-flash-high\tGemini 3 Flash High\r\n",
        "claude-sonnet-4-6-high\tClaude Sonnet High\r\n",
        "gemini-3-pro-low\tGemini 3 Pro Low\r\n",
        "gemini-3-flash-low\tGemini 3 Flash Low\r\n",
        "claude-opus-4-6-low\tClaude Opus Low\r\n",
        "claude-sonnet-4-6-low\tClaude Sonnet Low\r\n",
    );

    assert_eq!(model(sample, "antigravity-gemini").as_deref(), Some("gemini-3-pro-low"));
    assert_eq!(model(sample, "antigravity-claude").as_deref(), Some("claude-opus-4-6-low"));

    // LF-only input works the same.
    let lf = "claude-haiku-low\tHaiku Low\ngemini-2-low\tGemini 2 Low\n";
    assert_eq!(model(lf, "antigravity-claude").as_deref(), Some("claude-haiku-low"));
    assert_eq!(model(lf, "antigravity-gemini").as_deref(), Some("gemini-2-low"));

    // Other plans always return None.
    for other in ["claude", "codex", "antigravity", "antigravity-other", "unknown", ""] {
        assert_eq!(model(sample, other), None, "expected None for {other:?}");
    }

    // No matching `-low` model or empty input returns None.
    let no_low = "gemini-3-pro-high\tGemini High\nclaude-opus-high\tClaude High\n";
    assert_eq!(model(no_low, "antigravity-gemini"), None);
    assert_eq!(model(no_low, "antigravity-claude"), None);
    assert_eq!(model("", "antigravity-gemini"), None);
    assert_eq!(model("", "antigravity-claude"), None);
}

#[test]
fn args_exact_for_each_plan() {
    let claude_expected: Vec<String> = ["-p", "hi", "--model", "haiku", "--no-session-persistence", "--safe-mode", "--tools", ""].into_iter().map(String::from).collect();
    assert_eq!(args("claude", None), Some(claude_expected.clone()));
    assert_eq!(args("claude", Some("ignored")), Some(claude_expected));

    let codex_expected: Vec<String> =
        ["exec", "--skip-git-repo-check", "--sandbox", "read-only", "--ignore-user-config", "-c", "model_reasoning_effort=low", "hi"].into_iter().map(String::from).collect();
    assert_eq!(args("codex", None), Some(codex_expected.clone()));
    assert_eq!(args("codex", Some("ignored")), Some(codex_expected));

    let ag_gemini_expected: Vec<String> = ["-p", "hi", "--model", "gemini-3-pro-low", "--print-timeout", "90s"].into_iter().map(String::from).collect();
    assert_eq!(args("antigravity-gemini", Some("gemini-3-pro-low")), Some(ag_gemini_expected));

    let ag_claude_expected: Vec<String> = ["-p", "hi", "--model", "claude-opus-4-6-low", "--print-timeout", "90s"].into_iter().map(String::from).collect();
    assert_eq!(args("antigravity-claude", Some("claude-opus-4-6-low")), Some(ag_claude_expected));

    // Antigravity without a model -> None.
    assert_eq!(args("antigravity-gemini", None), None);
    assert_eq!(args("antigravity-claude", None), None);

    // Unknown ids -> None.
    for unknown in ["", "unknown", "antigravity", "Claude", "Codex"] {
        assert_eq!(args(unknown, None), None, "id={unknown:?}");
        assert_eq!(args(unknown, Some("m")), None, "id={unknown:?}");
    }
}

#[test]
fn run_returns_stdout_and_passes_args_on_success() {
    let dir = temp_dir("ok_dir");
    let cmd = write_cmd("ok", "@echo out:%~1:%~2\r\n");
    let a = vec!["alpha".into(), "beta".into()];
    let out = run(&cmd.0, &a, &dir.0, Duration::from_secs(5)).expect("successful command should return stdout");
    assert!(out.contains("out:alpha:beta"), "unexpected stdout: {out:?}");
}

#[test]
fn run_returns_none_on_nonzero_exit() {
    let dir = temp_dir("fail_dir");
    let cmd = write_cmd("fail", "@echo failed\r\n@exit /b 1\r\n");
    assert_eq!(run(&cmd.0, &[], &dir.0, Duration::from_secs(5)), None);
}

#[test]
fn run_kills_hanging_process_after_limit() {
    let dir = temp_dir("hang_dir");
    // Sleeps ~30s using ping so it starts immediately without PowerShell overhead.
    let cmd = write_cmd("hang", "@ping -n 30 127.0.0.1 >nul\r\n");
    let start = Instant::now();
    let res = run(&cmd.0, &[], &dir.0, Duration::from_millis(300));
    let elapsed = start.elapsed();
    assert_eq!(res, None);
    assert!(elapsed < Duration::from_secs(5), "hanging process was not killed quickly: {elapsed:?}");
}

#[test]
fn run_returns_none_when_exe_missing() {
    let dir = temp_dir("missing_dir");
    let missing = std::env::temp_dir().join(format!("{}.exe", unique("missing")));
    assert_eq!(run(&missing, &[], &dir.0, Duration::from_secs(5)), None);
}

#[test]
fn run_creates_missing_dir_and_runs_inside_it() {
    let root = temp_dir("mkdir_root");
    let nested = root.0.join("sub").join("leaf");
    assert!(!nested.exists());
    let cmd = write_cmd("pwd", "@echo %CD%\r\n");
    let out = run(&cmd.0, &[], &nested, Duration::from_secs(5)).expect("command should succeed in created dir");
    assert!(nested.is_dir(), "expected working dir to be created: {nested:?}");
    assert!(out.to_ascii_lowercase().contains("leaf"), "expected command to run inside {nested:?}, got {out:?}");
}

#[test]
fn run_strips_anthropic_and_openai_api_keys() {
    let _g1 = EnvGuard::set("ANTHROPIC_API_KEY", "sk-ant-test-secret");
    let _g2 = EnvGuard::set("OPENAI_API_KEY", "sk-openai-test-secret");
    let dir = temp_dir("env_dir");
    let cmd = write_cmd("env", "@echo A=[%ANTHROPIC_API_KEY%] O=[%OPENAI_API_KEY%]\r\n");
    let out = run(&cmd.0, &[], &dir.0, Duration::from_secs(5)).expect("env command should succeed");
    assert!(out.contains("A=[] O=[]"), "API keys were not stripped: {out:?}");
    assert!(!out.contains("sk-ant-test-secret") && !out.contains("sk-openai-test-secret"));
}
