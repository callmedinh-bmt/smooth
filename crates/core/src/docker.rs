//! What the `docker` command says, turned into values. No processes are started here.

/// Columns are tab separated: labels hold commas, so the JSON output of `ps` is not used.
pub const PS_FORMAT: &str = "{{.ID}}\t{{.Names}}\t{{.State}}\t{{.Status}}\t{{.Label \"com.docker.compose.project\"}}\t{{.Label \"com.docker.compose.service\"}}\t{{.Image}}\t{{.Ports}}";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum State {
    Running,
    Paused,
    Restarting,
    Exited,
    Created,
    Dead,
    #[default]
    Other,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Health {
    #[default]
    Unknown,
    Starting,
    Healthy,
    Unhealthy,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Container {
    pub id: String,
    pub name: String,
    /// Compose project; empty when the container belongs to none.
    pub project: String,
    pub service: String,
    pub image: String,
    pub ports: String,
    /// As Docker words it, e.g. `Up 7 minutes (healthy)`.
    pub status: String,
    pub state: State,
    /// Read from `status`.
    pub health: Health,
}

impl Container {
    pub fn running(&self) -> bool {
        self.state == State::Running
    }
    /// Unhealthy, restarting or dead.
    pub fn sick(&self) -> bool {
        self.health == Health::Unhealthy || matches!(self.state, State::Restarting | State::Dead)
    }
}

/// One line of `docker stats --no-stream --format {{json .}}`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Usage {
    pub id: String,
    pub cpu: f32,
    pub mem_used: u64,
    pub mem_limit: u64,
    pub net: String,
    pub disk: String,
    pub pids: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Outcome {
    #[default]
    Running,
    Done,
    /// Any status that is neither `Running` nor `Completed`.
    Failed,
}

/// One line of `docker buildx history ls --format {{json .}}`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Build {
    pub reference: String,
    /// The last part of `reference`, cut to 12 characters, when Docker gives no name.
    pub name: String,
    pub outcome: Outcome,
    /// Unix seconds; 0 when absent or unreadable.
    pub created: i64,
    pub completed: i64,
}

/// The latest `[x/y]` line of a build log, e.g. `#6 [builder 3/8] RUN pnpm build`.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    /// Empty when the build has one stage.
    pub stage: String,
    pub done: u32,
    pub total: u32,
    pub text: String,
}

/// Sizes from `docker system df --format {{json .}}`, as Docker words them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Disk {
    pub images: String,
    pub volumes: String,
    pub cache: String,
}

/// Containers of one Compose project.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    /// Empty for containers outside any project.
    pub project: String,
    pub containers: Vec<Container>,
}

use crate::date::{Date, DAY};
use serde_json::Value;
use std::collections::HashMap;

/// Lines of `docker ps -a --format PS_FORMAT`. Lines without all eight columns or without an ID are skipped.
pub fn containers(out: &str) -> Vec<Container> {
    out.lines()
        .filter_map(|line| {
            let mut cols = line.split('\t');
            let id = cols.next()?.trim();
            if id.is_empty() {
                return None;
            }
            let [name, state, status, project, service, image, ports] = [
                cols.next()?,
                cols.next()?,
                cols.next()?,
                cols.next()?,
                cols.next()?,
                cols.next()?,
                cols.next()?,
            ];
            let state = match state {
                "running" => State::Running,
                "paused" => State::Paused,
                "restarting" => State::Restarting,
                "exited" => State::Exited,
                "created" => State::Created,
                "dead" => State::Dead,
                _ => State::Other,
            };
            let health = if status.contains("(unhealthy)") {
                Health::Unhealthy
            } else if status.contains("(healthy)") {
                Health::Healthy
            } else if status.contains("(health: starting)") {
                Health::Starting
            } else {
                Health::Unknown
            };
            Some(Container {
                id: id.into(),
                name: name.into(),
                project: project.into(),
                service: service.into(),
                image: image.into(),
                ports: ports.into(),
                status: status.into(),
                state,
                health,
            })
        })
        .collect()
}

/// Lines that are not the expected JSON are skipped.
pub fn usage(out: &str) -> Vec<Usage> {
    out.lines()
        .filter_map(|line| {
            let v: Value = serde_json::from_str(line).ok()?;
            let id = v.get("ID").and_then(Value::as_str).filter(|s| !s.is_empty())?;
            let text = |k| v.get(k).and_then(Value::as_str).unwrap_or_default();
            let cpu = text("CPUPerc")
                .trim()
                .strip_suffix('%')
                .and_then(|s| s.parse::<f32>().ok())
                .filter(|n| n.is_finite() && *n >= 0.0)
                .unwrap_or(0.0);
            let (used, limit) = text("MemUsage").split_once('/').unwrap_or_default();
            Some(Usage {
                id: id.into(),
                cpu,
                mem_used: bytes(used).unwrap_or(0),
                mem_limit: bytes(limit).unwrap_or(0),
                net: text("NetIO").into(),
                disk: text("BlockIO").into(),
                pids: text("PIDs").trim().parse().unwrap_or(0),
            })
        })
        .collect()
}

/// `0B`, `479kB`, `6.754MiB`, `1GiB`: k/M/G/T are powers of 1000, Ki/Mi/Gi/Ti of 1024.
pub fn bytes(s: &str) -> Option<u64> {
    let s = s.trim();
    const UNITS: &[(&str, f64)] = &[
        ("TiB", 1024.0 * 1024.0 * 1024.0 * 1024.0),
        ("GiB", 1024.0 * 1024.0 * 1024.0),
        ("MiB", 1024.0 * 1024.0),
        ("KiB", 1024.0),
        ("TB", 1e12),
        ("GB", 1e9),
        ("MB", 1e6),
        ("kB", 1e3),
        ("B", 1.0),
    ];
    let (num, mult) = UNITS.iter().find_map(|&(u, m)| Some((s.strip_suffix(u)?, m)))?;
    if num.is_empty() || !num.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return None;
    }
    let v = (num.parse::<f64>().ok()? * mult).round();
    (v.is_finite() && v >= 0.0 && v < (u64::MAX as f64)).then_some(v as u64)
}

fn moment(s: &str) -> i64 {
    let Some(day) = s.get(..10).and_then(Date::parse) else { return 0 };
    let part = |r: std::ops::Range<usize>| s.get(r).and_then(|x| x.parse::<i64>().ok());
    let mut t = day.days() * DAY;
    if s.len() > 10 {
        let (Some(h), Some(m)) = (part(11..13), part(14..16)) else { return 0 };
        t += h * 3600 + m * 60 + part(17..19).unwrap_or(0);
    }
    let zone = s
        .len()
        .checked_sub(6)
        .and_then(|i| s.get(i..))
        .filter(|z| s.len() > 19 && z.starts_with(['+', '-']) && z.as_bytes().get(3) == Some(&b':'));
    if let Some(z) = zone {
        if let (Some(h), Some(m)) = (z.get(1..3).and_then(|x| x.parse::<i64>().ok()), z.get(4..6).and_then(|x| x.parse::<i64>().ok())) {
            let away = h * 3600 + m * 60;
            t -= if z.starts_with('-') { -away } else { away };
        }
    }
    t
}

/// In the order Docker gives them (newest first).
pub fn builds(out: &str) -> Vec<Build> {
    out.lines()
        .filter_map(|line| {
            let v: Value = serde_json::from_str(line).ok()?;
            let reference = v.get("ref").and_then(Value::as_str).filter(|s| !s.is_empty())?;
            let text = |k| v.get(k).and_then(Value::as_str).unwrap_or_default();
            let raw_name = text("name");
            let name = if raw_name.is_empty() {
                reference.rsplit('/').next().unwrap_or(reference).chars().take(12).collect()
            } else {
                raw_name.into()
            };
            let outcome = match text("status") {
                "Running" => Outcome::Running,
                "Completed" => Outcome::Done,
                _ => Outcome::Failed,
            };
            Some(Build {
                reference: reference.into(),
                name,
                outcome,
                created: moment(text("created_at")),
                completed: moment(text("completed_at")),
            })
        })
        .collect()
}

/// `None` for every line that is not a numbered step, including `[internal]` ones and `#6 DONE 0.3s`.
pub fn step(line: &str) -> Option<Step> {
    let rest = line.trim_end_matches('\r').strip_prefix('#')?;
    let (num, rest) = rest.split_once(" [")?;
    if num.is_empty() || !num.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (head, text) = rest.split_once(']')?;
    let (stage, frac) = match head.rsplit_once(' ') {
        Some((s, f)) => (s.trim(), f),
        None => ("", head),
    };
    let (done, total) = frac.split_once('/')?;
    Some(Step {
        stage: stage.into(),
        done: done.parse().ok()?,
        total: total.parse().ok()?,
        text: text.trim().into(),
    })
}

/// `None` when none of images, volumes and build cache is there.
pub fn disk(out: &str) -> Option<Disk> {
    let mut d = Disk::default();
    for line in out.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        let Some(size) = v.get("Size").and_then(Value::as_str) else { continue };
        match v.get("Type").and_then(Value::as_str) {
            Some("Images") => d.images = size.into(),
            Some("Local Volumes") => d.volumes = size.into(),
            Some("Build Cache") => d.cache = size.into(),
            _ => {}
        }
    }
    (!d.images.is_empty() || !d.volumes.is_empty() || !d.cache.is_empty()).then_some(d)
}

fn tier(c: &Container) -> u8 {
    if c.sick() {
        0
    } else if c.running() {
        1
    } else {
        2
    }
}

/// Projects with a sick container first, then those with a running one, then the rest; by name within each.
/// Inside a project: sick, then running, then the others; by name within each.
pub fn groups(list: Vec<Container>) -> Vec<Group> {
    let mut map: HashMap<String, Vec<Container>> = HashMap::new();
    for c in list {
        map.entry(c.project.clone()).or_default().push(c);
    }
    let mut out: Vec<Group> = map
        .into_iter()
        .map(|(project, mut containers)| {
            containers.sort_by(|a, b| (tier(a), a.name.as_str()).cmp(&(tier(b), b.name.as_str())));
            Group { project, containers }
        })
        .collect();
    out.sort_by(|a, b| {
        let ga = a.containers.first().map_or(2, tier);
        let gb = b.containers.first().map_or(2, tier);
        (ga, a.project.as_str()).cmp(&(gb, b.project.as_str()))
    });
    out
}

/// Whether an ID or build reference may go on a command line: not empty, no leading `-`,
/// only ASCII letters, digits and `/ _ . -`.
pub fn safe_arg(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('-')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'.' | b'-'))
}
