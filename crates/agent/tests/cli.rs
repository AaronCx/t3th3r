use fake::{Answer, FakeServer, answer};
use serde_json::{Value, json};
use std::io::ErrorKind;
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Output};
use std::time::{Duration, Instant};
use t3th3r_proto::v2::{
    Programs, Reason, Scope, Servers, Snapshot, Source, checked, schema, unix_ms, violations,
};

#[allow(dead_code)]
#[path = "../../adapters/tests/fake/mod.rs"]
mod fake;

/// Whether this agent can list programs.
const LISTS_PROGRAMS: bool = cfg!(any(
    all(target_os = "macos", target_arch = "aarch64"),
    all(windows, target_pointer_width = "64")
));

/// A folder without anything of LM Studio, whatever this computer has.
const HOME: &str = env!("CARGO_TARGET_TMPDIR");

/// The program with this home folder, so that no test looks into the real one.
fn program_in(home: impl AsRef<Path>) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_t3th3r"));
    for name in ["HOME", "USERPROFILE", "LOCALAPPDATA"] {
        command.env(name, home.as_ref());
    }
    command
}

fn run(args: &[&str]) -> Output {
    program_in(HOME)
        .args(args)
        .output()
        .unwrap_or_else(|_| panic!("could not run agent"))
}

fn lines(args: &[&str], expected_count: usize) -> Vec<Vec<u8>> {
    let output = run(args);
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let lines = output
        .stdout
        .strip_suffix(b"\n")
        .expect("JSON output must end with a newline")
        .split(|&byte| byte == b'\n');
    assert_eq!(lines.clone().count(), expected_count);
    lines.map(<[u8]>::to_vec).collect()
}

/// Runs the agent and checks every snapshot that it prints. The messages name places, never
/// readings.
fn snapshots(args: &[&str], expected_count: usize) -> Vec<Snapshot> {
    let before = unix_ms();
    let lines = lines(args, expected_count);
    let after = unix_ms();
    let snapshots: Vec<Snapshot> = lines
        .iter()
        .enumerate()
        .map(|(index, line)| {
            let snapshot = Snapshot::read(line)
                .unwrap_or_else(|error| panic!("output line {}: {error}", index + 1));
            // The reader ignores fields that it does not know. Writing again shows them.
            let printed: Value = serde_json::from_slice(line).unwrap();
            assert!(json!(snapshot) == printed, "unknown field");
            assert_snapshot(&snapshot);
            assert!((before..=after).contains(&snapshot.taken_at_unix_ms));
            snapshot
        })
        .collect();
    for (seq, snapshot) in (1..).zip(&snapshots) {
        assert_eq!(snapshot.seq, seq);
        assert!(snapshot.run_id == snapshots[0].run_id, "one ID for a run");
        assert!(snapshot.device == snapshots[0].device, "device facts");
        let has_programs = LISTS_PROGRAMS && args.contains(&"--programs");
        assert!(snapshot.programs.is_some() == has_programs, "programs");
        let has_servers = args.contains(&"--servers");
        assert!(snapshot.servers.is_some() == has_servers, "servers");
    }
    for pair in snapshots.windows(2) {
        assert!(pair[1].boot_ms > pair[0].boot_ms, "boot_ms");
        assert!(pair[1].awake_ms > pair[0].awake_ms, "awake_ms");
        assert!(pair[1].taken_at_unix_ms > pair[0].taken_at_unix_ms);
    }
    snapshots
}

/// The readings that every machine of this kind lists, with a value or with a reason, and those
/// that depend on the model. First for the machine, then for each GPU.
type Listed = [(&'static [&'static str], &'static [&'static str]); 2];

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
const LISTED: Listed = [
    (
        &[
            "cpu_usage",
            "cpu_logical_cores",
            "cpu_physical_cores",
            "memory_total",
            "memory_used",
            "uptime",
            "gpu_count",
            "memory_pressure",
            "swap_used",
            "gpu_wired_limit",
            "thermal_state",
            "system_power",
        ],
        &[
            "cpu_power",
            "ane_power",
            "chip_power",
            "die_temperature",
            "system_fan_speed",
        ],
    ),
    (&["cores", "active_residency", "core_power"], &[]),
];
#[cfg(all(target_os = "macos", not(target_arch = "aarch64")))]
const LISTED: Listed = [
    (
        &[
            "cpu_usage",
            "cpu_logical_cores",
            "cpu_physical_cores",
            "memory_total",
            "memory_used",
            "uptime",
            "memory_pressure",
            "swap_used",
            "thermal_state",
        ],
        &[],
    ),
    (&[], &[]),
];
#[cfg(target_os = "windows")]
const LISTED: Listed = [
    (
        &[
            "cpu_usage",
            "cpu_logical_cores",
            "cpu_physical_cores",
            "cpu_power",
            "memory_total",
            "memory_used",
            "uptime",
            "gpu_count",
            "processor_power",
            "page_file_used",
        ],
        &[],
    ),
    (
        &[
            "busiest_engine_usage",
            "vram_used",
            "vram_total",
            "temperature",
            "fan_speed",
        ],
        &["board_power"],
    ),
];
#[cfg(target_os = "linux")]
const LISTED: Listed = [(&[], &[]), (&[], &[])];

fn assert_listed(metrics: &Value, (every, some): (&[&str], &[&str])) {
    let metrics = metrics.as_object().unwrap();
    for name in every {
        assert!(metrics.contains_key(*name), "{name} is missing");
    }
    for name in metrics.keys().map(String::as_str) {
        assert!(every.contains(&name) || some.contains(&name), "{name}");
    }
}

/// What the rules of the format leave open.
fn assert_snapshot(snapshot: &Snapshot) {
    assert_eq!(violations(snapshot), [""; 0]);
    assert!(json!(snapshot.platform) == std::env::consts::OS);
    assert!(snapshot.agent_version == env!("CARGO_PKG_VERSION"));
    let id = &snapshot.run_id;
    assert!(id.len() == 32 && id.bytes().all(|digit| b"0123456789abcdef".contains(&digit)));
    assert!(snapshot.awake_ms > 0);

    let json = json!(snapshot);
    let gpus = json["gpus"].as_array().unwrap();
    assert_listed(&json["metrics"], LISTED[0]);
    for gpu in gpus {
        assert_listed(&gpu["metrics"], LISTED[1]);
    }
    let all = gpus.iter().map(|gpu| &gpu["metrics"]);
    for (name, metric) in all
        .chain([&json["metrics"]])
        .flat_map(|metrics| metrics.as_object().unwrap())
    {
        let at = [
            &metric["observed_at_unix_ms"],
            &metric["attempted_at_unix_ms"],
        ];
        let at = at.into_iter().find_map(Value::as_u64).unwrap();
        assert!(at <= snapshot.taken_at_unix_ms, "{name} is newer");
        if name.ends_with("temperature")
            && let Some(degrees) = metric["value"].as_f64()
        {
            assert!((degrees * 10.0).fract() == 0.0, "{name} in tenths");
        }
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    for name in ["cpu_logical_cores", "memory_total", "uptime"] {
        assert!(json["metrics"][name]["status"] == "measured", "{name}");
    }
    // These three come from one read, so they succeed or fail together.
    #[cfg(target_os = "macos")]
    for name in ["ane_power", "chip_power"] {
        assert!(json["metrics"][name]["status"] == json["metrics"]["cpu_power"]["status"]);
    }
    #[cfg(target_os = "windows")]
    {
        // A running processor always uses energy.
        for name in ["cpu_power", "processor_power"] {
            let watts = json["metrics"][name]["value"].as_f64();
            assert!(watts.is_none_or(|watts| watts > 0.0), "{name}");
        }
        for gpu in gpus {
            let bytes = |name: &str| gpu["metrics"][name]["value"].as_u64();
            if let (Some(used), Some(total)) = (bytes("vram_used"), bytes("vram_total")) {
                assert!(used <= total, "inconsistent dedicated GPU memory");
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        assert!(gpus.is_empty());
        assert!(snapshot.device == Default::default());
    }
}

#[test]
fn once_outputs_one_snapshot_in_either_order() {
    let runs = [["agent", "--once", "--json"], ["agent", "--json", "--once"]]
        .map(|args| snapshots(&args, 1).remove(0));
    assert!(runs[0].run_id != runs[1].run_id, "a new ID for every run");
}

#[test]
fn schema_prints_the_schema_of_this_format() {
    let printed: Value = serde_json::from_slice(&lines(&["schema"], 1)[0]).unwrap();
    assert!(printed == schema());
}

fn pdh_time_in_bounds(name: &str, metric: &Value, before: u64, after: u64) -> bool {
    let Some(end) = metric["observed_at_unix_ms"].as_u64() else {
        return false;
    };
    if !(before..=after).contains(&end) {
        return false;
    }
    if name == "vram_used" {
        return metric.get("window_start_unix_ms").is_none();
    }
    // Match the rate window accepted by the M1 accuracy checker.
    metric["window_start_unix_ms"]
        .as_u64()
        .is_some_and(|start| {
            before <= start && start < end && (750..=1_500).contains(&(end - start))
        })
}

#[test]
fn pdh_bounds_reject_shifted_times() {
    // Exercise the live test's check even on a UTC host. A plausible
    // duration alone cannot detect a constant shift of both endpoints.
    let before = 1_700_000_000_000_u64;
    let after = before + 1_200;
    let start = before + 40;
    let end = start + 1_000;
    let shifted = |ms: u64, minutes: i64| ms.checked_add_signed(minutes * 60_000).unwrap();
    for (from, to) in [(0, 0), (-300, -300), (345, 345), (-300, -240), (-240, -300)] {
        let rate = serde_json::json!({
            "window_start_unix_ms": shifted(start, from),
            "observed_at_unix_ms": shifted(end, to),
        });
        let point = serde_json::json!({"observed_at_unix_ms": shifted(end + 20, to)});
        for name in ["cpu_usage", "busiest_engine_usage"] {
            assert_eq!(
                pdh_time_in_bounds(name, &rate, before, after),
                from == 0 && to == 0
            );
        }
        assert_eq!(
            pdh_time_in_bounds("vram_used", &point, before, after),
            to == 0
        );
    }
    // Each endpoint must be inside the process, even for a valid duration.
    for (first, last) in [(before - 1, end), (start, after + 1)] {
        let outside = serde_json::json!({
            "window_start_unix_ms": first,
            "observed_at_unix_ms": last,
        });
        assert!(!pdh_time_in_bounds("cpu_usage", &outside, before, after));
    }
}

#[cfg(target_os = "windows")]
#[test]
#[ignore = "requires a Windows runner with a working CPU PDH counter"]
fn windows_pdh_timestamps_match_process_bounds() {
    let before = unix_ms();
    let line = lines(&["agent", "--once", "--json"], 1).remove(0);
    let after = unix_ms();
    assert!(before > 0 && before <= after, "invalid process time bounds");
    let snapshot: Value = serde_json::from_slice(&line)
        .unwrap_or_else(|_| panic!("agent must emit one JSON snapshot"));
    let usage = &snapshot["metrics"]["cpu_usage"];
    assert!(usage["status"] == "measured", "cpu_usage must be measured");

    let mut readings = vec![("cpu_usage", usage)];
    for gpu in snapshot["gpus"].as_array().unwrap() {
        for name in ["busiest_engine_usage", "vram_used"] {
            readings.push((name, &gpu["metrics"][name]));
        }
    }
    for (name, metric) in readings {
        assert!(
            metric["source"] == "windows_pdh",
            "unexpected {name} source"
        );
        if metric["status"] == "unavailable" {
            assert!(
                metric["attempted_at_unix_ms"]
                    .as_u64()
                    .is_some_and(|at| (before..=after).contains(&at)),
                "invalid {name} attempt time"
            );
            continue;
        }
        assert!(metric["status"] == "measured", "unexpected {name} status");
        assert!(
            pdh_time_in_bounds(name, metric, before, after),
            "invalid {name} collection time or duration"
        );
    }
}

#[test]
fn count_outputs_three_snapshots_whose_windows_touch() {
    let every_sample_has_a_rate = || {
        let snapshots = snapshots(&["agent", "--count", "3", "--json"], 3);
        let snapshots: Vec<_> = snapshots.iter().map(|snapshot| json!(snapshot)).collect();
        for place in [
            "/metrics/cpu_usage",
            "/metrics/cpu_power",
            "/gpus/0/metrics/active_residency",
            "/gpus/0/metrics/core_power",
            "/gpus/0/metrics/busiest_engine_usage",
        ] {
            let time = |snapshot: &Value, field| {
                let metric = snapshot.pointer(place)?;
                metric[field].as_u64()
            };
            for pair in snapshots.windows(2) {
                if let (Some(end), Some(start)) = (
                    time(&pair[0], "observed_at_unix_ms"),
                    time(&pair[1], "window_start_unix_ms"),
                ) {
                    assert!(start == end, "{place} windows do not touch");
                }
            }
        }
        snapshots
            .iter()
            .all(|snapshot| snapshot["metrics"]["cpu_usage"]["status"] == "measured")
    };
    // One late read on a busy machine costs a rate, so it gets a second try.
    let complete = every_sample_has_a_rate() || every_sample_has_a_rate();
    assert!(
        complete || cfg!(target_os = "linux"),
        "cpu_usage is missing"
    );
}

/// When the window of the list begins and ends, or None if there is no list. A pass fails if every
/// processor is busy.
fn window_of_programs(snapshot: &Snapshot) -> Option<(u64, u64)> {
    let expected = if cfg!(windows) {
        (Source::WINDOWS_PROCESS_LIST, Scope::MACHINE)
    } else {
        (Source::MACOS_LIBPROC, Scope::ACCOUNT)
    };
    match snapshot.programs.as_ref()? {
        Programs::Measured {
            source,
            scope,
            window_start_unix_ms: start,
            observed_at_unix_ms: end,
            by_cpu,
            by_memory,
        } => {
            assert!((source, scope) == (&expected.0, &expected.1));
            assert!((500..=10_000).contains(&(end - start)), "window");
            assert!(snapshot.taken_at_unix_ms - end <= 10_000, "age");
            for rows in [by_cpu, by_memory] {
                // The agent itself is a program of this account.
                assert!((1..=5).contains(&rows.len()), "number of programs");
                for (index, row) in rows.iter().enumerate() {
                    assert!(checked(row.clone()).as_ref() == Some(row), "a broken row");
                    let mut before = rows[..index].iter();
                    assert!(before.all(|other| other.name != row.name), "a name twice");
                }
            }
            Some((*start, *end))
        }
        Programs::Unavailable { source, reason, .. } => {
            assert!(*source == expected.0);
            assert!([Reason::NO_WINDOW, Reason::READ_FAILED].contains(reason));
            None
        }
    }
}

#[test]
fn once_can_list_the_programs() {
    let start = Instant::now();
    while window_of_programs(&snapshots(&["agent", "--once", "--programs", "--json"], 1)[0])
        .is_none()
        && LISTS_PROGRAMS
    {
        assert!(start.elapsed() < Duration::from_secs(60), "never a list");
    }
}

/// Every other test here leaves this option out, or uses it only where the program refuses it.
#[test]
#[ignore = "asks the usual ports, so only the CI runs it"]
fn once_can_look_for_the_model_servers() {
    assert_eq!(std::env::var("CI").as_deref(), Ok("true"), "only in CI");
    let args = ["agent", "--servers", "--once", "--programs", "--json"];
    let servers = snapshots(&args, 1).remove(0).servers;
    assert!(matches!(servers, Some(Servers::Measured { .. })));

    // The port of LM Studio is asked only if that is installed.
    let home = Path::new(HOME).join("with LM Studio");
    std::fs::create_dir_all(home.join(".lmstudio")).unwrap();
    let start = Instant::now();
    for (home, text) in [
        (Path::new(HOME), "\nPort 1234 was not asked, "),
        (&home, "\nNothing answers on port 1234 (LM Studio).\n"),
    ] {
        let said = || program_in(home).args(["agent", "servers"]).output();
        while !String::from_utf8_lossy(&said().unwrap().stdout).contains(text) {
            assert!(start.elapsed() < Duration::from_secs(60), "never {text}");
        }
    }
}

/// Late or failed passes make the windows longer, but these rules hold on a busy computer too.
#[test]
fn a_list_of_programs_is_repeated_until_there_is_a_new_one() {
    let snapshots = snapshots(&["agent", "--programs", "--count", "7", "--json"], 7);
    let mut last = None;
    for (index, snapshot) in snapshots.iter().enumerate() {
        let Some((start, end)) = window_of_programs(snapshot) else {
            continue;
        };
        // A pass has exactly the clocks of one of the samples. Its wall clock was read a moment later, and
        // on a busy computer that can be a long moment.
        let boot_ms = snapshot.boot_ms - (snapshot.taken_at_unix_ms - end);
        let mut until_now = snapshots[..=index].iter();
        let pass = until_now.find(|sample| sample.boot_ms == boot_ms);
        let awake_ms = pass.expect("the end is no sample").awake_ms - (end - start);
        if last == Some((boot_ms, awake_ms)) {
            continue;
        }
        let mut until_now = snapshots[..index].iter();
        let is_sample = until_now.any(|sample| sample.awake_ms == awake_ms);
        // Only the first list can begin before the samples.
        let is_before = last.is_none() && awake_ms < snapshots[0].awake_ms;
        assert!(is_sample || is_before, "the start is no sample");
        if let Some((before, _)) = last {
            let after = boot_ms - before;
            assert!(after >= 4_500, "a new list after {after} ms");
        }
        last = Some((boot_ms, awake_ms));
    }
}

#[test]
fn count_accepts_json_before_the_count_flag() {
    snapshots(&["agent", "--json", "--count", "1"], 1);
}

/// Runs `agent servers` for this port until it ends with this code and this text. A busy computer can need more
/// than its real time limits. It needs no home folder, and no run may use a proxy.
fn assert_servers(port: u16, code: i32, expected: &str) {
    let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", proxy.local_addr().unwrap());
    let start = Instant::now();
    loop {
        let mut command = program_in("relative");
        for name in ["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"] {
            command.env(name, &address);
        }
        let port = port.to_string();
        let output = command.args(["agent", "servers", &port]).output();
        let output = output.unwrap();
        assert!(output.stderr.is_empty(), "stderr");
        let text = String::from_utf8(output.stdout).unwrap();
        if output.status.code() == Some(code) && text == expected {
            break;
        }
        let is_late = start.elapsed() > Duration::from_secs(60);
        assert!(!is_late, "{:?}: {text}", output.status.code());
    }
    proxy.set_nonblocking(true).unwrap();
    let nobody = proxy.accept().map(|_| ()).unwrap_err();
    assert_eq!(nobody.kind(), ErrorKind::WouldBlock);
}

#[test]
fn servers_prints_the_loaded_models_of_an_ollama_on_this_computer() {
    let server = FakeServer::start("127.0.0.1", |request| {
        let line = request.lines().next().unwrap_or_default();
        let body = match line {
            "GET / HTTP/1.1" => "Ollama is running",
            "GET /api/version HTTP/1.1" => r#"{"version":"0.40.26"}"#,
            "GET /api/ps HTTP/1.1" => {
                include_str!("../../adapters/tests/fixtures/ollama/0.40.26/ps.json")
            }
            "GET /api/tags HTTP/1.1" => {
                include_str!("../../adapters/tests/fixtures/ollama/0.40.26/tags.json")
            }
            _ => return answer(404, "404 page not found"),
        };
        answer(200, body)
    });
    let port = server.place.port();
    let expected = format!(
        "\
Ollama 0.40.26, port {port}

Loaded now: 2 models
  llama3.2:3b
    Memory:  —
    Context: up to 4,096 tokens
  gemma3:4b-mlx
    Memory:  4.2 GB
    Context: up to 131,072 tokens
\"—\": this version of Ollama does not say
reliably how much memory that model takes.
On disk: 2 models
In the cloud: 2 models
"
    );
    assert_servers(port, 0, &expected);
    let asked = ["/", "/api/version", "/api/ps", "/api/tags"].map(|path| {
        format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n")
    });
    // Only an earlier try can have asked more.
    assert!(
        server.requests().ends_with(&asked),
        "{:?}",
        server.requests()
    );
}

#[test]
fn servers_prints_the_loaded_models_of_an_lm_studio_on_this_computer() {
    let server = FakeServer::start("127.0.0.1", |request| {
        let body = if request.starts_with("GET /api/v1/models HTTP/1.1\r\n") {
            include_str!("../../adapters/tests/fixtures/lm_studio/0.4.32/models.json")
        } else {
            r#"{"error":"Unexpected endpoint or method. (GET /)"}"#
        };
        answer(200, body)
    });
    let port = server.place.port();
    let expected = format!(
        "\
LM Studio, port {port}

Loaded now: 4 models
  example/example-chat-8b
    Memory:  not reported
    Context: up to 16,384 tokens
  example/example-chat-8b:2
    Memory:  not reported
    Context: up to 4,096 tokens
  desk-helper
    Memory:  not reported
    Context: up to 32,768 tokens
  text-embedding-example-v1
    Memory:  not reported
    Context: up to 2,048 tokens
On disk: 5 models
"
    );
    assert_servers(port, 0, &expected);
    // On a port that somebody names, the kinds come one after the other.
    let list = "/api/v1/models";
    let asked = ["/", list, list, list].map(|path| {
        format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n")
    });
    let requests = server.requests();
    assert!(requests.ends_with(&asked), "{requests:?}");
}

#[test]
fn servers_says_if_nobody_answers_on_a_port() {
    // Nobody listens on this port, and nobody else can get it.
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let taken = TcpStream::connect(other.local_addr().unwrap()).unwrap();
    let port = taken.local_addr().unwrap().port();
    let nobody = format!("No model server found.\nNothing answers on port {port}.\n");
    assert_servers(port, 0, &nobody);

    let server = FakeServer::start("127.0.0.1", |_| Answer::Silence);
    let port = server.place.port();
    let silent =
        format!("Port {port} has a program, but it did not\nanswer within 2 seconds. Try again.\n");
    assert_servers(port, 1, &silent);
}

#[test]
fn rejected_arguments_emit_only_usage() {
    let help = run(&["--help"]);
    assert!(help.status.success());
    assert!(help.stderr.is_empty());
    assert!(help.stdout.starts_with(b"Usage: t3th3r agent"));
    let usage = std::str::from_utf8(&help.stdout).unwrap();
    assert!(!usage.contains("synthetic-sensitive-input"));
    // Only for saved readings from before the agent reads by itself.
    assert!(!usage.contains("agent usage"));

    let invalid: &[&[&str]] = &[
        &["agent", "--count", "0", "--json"],
        &["agent", "--json", "--count"],
        &["agent", "--count", "1.5", "--json"],
        &["agent", "--count", "synthetic-sensitive-input", "--json"],
        &["agent", "--synthetic-sensitive-input", "--json"],
        &["agent", "--count", "1", "--count", "1", "--json"],
        &["agent", "--count", "1", "--json", "--json"],
        &["agent", "--count", "1", "--once", "--json"],
        &["agent", "--once", "--count", "1", "--json"],
        &["agent", "--count", "1", "--json", "--on-mark"],
        &["agent", "--on-mark", "--json"],
        &["agent", "--programs"],
        &["agent", "--programs", "--json"],
        &["agent", "--programs", "--once", "--json", "--programs"],
        &["agent", "--programs", "--once", "--json", "--on-mark"],
        &["agent", "run", "--programs"],
        &["agent", "--programs", "run"],
        &["schema", "--programs"],
        &["agent", "--servers"],
        &["agent", "--servers", "--json"],
        &["agent", "--count", "1", "--json", "--servers"],
        &["schema", "--servers"],
        &["agent", "--once", "--json", "--on-mark", "--on-mark"],
        &["agent"],
        &["agent", "run", "--json"],
        &["agent", "run", "synthetic-sensitive-input"],
        &["agent", "--once", "run"],
        &["agent", "install", "--force"],
        &["agent", "uninstall", "uninstall"],
        // Never "servers" alone: that asks the real servers on this computer.
        &["agent", "servers", "0"],
        &["agent", "servers", "65536"],
        &["agent", "servers", "synthetic-sensitive-input"],
        &["agent", "servers", "1", "2"],
        &["agent", "servers", "add"],
        &["agent", "servers", "add", "0"],
        &["agent", "servers", "add", "synthetic-sensitive-input"],
        &["agent", "servers", "add", "1", "2"],
        &["agent", "servers", "remove"],
        &["agent", "servers", "remove", "65536"],
        &["agent", "usage"],
        &["agent", "usage", "claude-code", "add"],
        &[
            "agent",
            "usage",
            "codex",
            "add",
            "synthetic-sensitive-input",
        ],
        &[
            "agent",
            "usage",
            "claude-code",
            "add",
            "synthetic-sensitive-input",
            "--keep-days",
            "0",
        ],
        &["agent", "pair"],
        &["agent", "pair", "http://127.0.0.1:1"],
        &[
            "agent",
            "pair",
            "http://127.0.0.1:1",
            "WDJB-MJHT",
            "--force",
        ],
        &["run"],
        &["status"],
        &["status", "line"],
        &["status", "--line", "3"],
        &["status", "--line", "--line"],
        &["status", "--tmux"],
        &["status", "--line", "--width", "wide"],
        &["status", "--line", "--machine", "--tmux"],
        &["status", "--line", "--synthetic-sensitive-input"],
        &["--line"],
        &["watch", "--line"],
        &["watch", "synthetic-sensitive-input"],
        #[cfg(not(windows))]
        &["agent", "--once", "--json", "--on-mark"],
    ];
    for (index, args) in invalid.iter().enumerate() {
        let output = run(args);
        assert_eq!(output.status.code(), Some(2), "argument case {index}");
        assert!(output.stdout.is_empty(), "argument case {index}");
        assert!(output.stderr == help.stdout, "argument case {index}");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn there_is_no_background_agent_and_no_hub_on_linux() {
    let commands: &[&[&str]] = &[
        &["agent", "run"],
        &["agent", "install"],
        &["agent", "uninstall"],
        &["agent", "pair", "http://127.0.0.1:1", "WDJB-MJHT"],
        &["agent", "servers", "add", "1"],
        &["agent", "servers", "remove", "1"],
        &["agent", "usage", "claude-code", "add", "synthetic.json"],
        &["hub", "run"],
        &["hub", "run", "--listen", "127.0.0.1:0"],
        &["hub", "install"],
        &["hub", "uninstall"],
        &["hub", "pair"],
        &["hub", "revoke", "synthetic-sensitive-input"],
        &["hub", "price"],
        &["hub", "price", "0.20", "--from", "2026-01-31"],
        &["hub", "usage", "forget", "codex"],
        &["status", "--line"],
    ];
    for command in commands {
        let output = run(command);
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert_eq!(
            String::from_utf8_lossy(&output.stderr).trim(),
            "This command works only on macOS and Windows so far."
        );
    }
}

#[cfg(not(target_os = "macos"))]
#[test]
fn the_live_view_is_only_for_a_mac_so_far() {
    let output = run(&["watch"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert_eq!(
        String::from_utf8_lossy(&output.stderr).trim(),
        "This command works only on a Mac so far."
    );
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
#[test]
fn a_command_without_a_home_folder_prints_an_error_and_returns_1() {
    for command in [
        &["agent", "run"][..],
        &["agent", "install"],
        &["agent", "uninstall"],
        &["agent", "pair", "http://127.0.0.1:1", "WDJB-MJHT"],
        &["agent", "servers", "add", "1"],
        &["agent", "servers", "remove", "1"],
        &["status", "--line"],
    ] {
        // Without the full path of a home folder nothing is installed or changed.
        let output = program_in("relative").args(command).output().unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        assert_eq!(
            String::from_utf8_lossy(&output.stderr).trim(),
            "Could not find your home folder."
        );
    }
}

/// `agent run` and the list of ports, each in a home folder of its own.
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod background {
    use std::fs::{self, File};
    use std::io::Read;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Stdio};
    use std::thread::sleep;
    use std::time::{Duration, Instant};

    const WAITING: &str = "Another agent is running. Waiting for it to end.";

    /// Goes away at the end, also after a failure.
    struct Home(PathBuf);

    impl Home {
        fn new(test: &str) -> Self {
            let name = format!("t3th3r {test} {}", std::process::id());
            let home = Self(std::env::temp_dir().join(name));
            fs::create_dir_all(&home.0).unwrap();
            home
        }

        /// The path on a Mac and the path on Windows.
        fn path(&self, macos: &str, windows: &str) -> PathBuf {
            let path = if cfg!(windows) { windows } else { macos };
            self.0.join(path)
        }

        fn log(&self) -> PathBuf {
            self.path("Library/Logs/T3TH3R/agent.log", "T3TH3R/logs/agent.log")
        }

        /// What the log says, without the times.
        fn lines(&self) -> Vec<String> {
            let text = fs::read_to_string(self.log()).unwrap_or_default();
            let lines = text.lines().map(|line| line.split_once(' ').unwrap().1);
            lines.map(String::from).collect()
        }

        fn wait_for_lines(&self, count: usize) -> Vec<String> {
            let start = Instant::now();
            loop {
                let lines = self.lines();
                if lines.len() >= count {
                    assert_eq!(lines.len(), count, "{lines:?}");
                    return lines;
                }
                assert!(start.elapsed() < Duration::from_secs(30), "{lines:?}");
                sleep(Duration::from_millis(50));
            }
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct Agent {
        process: Child,
        stderr: PathBuf,
    }

    impl Agent {
        /// Its stderr goes into a file, because nobody can read a pipe with a time limit.
        fn start(home: &Path, stderr: &str) -> Self {
            let stderr = home.join(stderr);
            let process = super::program_in(home)
                .args(["agent", "run"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(File::create(&stderr).unwrap())
                .spawn()
                .unwrap();
            Self { process, stderr }
        }

        fn stderr(&self) -> String {
            fs::read_to_string(&self.stderr).unwrap()
        }

        /// Kills it, and gives what it wrote.
        fn kill(&mut self) -> String {
            self.process.kill().unwrap();
            self.process.wait().unwrap();
            let mut text = String::new();
            let stdout = self.process.stdout.as_mut().unwrap();
            stdout.read_to_string(&mut text).unwrap();
            text + &self.stderr()
        }

        /// The random ID in its `started` line.
        fn run_id(&self, started: &str) -> String {
            let fields: Vec<_> = started.split(' ').collect();
            let version = concat!("version=", env!("CARGO_PKG_VERSION"));
            assert_eq!(fields[..2], ["started", version]);
            assert_eq!(fields[3..], [format!("pid={}", self.process.id())]);
            fields[2].strip_prefix("run_id=").unwrap().into()
        }
    }

    impl Drop for Agent {
        fn drop(&mut self) {
            let _ = self.process.kill();
            let _ = self.process.wait();
        }
    }

    /// It asks no server.
    #[test]
    fn a_port_stays_on_the_list_until_somebody_removes_it() {
        let home = Home::new("ports");
        let say = |verb: &str, port: u16| {
            let mut command = super::program_in(&home.0);
            command.args(["agent", "servers", verb, &port.to_string()]);
            let output = command.output().unwrap();
            let text = |bytes| String::from_utf8(bytes).unwrap();
            let code = output.status.code().unwrap();
            (code, text(output.stdout), text(output.stderr))
        };
        let good = |text: &str| (0, format!("{text}\n"), String::new());
        let is_on = |port| {
            good(&format!(
                "Port {port} is on the list.\n\
                 A paired agent asks it from now on,\n\
                 for Ollama and LM Studio.\n\n\
                 See what answers there:\n  \
                 t3th3r agent servers {port}"
            ))
        };
        for port in 1..=8 {
            assert_eq!(say("add", port), is_on(port));
        }
        assert_eq!(say("add", 8), good("Port 8 is already on the list."));
        let full = "8 ports are on the list, and no more fit.\n\
                    Remove one first:\n  t3th3r agent servers remove PORT\n";
        assert_eq!(say("add", 9), (1, String::new(), full.into()));
        let gone = "Port 1 is no longer on the list.\n\
                    A paired agent stops asking it\nin a few seconds.";
        assert_eq!(say("remove", 1), good(gone));
        assert_eq!(say("remove", 1), good("Port 1 was not on the list."));
        assert_eq!(say("add", 9), is_on(9));
        let file = home.path(
            "Library/Application Support/T3TH3R/agent.ports",
            "T3TH3R/agent.ports",
        );
        let text = fs::read_to_string(file).unwrap();
        assert_eq!(text, "2\n3\n4\n5\n6\n7\n8\n9\n");

        // Only with LM Studio in this home folder is its port a usual one.
        assert_eq!(say("remove", 1234), good("Port 1234 was not on the list."));
        fs::create_dir(home.0.join(".lmstudio")).unwrap();
        let usual = "Port 1234 was not on the list.\n\
                     But it is a usual port, so a paired agent\n\
                     still asks it, only for LM Studio. To stop\n\
                     all questions, create the file\n\
                     agent.no-servers in the data folder.";
        assert_eq!(say("remove", 1234), good(usual));
    }

    #[test]
    fn a_second_agent_waits_and_takes_over_when_the_first_is_killed() {
        let home = Home::new("run");
        let mut first = Agent::start(&home.0, "first");
        let lines = home.wait_for_lines(1);
        let first_id = first.run_id(&lines[0]);

        let mut second = Agent::start(&home.0, "second");
        let start = Instant::now();
        while !second.stderr().ends_with('\n') {
            let lines = home.lines();
            assert!(start.elapsed() < Duration::from_secs(30), "{lines:?}");
            sleep(Duration::from_millis(50));
        }

        // The first one still samples, and only that one sees the pause.
        let pause = home.path(
            "Library/Application Support/T3TH3R/agent.pause",
            "T3TH3R/agent.pause",
        );
        fs::write(&pause, "").unwrap();
        assert_eq!(home.wait_for_lines(2)[1], "paused");
        fs::remove_file(&pause).unwrap();
        assert_eq!(home.wait_for_lines(3)[2], "resumed");

        assert_eq!(first.kill(), "");
        let lines = home.wait_for_lines(4);
        assert_ne!(second.run_id(&lines[3]), first_id);
        // It goes on, and says nothing more.
        sleep(Duration::from_millis(1_500));
        assert!(second.process.try_wait().unwrap().is_none());
        assert_eq!(home.lines(), lines);
        assert_eq!(second.kill().trim_end(), WAITING);
        assert_eq!(fs::metadata(pause.with_extension("lock")).unwrap().len(), 0);
    }
}
