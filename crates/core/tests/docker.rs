//! Specification and property tests for `smooth_core::docker`.

use proptest::prelude::*;
use smooth_core::docker::{
    builds, bytes, containers, disk, groups, safe_arg, step, usage, Build, Container, Disk, Group,
    Health, Outcome, State, Step, Usage,
};

fn make_container(
    id: &str,
    name: &str,
    project: &str,
    state: State,
    health: Health,
) -> Container {
    Container {
        id: id.into(),
        name: name.into(),
        project: project.into(),
        state,
        health,
        ..Container::default()
    }
}

fn container_tier(c: &Container) -> u8 {
    if c.sick() {
        0
    } else if c.running() {
        1
    } else {
        2
    }
}

fn group_tier(g: &Group) -> u8 {
    if g.containers.iter().any(Container::sick) {
        0
    } else if g.containers.iter().any(Container::running) {
        1
    } else {
        2
    }
}

// ---------- Container helpers ----------

#[test]
fn container_running_and_sick_flags() {
    let healthy_run = make_container("1", "a", "p", State::Running, Health::Healthy);
    assert!(healthy_run.running());
    assert!(!healthy_run.sick());

    let unhealthy_run = make_container("2", "b", "p", State::Running, Health::Unhealthy);
    assert!(unhealthy_run.running());
    assert!(unhealthy_run.sick());

    let restarting = make_container("3", "c", "p", State::Restarting, Health::Unknown);
    assert!(!restarting.running());
    assert!(restarting.sick());

    let dead = make_container("4", "d", "p", State::Dead, Health::Unknown);
    assert!(!dead.running());
    assert!(dead.sick());

    for state in [State::Paused, State::Exited, State::Created, State::Other] {
        for health in [Health::Unknown, Health::Starting, Health::Healthy] {
            let c = make_container("5", "e", "p", state, health);
            assert!(!c.running());
            assert!(!c.sick());
        }
    }
}

// ---------- containers() ----------

#[test]
fn containers_parses_real_docker_ps_output() {
    let raw = concat!(
        "278439cb91e0\tscansys-postgres\trunning\tUp 8 minutes (healthy)\tscansys\tpostgres\tpostgres:17.4-alpine\t127.0.0.1:5432->5432/tcp\n",
        "2c546a52628c\tscansys-api\trunning\tUp 2 hours (unhealthy)\tscansys\tapi\tghcr.io/org/api:latest\t0.0.0.0:8080->8080/tcp, [::]:8080->8080/tcp\n",
        "9f0011223344\tstandalone\texited\tExited (0) 3 hours ago\t\t\tbusybox:1.36\t\n",
    );

    let got = containers(raw);
    assert_eq!(
        got,
        vec![
            Container {
                id: "278439cb91e0".into(),
                name: "scansys-postgres".into(),
                project: "scansys".into(),
                service: "postgres".into(),
                image: "postgres:17.4-alpine".into(),
                ports: "127.0.0.1:5432->5432/tcp".into(),
                status: "Up 8 minutes (healthy)".into(),
                state: State::Running,
                health: Health::Healthy,
            },
            Container {
                id: "2c546a52628c".into(),
                name: "scansys-api".into(),
                project: "scansys".into(),
                service: "api".into(),
                image: "ghcr.io/org/api:latest".into(),
                ports: "0.0.0.0:8080->8080/tcp, [::]:8080->8080/tcp".into(),
                status: "Up 2 hours (unhealthy)".into(),
                state: State::Running,
                health: Health::Unhealthy,
            },
            Container {
                id: "9f0011223344".into(),
                name: "standalone".into(),
                project: String::new(),
                service: String::new(),
                image: "busybox:1.36".into(),
                ports: String::new(),
                status: "Exited (0) 3 hours ago".into(),
                state: State::Exited,
                health: Health::Unknown,
            },
        ]
    );
}

#[test]
fn containers_all_states_and_health_variants() {
    let raw = concat!(
        "id1\tn1\trunning\tUp 10 seconds (health: starting)\tp\ts\timg\t\n",
        "id2\tn2\tpaused\tUp 5 minutes (Paused)\tp\ts\timg\t\n",
        "id3\tn3\trestarting\tRestarting (1) 2 seconds ago\tp\ts\timg\t\n",
        "id4\tn4\tcreated\tCreated\tp\ts\timg\t\n",
        "id5\tn5\tdead\tDead\tp\ts\timg\t\n",
        "id6\tn6\tremoving\tRemoval In Progress\tp\ts\timg\t\n",
    );

    let got = containers(raw);
    assert_eq!(got.len(), 6);
    assert_eq!((got[0].state, got[0].health), (State::Running, Health::Starting));
    assert_eq!((got[1].state, got[1].health), (State::Paused, Health::Unknown));
    assert_eq!((got[2].state, got[2].health), (State::Restarting, Health::Unknown));
    assert_eq!((got[3].state, got[3].health), (State::Created, Health::Unknown));
    assert_eq!((got[4].state, got[4].health), (State::Dead, Health::Unknown));
    assert_eq!((got[5].state, got[5].health), (State::Other, Health::Unknown));
}

#[test]
fn containers_edge_cases_empty_malformed_crlf_unicode() {
    assert!(containers("").is_empty());
    assert!(containers("   \n\r\n\t\n").is_empty());
    assert!(containers("not a tab line\nanother garbage line").is_empty());

    // 7 columns (missing 8th) and empty ID must be skipped; CRLF must not leak '\r'.
    let raw = concat!(
        "short1\tname\trunning\tUp\tproj\tsvc\timg\r\n",
        "\tempty-id\trunning\tUp\tproj\tsvc\timg\t80/tcp\r\n",
        "   \tblank-id\trunning\tUp\tproj\tsvc\timg\t80/tcp\r\n",
        "abc123\tdịch-vụ-🐳\trunning\tUp 1 minute (healthy)\tdự-án\tweb\timg:v1\t80->80/tcp\r\n",
    );
    let got = containers(raw);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].id, "abc123");
    assert_eq!(got[0].name, "dịch-vụ-🐳");
    assert_eq!(got[0].project, "dự-án");
    assert_eq!(got[0].ports, "80->80/tcp");
}

// ---------- bytes() ----------

#[test]
fn bytes_parses_si_and_iec_units() {
    assert_eq!(bytes("0B"), Some(0));
    assert_eq!(bytes("126B"), Some(126));
    assert_eq!(bytes("479kB"), Some(479_000));
    assert_eq!(bytes("1.21kB"), Some(1_210));
    assert_eq!(bytes("1MB"), Some(1_000_000));
    assert_eq!(bytes("2.5GB"), Some(2_500_000_000));
    assert_eq!(bytes("1TB"), Some(1_000_000_000_000));

    assert_eq!(bytes("1KiB"), Some(1024));
    assert_eq!(bytes("6.754MiB"), Some(7_082_082));
    assert_eq!(bytes("256MiB"), Some(268_435_456));
    assert_eq!(bytes("1GiB"), Some(1_073_741_824));
    assert_eq!(bytes("1TiB"), Some(1_099_511_627_776));
    assert_eq!(bytes("  256MiB  "), Some(268_435_456));
}

#[test]
fn bytes_rejects_invalid_negative_overflow_and_unicode() {
    for bad in [
        "",
        "   ",
        "--",
        "N/A",
        "B",
        "MiB",
        "100",
        "-1B",
        "-6.754MiB",
        "10XB",
        "10foo",
        "NaNB",
        "infGiB",
        "infinityTB",
        "1e300GB",
        "999999999999999999999999TiB",
        "100ＭiB",
        "100B🦀",
    ] {
        assert_eq!(bytes(bad), None, "expected None for {bad:?}");
    }
}

// ---------- usage() ----------

#[test]
fn usage_parses_real_stats_and_stopped_dashes() {
    let raw = concat!(
        r#"{"BlockIO":"0B / 487kB","CPUPerc":"0.00%","Container":"2c546a...","ID":"2c546a52628c","MemPerc":"2.64%","MemUsage":"6.754MiB / 256MiB","Name":"scansys-mailpit","NetIO":"1.21kB / 126B","PIDs":"9"}"#,
        "\n",
        r#"{"BlockIO":"--","CPUPerc":"--","Container":"deadbeef","ID":"deadbeef0001","MemPerc":"--","MemUsage":"-- / --","Name":"stopped-box","NetIO":"--","PIDs":"--"}"#,
        "\n",
        r#"{"BlockIO":"1.5MB / 2GB","CPUPerc":"142.75%","Container":"aa","ID":"aaaa1111bbbb","MemPerc":"50.00%","MemUsage":"512MiB / 1GiB","Name":"busy","NetIO":"10MB / 5MB","PIDs":"64"}"#,
        "\n",
    );

    let got = usage(raw);
    assert_eq!(got.len(), 3);

    assert_eq!(
        got[0],
        Usage {
            id: "2c546a52628c".into(),
            cpu: 0.0,
            mem_used: 7_082_082,
            mem_limit: 268_435_456,
            net: "1.21kB / 126B".into(),
            disk: "0B / 487kB".into(),
            pids: 9,
        }
    );

    assert_eq!(
        got[1],
        Usage {
            id: "deadbeef0001".into(),
            cpu: 0.0,
            mem_used: 0,
            mem_limit: 0,
            net: "--".into(),
            disk: "--".into(),
            pids: 0,
        }
    );

    assert_eq!(got[2].id, "aaaa1111bbbb");
    assert!((got[2].cpu - 142.75).abs() < 0.01);
    assert_eq!(got[2].mem_used, 512 * 1024 * 1024);
    assert_eq!(got[2].mem_limit, 1024 * 1024 * 1024);
    assert_eq!(got[2].pids, 64);
}

#[test]
fn usage_skips_garbage_wrong_types_and_handles_overflow() {
    assert!(usage("").is_empty());
    assert!(usage("not json\n[]\n42\n{}\n{\"ID\":\"\"}\n{\"ID\":123}\n").is_empty());

    // Overflowing PIDs and unicode fields in an otherwise valid JSON object must not panic.
    let raw = concat!(
        "garbage line\r\n",
        r#"{"ID":"abc123","CPUPerc":"bad%","MemUsage":"bad","NetIO":"1kB / 2kB 🐳","BlockIO":"0B / 0B","PIDs":"99999999999999999999"}"#,
        "\r\n",
    );
    let got = usage(raw);
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].id, "abc123");
    assert_eq!(got[0].cpu, 0.0);
    assert_eq!(got[0].mem_used, 0);
    assert_eq!(got[0].mem_limit, 0);
    assert_eq!(got[0].pids, 0);
    assert_eq!(got[0].net, "1kB / 2kB 🐳");
}

// ---------- builds() ----------

#[test]
fn builds_parses_real_history_completed_running_and_failed() {
    let raw = concat!(
        r#"{"cached_steps":0,"completed_steps":0,"created_at":"2026-12-28T19:15:41.762588924Z","name":"backend","ref":"desktop-linux/desktop-linux/runningref00001","status":"Running","total_steps":0}"#,
        "\n",
        r#"{"cached_steps":2,"completed_at":"2026-12-28T19:15:41.762588924Z","completed_steps":18,"created_at":"2026-12-28T19:15:01.085828272Z","name":"frontend","ref":"desktop-linux/desktop-linux/r7olyi0dxq2vpjpjwjzly1z0n","status":"Completed","total_steps":18}"#,
        "\n",
        r#"{"completed_at":"2024-02-29T12:00:00Z","created_at":"2024-02-29T12:00:00Z","name":"","ref":"desktop-linux/desktop-linux/r7olyi0dxq2vpjpjwjzly1z0n","status":"Canceled"}"#,
        "\n",
        r#"{"ref":"shortref","status":"Error"}"#,
        "\n",
    );

    let got = builds(raw);
    assert_eq!(
        got,
        vec![
            Build {
                reference: "desktop-linux/desktop-linux/runningref00001".into(),
                name: "backend".into(),
                outcome: Outcome::Running,
                created: 1_798_485_341,
                completed: 0,
            },
            Build {
                reference: "desktop-linux/desktop-linux/r7olyi0dxq2vpjpjwjzly1z0n".into(),
                name: "frontend".into(),
                outcome: Outcome::Done,
                created: 1_798_485_301,
                completed: 1_798_485_341,
            },
            Build {
                reference: "desktop-linux/desktop-linux/r7olyi0dxq2vpjpjwjzly1z0n".into(),
                name: "r7olyi0dxq2v".into(),
                outcome: Outcome::Failed,
                created: 1_709_208_000,
                completed: 1_709_208_000,
            },
            Build {
                reference: "shortref".into(),
                name: "shortref".into(),
                outcome: Outcome::Failed,
                created: 0,
                completed: 0,
            },
        ]
    );
}

#[test]
fn builds_edge_cases_garbage_bad_dates_and_unicode_ref_truncation() {
    assert!(builds("").is_empty());
    assert!(builds("garbage\n{}\n{\"ref\":\"\"}\n{\"ref\":123}\n[]\n").is_empty());

    // Multi-byte unicode in ref tail must be truncated by chars (12), not bytes.
    let raw = concat!(
        r#"{"ref":"ns/đây-là-tên-dài-hơn-12-ký-tự","status":"Running","created_at":"not-a-date","completed_at":"99999-99-99T99:99:99Z"}"#,
        "\r\n",
        r#"{"ref":"only-bad-types","name":123,"status":"Completed","created_at":999999}"#,
        "\r\n",
    );
    let got = builds(raw);
    assert!(!got.is_empty());
    assert_eq!(got[0].name.chars().count(), 12);
    assert_eq!(got[0].created, 0);
    assert_eq!(got[0].completed, 0);
}

// ---------- step() ----------

#[test]
fn step_parses_real_buildkit_log_lines() {
    assert_eq!(step("#4 [internal] load metadata for x"), None);
    assert_eq!(step("#5 0.175 a"), None);
    assert_eq!(step("#6 DONE 20.2s"), None);
    assert_eq!(step("#6 CACHED"), None);

    assert_eq!(
        step("#5 [2/4] RUN echo a"),
        Some(Step {
            stage: String::new(),
            done: 2,
            total: 4,
            text: "RUN echo a".into(),
        })
    );

    assert_eq!(
        step("#9 [builder 3/8] RUN pnpm build"),
        Some(Step {
            stage: "builder".into(),
            done: 3,
            total: 8,
            text: "RUN pnpm build".into(),
        })
    );

    assert_eq!(
        step("#10 [linux/amd64 stage-1 2/5] COPY . ."),
        Some(Step {
            stage: "linux/amd64 stage-1".into(),
            done: 2,
            total: 5,
            text: "COPY . .".into(),
        })
    );
}

#[test]
fn step_edge_cases_malformed_overflow_crlf_unicode() {
    for line in [
        "",
        "   ",
        "[2/4] RUN echo no-hash",
        "# [2/4] RUN missing-num",
        "#abc [2/4] RUN bad-num",
        "#5 0.175 [2/4] command output with fake step",
        "#5 [2/4 RUN unclosed bracket",
        "#5 [a/b] RUN non-numeric",
        "#5 [builder 99999999999999999999/8] RUN overflow-done",
        "#5 [builder 3/99999999999999999999] RUN overflow-total",
        "#5 [] RUN empty-brackets",
    ] {
        assert_eq!(step(line), None, "expected None for {line:?}");
    }

    assert_eq!(
        step("#5 [1/2] RUN echo \"xin chào 🐳\"\r"),
        Some(Step {
            stage: String::new(),
            done: 1,
            total: 2,
            text: "RUN echo \"xin chào 🐳\"".into(),
        })
    );
}

// ---------- disk() ----------

#[test]
fn disk_parses_real_system_df_output() {
    let raw = concat!(
        r#"{"Active":"23","Reclaimable":"10.45GB (53%)","Size":"19.64GB","TotalCount":"36","Type":"Images"}"#,
        "\n",
        r#"{"Active":"18","Reclaimable":"0B (0%)","Size":"120MB","TotalCount":"27","Type":"Containers"}"#,
        "\n",
        r#"{"Active":"10","Reclaimable":"2GB (16%)","Size":"12GB","TotalCount":"14","Type":"Local Volumes"}"#,
        "\n",
        r#"{"Active":"0","Reclaimable":"25.4GB","Size":"25.4GB","TotalCount":"88","Type":"Build Cache"}"#,
        "\n",
    );

    assert_eq!(
        disk(raw),
        Some(Disk {
            images: "19.64GB".into(),
            volumes: "12GB".into(),
            cache: "25.4GB".into(),
        })
    );
}

#[test]
fn disk_edge_cases_empty_partial_containers_only_garbage() {
    assert_eq!(disk(""), None);
    assert_eq!(disk("not json\n{}\n[]\n"), None);

    // Only Containers present -> None (none of images, volumes, cache).
    let containers_only =
        r#"{"Active":"1","Reclaimable":"0B","Size":"10MB","TotalCount":"1","Type":"Containers"}"#;
    assert_eq!(disk(containers_only), None);

    // Partial: only Images present, mixed with garbage and wrong types.
    let partial = concat!(
        "garbage\r\n",
        r#"{"Type":"Local Volumes","Size":12345}"#,
        "\r\n",
        r#"{"Type":"Images","Size":"19.64GB"}"#,
        "\r\n",
    );
    assert_eq!(
        disk(partial),
        Some(Disk {
            images: "19.64GB".into(),
            volumes: String::new(),
            cache: String::new(),
        })
    );
}

// ---------- groups() ----------

#[test]
fn groups_orders_projects_and_containers_by_severity_then_name() {
    let list = vec![
        make_container("1", "z-stopped", "alpha", State::Exited, Health::Unknown),
        make_container("2", "a-stopped", "alpha", State::Paused, Health::Unknown),
        make_container("3", "z-run", "beta", State::Running, Health::Healthy),
        make_container("4", "a-run", "beta", State::Running, Health::Unknown),
        make_container("5", "b-exit", "beta", State::Exited, Health::Unknown),
        make_container("6", "m-run", "gamma", State::Running, Health::Healthy),
        make_container("7", "z-sick", "gamma", State::Running, Health::Unhealthy),
        make_container("8", "a-dead", "gamma", State::Dead, Health::Unknown),
        make_container("9", "c-restart", "delta", State::Restarting, Health::Unknown),
        make_container("10", "solo", "", State::Running, Health::Unknown),
    ];

    let got = groups(list);
    let project_names: Vec<&str> = got.iter().map(|g| g.project.as_str()).collect();
    // Sick projects first: delta, gamma (by name).
    // Running projects next: "", beta (by name).
    // Rest: alpha.
    assert_eq!(project_names, vec!["delta", "gamma", "", "beta", "alpha"]);

    // Inside gamma: sick (a-dead, z-sick), then running (m-run).
    let gamma_names: Vec<&str> = got[1].containers.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(gamma_names, vec!["a-dead", "z-sick", "m-run"]);

    // Inside beta: running (a-run, z-run), then other (b-exit).
    let beta_names: Vec<&str> = got[3].containers.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(beta_names, vec!["a-run", "z-run", "b-exit"]);

    // Inside alpha: other (a-stopped, z-stopped).
    let alpha_names: Vec<&str> = got[4].containers.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(alpha_names, vec!["a-stopped", "z-stopped"]);
}

#[test]
fn groups_empty_input() {
    assert!(groups(Vec::new()).is_empty());
}

// ---------- safe_arg() ----------

#[test]
fn safe_arg_accepts_valid_ids_and_refs_and_rejects_unsafe_inputs() {
    for ok in [
        "278439cb91e0",
        "desktop-linux/desktop-linux/r7olyi0dxq2vpjpjwjzly1z0n",
        "a",
        "Z0",
        "foo_bar.baz-1/2",
        "123-456",
        "/leading/slash",
        ".dot",
        "_under",
    ] {
        assert!(safe_arg(ok), "expected safe_arg({ok:?}) == true");
    }

    for bad in [
        "",
        "-",
        "--help",
        "-f",
        "-abc",
        " ",
        "abc def",
        "abc\ndef",
        "abc\tdef",
        "abc\0def",
        "abc;rm",
        "abc&whoami",
        "abc|cat",
        "abc>out",
        "abc<in",
        "$(id)",
        "`id`",
        "abc\"def",
        "abc'def",
        "abc\\def",
        "%PATH%",
        "abc^def",
        "abc:def",
        "café",
        "dự-án",
        "abc🐳",
        "０１２",
    ] {
        assert!(!safe_arg(bad), "expected safe_arg({bad:?}) == false");
    }
}

// ---------- Property tests ----------

fn arb_state() -> impl Strategy<Value = State> {
    prop_oneof![
        Just(State::Running),
        Just(State::Paused),
        Just(State::Restarting),
        Just(State::Exited),
        Just(State::Created),
        Just(State::Dead),
        Just(State::Other),
    ]
}

fn arb_health() -> impl Strategy<Value = Health> {
    prop_oneof![
        Just(Health::Unknown),
        Just(Health::Starting),
        Just(Health::Healthy),
        Just(Health::Unhealthy),
    ]
}

fn arb_container() -> impl Strategy<Value = Container> {
    (
        "[a-z0-9]{1,8}",
        "[a-zA-Z0-9_-]{0,12}",
        prop_oneof![Just(String::new()), "[a-z0-9_-]{1,8}"],
        arb_state(),
        arb_health(),
    )
        .prop_map(|(id, name, project, state, health)| {
            make_container(&id, &name, &project, state, health)
        })
}

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    #[test]
    fn no_parser_panics_on_arbitrary_string(s in any::<String>()) {
        let _ = containers(&s);
        let _ = usage(&s);
        let _ = bytes(&s);
        let _ = builds(&s);
        let _ = step(&s);
        let _ = disk(&s);
        let _ = safe_arg(&s);
    }

    #[test]
    fn groups_preserves_count_and_ordering(list in prop::collection::vec(arb_container(), 0..40)) {
        let total_before = list.len();
        let grouped = groups(list);

        let total_after: usize = grouped.iter().map(|g| g.containers.len()).sum();
        prop_assert_eq!(total_after, total_before);

        // No empty groups, every container matches its group's project, and project names are unique.
        for g in &grouped {
            prop_assert!(!g.containers.is_empty());
            for c in &g.containers {
                prop_assert_eq!(&c.project, &g.project);
            }
            // Containers within a group are sorted by (tier, name).
            for pair in g.containers.windows(2) {
                let left = (container_tier(&pair[0]), pair[0].name.as_str());
                let right = (container_tier(&pair[1]), pair[1].name.as_str());
                prop_assert!(left <= right, "misordered containers: {:?} > {:?}", left, right);
            }
        }

        // Groups are sorted by (tier, project) with strictly distinct project names.
        for pair in grouped.windows(2) {
            prop_assert_ne!(&pair[0].project, &pair[1].project);
            let left = (group_tier(&pair[0]), pair[0].project.as_str());
            let right = (group_tier(&pair[1]), pair[1].project.as_str());
            prop_assert!(left < right, "misordered groups: {:?} >= {:?}", left, right);
        }
    }

    #[test]
    fn safe_arg_true_only_for_allowed_characters(s in any::<String>()) {
        let ok = safe_arg(&s);
        let expected = !s.is_empty()
            && !s.starts_with('-')
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'.' | b'-'));
        prop_assert_eq!(ok, expected);
    }
}
