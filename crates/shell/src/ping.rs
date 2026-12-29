//! Runs the command line of an AI to send it one short message.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// From what `agy models` prints (id, tab, name per line): the first id ending in `-low` that starts
/// with `gemini-` for `antigravity-gemini`, or `claude-` for `antigravity-claude`. `None` for other plans.
pub fn model(models: &str, id: &str) -> Option<String> {
    let prefix = match id {
        "antigravity-gemini" => "gemini-",
        "antigravity-claude" => "claude-",
        _ => return None,
    };
    models.lines().filter_map(|line| line.split('\t').next()).map(str::trim).find(|m| m.starts_with(prefix) && m.ends_with("-low")).map(String::from)
}

/// The arguments for the plan's command line. `None` for an unknown id, and for Antigravity without a model.
///
/// * claude: `-p hi --model haiku --no-session-persistence --safe-mode --tools ""`
/// * codex: `exec --skip-git-repo-check --sandbox read-only --ignore-user-config -c model_reasoning_effort=low hi`
/// * antigravity-*: `-p hi --model <model> --print-timeout 90s`
pub fn args(id: &str, model: Option<&str>) -> Option<Vec<String>> {
    let list: Vec<&str> = match id {
        "claude" => vec!["-p", "hi", "--model", "haiku", "--no-session-persistence", "--safe-mode", "--tools", ""],
        "codex" => vec!["exec", "--skip-git-repo-check", "--sandbox", "read-only", "--ignore-user-config", "-c", "model_reasoning_effort=low", "hi"],
        "antigravity-gemini" | "antigravity-claude" => vec!["-p", "hi", "--model", model?, "--print-timeout", "90s"],
        _ => return None,
    };
    Some(list.into_iter().map(String::from).collect())
}

/// Where the plan's command line lives: `claude.exe` or `claude.cmd`, `codex.exe` or `codex.cmd` on
/// PATH (or `%USERPROFILE%\.local\bin`, `%APPDATA%\npm`), `%LOCALAPPDATA%\agy\bin\agy.exe`.
pub fn find(id: &str) -> Option<PathBuf> {
    match id {
        "claude" | "codex" => {
            let names = [format!("{id}.exe"), format!("{id}.cmd")];
            let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
            if let Some(home) = std::env::var_os("USERPROFILE") {
                dirs.push(PathBuf::from(home).join(".local").join("bin"));
            }
            if let Some(appdata) = std::env::var_os("APPDATA") {
                dirs.push(PathBuf::from(appdata).join("npm"));
            }
            for dir in dirs {
                for name in &names {
                    let p = dir.join(name);
                    if p.is_file() {
                        return Some(p);
                    }
                }
            }
            None
        }
        "antigravity-gemini" | "antigravity-claude" => {
            let p = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("agy").join("bin").join("agy.exe");
            p.is_file().then_some(p)
        }
        _ => None,
    }
}

/// Runs it hidden in `dir` (made if missing) with no input, without `ANTHROPIC_API_KEY` and
/// `OPENAI_API_KEY`, and kills it after `limit`. What it printed if it ended with success in time.
pub fn run(exe: &Path, args: &[String], dir: &Path, limit: Duration) -> Option<String> {
    use std::io::Read;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::sync::mpsc::channel;
    use std::time::Instant;
    use windows::Win32::System::Threading::CREATE_NO_WINDOW;
    std::fs::create_dir_all(dir).ok()?;
    let mut p = Command::new(exe)
        .args(args)
        .current_dir(dir)
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("OPENAI_API_KEY")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0)
        .spawn()
        .ok()?;
    let mut stdout = p.stdout.take()?;
    let (tx, rx) = channel();
    // Drain stdout concurrently so output larger than the pipe buffer cannot block the child.
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if stdout.read_to_end(&mut buf).is_ok() {
            let _ = tx.send(buf);
        }
    });
    let since = Instant::now();
    let ok = loop {
        if let Ok(Some(s)) = p.try_wait() {
            break s.success();
        }
        if since.elapsed() > limit {
            let _ = p.kill();
            let _ = p.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    if !ok {
        return None;
    }
    // Bound the wait in case a grandchild process kept the stdout pipe open.
    let buf = rx.recv_timeout(Duration::from_secs(2)).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// Sends the message for the plan; `true` when the command line succeeded.
pub fn send(id: &str) -> bool {
    let Some(exe) = find(id) else { return false };
    let dir = smooth_platform::util::data_dir().join("ping");
    let picked = if id.starts_with("antigravity-") {
        let list = [String::from("models")];
        let Some(out) = run(&exe, &list, &dir, Duration::from_secs(30)) else { return false };
        match model(&out, id) {
            Some(m) => Some(m),
            None => return false,
        }
    } else {
        None
    };
    let Some(a) = args(id, picked.as_deref()) else { return false };
    run(&exe, &a, &dir, Duration::from_secs(120)).is_some()
}

#[cfg(test)]
#[path = "ping_tests.rs"]
mod tests;
