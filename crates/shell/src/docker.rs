//! Runs `docker` commands away from the interface thread and streams build logs.
use crate::jobs::{Link, Msg};
use crate::state::{ContainerAction, PruneKind};
use smooth_core::docker;
use smooth_platform::util::{self, thread};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

const TIMEOUT: Duration = Duration::from_secs(30);
const LONG_TIMEOUT: Duration = Duration::from_secs(600);

/// Holds a Windows Job Object with `KILL_ON_JOB_CLOSE` so killing/dropping also terminates child processes (e.g. `docker-buildx.exe`).
struct Job(HANDLE);
unsafe impl Send for Job {}

impl Job {
    fn new() -> Option<Self> {
        unsafe {
            let h = CreateJobObjectW(None, None).ok()?;
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let ok = SetInformationJobObject(
                h,
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            if ok.is_err() {
                let _ = CloseHandle(h);
                return None;
            }
            Some(Self(h))
        }
    }

    fn assign(&self, child: &Child) -> bool {
        unsafe { AssignProcessToJobObject(self.0, HANDLE(child.as_raw_handle())).is_ok() }
    }

    fn terminate(&self) {
        unsafe {
            let _ = TerminateJobObject(self.0, 1);
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn first_line(s: &str) -> String {
    s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").to_string()
}

/// Run a command with no console window, draining stdout and stderr concurrently.
fn run_cmd(program: &str, args: &[&str], timeout: Duration) -> Result<String, String> {
    let job = Job::new();
    let mut p =
        Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).creation_flags(CREATE_NO_WINDOW.0).spawn().map_err(|e| first_line(&e.to_string()))?;
    if let Some(j) = &job {
        j.assign(&p);
    }

    let mut stdout = p.stdout.take().ok_or_else(|| "missing stdout".to_string())?;
    let mut stderr = p.stderr.take().ok_or_else(|| "missing stderr".to_string())?;
    let (out_tx, out_rx) = channel();
    let (err_tx, err_rx) = channel();

    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.read_to_end(&mut buf);
        let _ = out_tx.send(buf);
    });
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr.read_to_end(&mut buf);
        let _ = err_tx.send(buf);
    });

    let since = Instant::now();
    let status = loop {
        match p.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if since.elapsed() > timeout => {
                if let Some(j) = &job {
                    j.terminate();
                }
                let _ = p.kill();
                let _ = p.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => {
                if let Some(j) = &job {
                    j.terminate();
                }
                let _ = p.kill();
                let _ = p.wait();
                return Err(first_line(&e.to_string()));
            }
        }
    };
    drop(job);

    let out_buf = out_rx.recv_timeout(Duration::from_secs(2)).unwrap_or_default();
    let err_buf = err_rx.recv_timeout(Duration::from_secs(2)).unwrap_or_default();

    let Some(status) = status else {
        return Err("timeout".to_string());
    };
    if !status.success() {
        let err = first_line(&String::from_utf8_lossy(&err_buf));
        return Err(if err.is_empty() { format!("exit {}", status.code().unwrap_or(-1)) } else { err });
    }
    Ok(String::from_utf8_lossy(&out_buf).into_owned())
}

fn run(args: &[&str]) -> Result<String, String> {
    run_cmd("docker", args, TIMEOUT)
}

pub fn ps(link: &Link) {
    let link = link.clone();
    thread("docker ps", move || {
        let res = run(&["ps", "-a", "--format", docker::PS_FORMAT]).map(|out| docker::containers(&out));
        link.send(Msg::DockerPs(res));
    });
}

pub fn stats(link: &Link) {
    let link = link.clone();
    thread("docker stats", move || {
        let res = run(&["stats", "--no-stream", "--format", "{{json .}}"]).map(|out| docker::usage(&out));
        link.send(Msg::DockerStats(res));
    });
}

pub fn builds(link: &Link) {
    let link = link.clone();
    thread("docker builds", move || {
        let res = run(&["buildx", "history", "ls", "--format", "{{json .}}"]).map(|out| docker::builds(&out));
        link.send(Msg::DockerBuilds(res));
    });
}

pub fn disk(link: &Link) {
    let link = link.clone();
    thread("docker df", move || {
        let res = run(&["system", "df", "--format", "{{json .}}"]).map(|out| docker::disk(&out));
        link.send(Msg::DockerDisk(res));
    });
}

pub fn action(link: &Link, id: String, act: ContainerAction) {
    let link = link.clone();
    thread("docker act", move || {
        let res = if !docker::safe_arg(&id) {
            Err("invalid container id".to_string())
        } else {
            let verb = match act {
                ContainerAction::Start => "start",
                ContainerAction::Stop => "stop",
                ContainerAction::Restart => "restart",
            };
            run(&[verb, &id]).map(|_| ())
        };
        link.send(Msg::DockerAction(id, act, res));
    });
}

fn reclaimed_line(out: &str) -> Option<String> {
    out.lines().map(str::trim).find(|l| l.starts_with("Total reclaimed space") || l.starts_with("Total")).map(str::to_string)
}

pub fn stop_project(link: &Link, project: String, ids: Vec<String>) {
    let link = link.clone();
    thread("docker stop project", move || {
        let res = if ids.is_empty() || !ids.iter().all(|id| docker::safe_arg(id)) {
            Err("invalid container id".to_string())
        } else {
            let mut args = Vec::with_capacity(ids.len() + 1);
            args.push("stop");
            for id in &ids {
                args.push(id.as_str());
            }
            // `docker stop` waits for each container in turn, so many of them outlast the short timeout.
            run_cmd("docker", &args, LONG_TIMEOUT).map(|_| ())
        };
        link.send(Msg::DockerStopProject(project, res));
    });
}

pub fn prune(link: &Link, kind: PruneKind) {
    let link = link.clone();
    thread("docker prune", move || {
        let args: &[&str] = match kind {
            PruneKind::BuildCache => &["builder", "prune", "-f"],
            PruneKind::System => &["system", "prune", "-f"],
        };
        let res = run_cmd("docker", args, LONG_TIMEOUT).map(|out| reclaimed_line(&out).unwrap_or_else(|| first_line(&out)));
        link.send(Msg::DockerPrune(kind, res));
    });
}

#[derive(Default)]
struct ChildSlot {
    stopped: bool,
    child: Option<Child>,
    job: Option<Job>,
}

/// Manages one `docker buildx history logs --progress plain <ref>` process per running build.
#[derive(Default)]
pub struct BuildLogs {
    streams: HashMap<String, Arc<Mutex<ChildSlot>>>,
}

impl BuildLogs {
    /// Keep exactly one stream alive for each running build reference; kill the rest.
    pub fn sync(&mut self, running: &[&str], link: &Link) {
        self.streams.retain(|r, slot| {
            if running.contains(&r.as_str()) {
                true
            } else {
                kill_slot(slot);
                false
            }
        });
        for &r in running {
            if self.streams.contains_key(r) || !docker::safe_arg(r) {
                continue;
            }
            let slot = Arc::new(Mutex::new(ChildSlot::default()));
            self.streams.insert(r.to_string(), slot.clone());
            spawn_build_log(r.to_string(), slot, link.clone());
        }
    }

    pub fn finished(&mut self, reference: &str) {
        if let Some(slot) = self.streams.remove(reference) {
            kill_slot(&slot);
        }
    }

    pub fn stop_all(&mut self) {
        for (_, slot) in self.streams.drain() {
            kill_slot(&slot);
        }
    }
}

impl Drop for BuildLogs {
    fn drop(&mut self) {
        self.stop_all();
    }
}

fn kill_slot(slot: &Arc<Mutex<ChildSlot>>) {
    let (job, child) = {
        let mut s = slot.lock().unwrap();
        s.stopped = true;
        (s.job.take(), s.child.take())
    };
    if let Some(j) = job {
        j.terminate();
        drop(j);
    }
    if let Some(mut c) = child {
        let _ = c.kill();
        // Reap off the UI thread so stopping a build never stalls painting or input.
        std::thread::spawn(move || {
            let _ = c.wait();
        });
    }
}

fn spawn_build_log(reference: String, slot: Arc<Mutex<ChildSlot>>, link: Link) {
    thread("docker build log", move || {
        let job = Job::new();
        let spawned = Command::new("docker")
            .args(["buildx", "history", "logs", "--progress", "plain", &reference])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW.0)
            .spawn();

        let mut child = match spawned {
            Ok(c) => c,
            Err(_) => {
                link.send(Msg::DockerLogDone(reference));
                return;
            }
        };
        if let Some(j) = &job {
            j.assign(&child);
        }

        let stdout = child.stdout.take();
        let stderr = child.stderr.take();

        {
            let mut s = slot.lock().unwrap();
            if s.stopped {
                if let Some(j) = job {
                    j.terminate();
                    drop(j);
                }
                let _ = child.kill();
                let _ = child.wait();
                return;
            }
            s.job = job;
            s.child = Some(child);
        }

        let read_stream = |pipe: Box<dyn Read + Send>, r: String, l: Link| {
            std::thread::spawn(move || {
                for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                    if let Some(step) = docker::step(&line) {
                        l.send(Msg::DockerStep(r.clone(), step));
                    }
                }
            })
        };

        let t_out = stdout.map(|p| read_stream(Box::new(p), reference.clone(), link.clone()));
        let t_err = stderr.map(|p| read_stream(Box::new(p), reference.clone(), link.clone()));

        if let Some(t) = t_out {
            let _ = t.join();
        }
        if let Some(t) = t_err {
            let _ = t.join();
        }

        let (job, child) = {
            let mut s = slot.lock().unwrap();
            (s.job.take(), s.child.take())
        };
        drop(job);
        if let Some(mut c) = child {
            let _ = c.wait();
        }
        link.send(Msg::DockerLogDone(reference));
    });
}

/// Open a live log window for a container or build, only if `arg` passes `safe_arg`.
pub fn open_container_logs(id: &str) {
    if docker::safe_arg(id) {
        util::run("cmd.exe", &format!("/k docker logs -f --tail 200 {id}"), false);
    }
}

pub fn open_build_logs(reference: &str) {
    if docker::safe_arg(reference) {
        util::run("cmd.exe", &format!("/k docker buildx history logs {reference}"), false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct TempFile(PathBuf);
    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    fn write_cmd(name: &str, body: &str) -> TempFile {
        let p = std::env::temp_dir().join(format!("smooth_docker_test_{}_{name}.cmd", std::process::id()));
        std::fs::write(&p, body).unwrap();
        TempFile(p)
    }

    #[test]
    fn run_cmd_returns_first_stderr_line_on_failure() {
        let f = write_cmd("err", "@echo first error line 1>&2\r\n@echo second line 1>&2\r\n@exit /b 1\r\n");
        let res = run_cmd(f.0.to_str().unwrap(), &[], Duration::from_secs(5));
        assert_eq!(res.unwrap_err(), "first error line");
    }

    #[test]
    fn run_cmd_handles_large_stdout_and_stderr() {
        let f = write_cmd("big", "@for /L %%i in (1,1,1200) do @echo out-padding-line-0123456789abcdef\r\n@for /L %%i in (1,1,1200) do @echo err-padding-line-0123456789abcdef 1>&2\r\n");
        let out = run_cmd(f.0.to_str().unwrap(), &[], Duration::from_secs(10)).expect("should not deadlock");
        assert!(out.lines().count() >= 1200);
    }

    #[test]
    fn run_cmd_times_out() {
        let f = write_cmd("slow", "@ping -n 10 127.0.0.1 >nul\r\n");
        let res = run_cmd(f.0.to_str().unwrap(), &[], Duration::from_millis(200));
        assert_eq!(res.unwrap_err(), "timeout");
    }

    #[test]
    fn first_line_skips_blank_lines() {
        assert_eq!(first_line("\r\n  \n  permission denied  \nmore"), "permission denied");
        assert_eq!(first_line("   "), "");
    }

    #[test]
    fn reclaimed_line_picks_total_summary() {
        assert_eq!(reclaimed_line("Deleted Networks:\nnet1\n\nTotal reclaimed space: 1.24GB\n"), Some("Total reclaimed space: 1.24GB".into()));
        assert_eq!(reclaimed_line("ID\tSIZE\nabc\t10MB\nTotal:\t10MB\n"), Some("Total:\t10MB".into()));
        assert_eq!(reclaimed_line("no summary here\n"), None);
    }
}
