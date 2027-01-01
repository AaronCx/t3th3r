//! `watch` and `status --line` in a terminal of their own, with a home folder of their own and an invented hub.
#![cfg(target_os = "macos")]

#[path = "terminal/pty.rs"]
mod pty;
#[path = "terminal/screen.rs"]
mod screen;

use pty::Pty;
use screen::{Screen, UNKNOWN};
use serde_json::{Value, json};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::ops::Deref;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::thread::{self, sleep};
use std::time::{Duration, Instant, SystemTime};

/// Example Mac, Example PC, Example Laptop and Example Desktop.
const DEVICES: &str = include_str!("../../hub/tests/fixtures/devices.json");
const WIDE: (usize, usize) = (80, 24);

/// Goes away at the end, also after a failure.
struct Home(PathBuf);

impl Home {
    fn new(test: &str) -> Self {
        let name = format!("t3th3r terminal {test} {}", std::process::id());
        let home = Self(std::env::temp_dir().join(name));
        fs::create_dir_all(home.data()).unwrap();
        home
    }

    fn data(&self) -> PathBuf {
        self.0.join("Library/Application Support/T3TH3R")
    }

    /// Nothing comes from the terminal in which the tests run.
    fn set(&self, mut command: Command) -> Command {
        command.env_clear().env("HOME", &self.0);
        command
            .env("TERM", "xterm-256color")
            .env("LANG", "en_US.UTF-8");
        command
    }

    fn command(&self, words: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_t3th3r"));
        command.args(words);
        self.set(command)
    }

    /// Runs a script with the program as `$0`.
    fn shell(&self, script: &str) -> Command {
        let mut command = Command::new("/bin/bash");
        command.args([
            "--norc",
            "--noprofile",
            "-c",
            script,
            env!("CARGO_BIN_EXE_t3th3r"),
        ]);
        self.set(command)
    }

    fn watch(&self, size: (usize, usize)) -> Pty {
        Pty::start(self.command(&["watch"]), size)
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Says always the same. It has the lock and the file of a real hub.
struct FakeHub {
    answers: Answers,
    _lock: File,
}

#[derive(Clone, Default)]
struct Answers {
    hangs: Arc<AtomicBool>,
    /// How often somebody asked for the machines.
    questions: Arc<AtomicUsize>,
    /// What it does with a question for a history. If it is not empty, the machines have the time of now.
    history: Arc<Mutex<&'static str>>,
    histories: Arc<AtomicUsize>,
    /// What it says about the machines, if it is not `DEVICES`.
    other: Arc<Mutex<Option<Value>>>,
}

impl Deref for FakeHub {
    type Target = Answers;

    fn deref(&self) -> &Answers {
        &self.answers
    }
}

impl FakeHub {
    fn start(home: &Home) -> Self {
        let lock = File::create(home.data().join("hub.lock")).unwrap();
        lock.lock().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let token = "a".repeat(64);
        let text = format!("{address}\n127.0.0.1\n{token}\n");
        fs::write(home.data().join("hub.viewer"), text).unwrap();
        let answers = Answers::default();
        let hub = Self {
            answers: answers.clone(),
            _lock: lock,
        };
        // Its connections end with the program that asks.
        thread::spawn(move || {
            for stream in listener.incoming() {
                let answers = answers.clone();
                thread::spawn(move || answers.serve(stream.unwrap()));
            }
        });
        hub
    }
}

impl Answers {
    fn serve(&self, stream: TcpStream) {
        let mut stream = BufReader::new(stream);
        let (mut line, mut path) = (String::new(), String::new());
        loop {
            line.clear();
            if !stream.read_line(&mut line).is_ok_and(|size| size > 0) {
                return;
            }
            if line.starts_with("GET ") {
                path.clone_from(&line);
            }
            // The last line of a question is empty.
            if line != "\r\n" {
                continue;
            }
            let (status, text) = match path.contains("/v1/history") {
                true => self.history(),
                false => (200, self.devices()),
            };
            let size = text.len();
            let answer = format!("HTTP/1.1 {status} \r\ncontent-length: {size}\r\n\r\n{text}");
            if stream.get_mut().write_all(answer.as_bytes()).is_err() {
                return;
            }
        }
    }

    fn devices(&self) -> String {
        self.questions.fetch_add(1, SeqCst);
        while self.hangs.load(SeqCst) {
            sleep(Duration::from_millis(20));
        }
        if let Some(other) = &*self.other.lock().unwrap() {
            return other.to_string();
        }
        if self.history.lock().unwrap().is_empty() {
            return DEVICES.into();
        }
        let mut all: Value = serde_json::from_str(DEVICES).unwrap();
        let old = all["now_ms"].as_u64().unwrap();
        all["now_ms"] = json!(now_ms());
        for device in all["devices"].as_array_mut().unwrap() {
            if let Some(seen) = device["last_seen_ms"].as_u64() {
                device["last_seen_ms"] = json!(now_ms() - (old - seen));
            }
        }
        all.to_string()
    }

    /// A processor that was busy all the time.
    fn history(&self) -> (u16, String) {
        self.histories.fetch_add(1, SeqCst);
        let mode = || *self.history.lock().unwrap();
        while mode() == "hangs" {
            sleep(Duration::from_millis(20));
        }
        match mode() {
            "good" => {}
            "broken" => return (200, "{\"device\": [".into()),
            "refused" => return (400, "{}".into()),
            "unauthorized" => return (401, "{}".into()),
            _ => return (404, "{}".into()),
        }
        let points: Vec<_> = (0..300).map(|second| json!([second, 100])).collect();
        let cpu = json!({
            "metric": "cpu_usage", "gpu": null, "sources": ["one"], "unit": "percent", "status": "measured",
            "pieces": [points],
        });
        let all = json!({
            "device": "", "from_ms": now_ms() - 300_000, "to_ms": now_ms(), "step_ms": 1_000, "series": [cpu],
            "breaks": [],
        });
        (200, all.to_string())
    }
}

fn now_ms() -> u64 {
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    now.unwrap().as_millis() as u64
}

/// Waits long enough also for a slow computer.
fn eventually(what: &str, mut is_so: impl FnMut() -> bool) {
    let start = Instant::now();
    while !is_so() {
        assert!(start.elapsed() < Duration::from_secs(60), "never {what}");
        sleep(Duration::from_millis(50));
    }
}

fn is_live(screen: &Screen) -> bool {
    let text = screen.text();
    screen.is_second && text.contains("● Live") && text.contains("Example Mac")
}

fn has(name: &str) -> impl Fn(&Screen) -> bool {
    move |screen| screen.text().contains(name)
}

/// Ends the program, and nothing of it stays in the terminal.
fn assert_end(view: &mut Pty, code: i32) {
    assert_eq!(view.end(), code);
    assert_eq!(view.rest(), "");
    view.assert_modes();
}

#[test]
fn the_view_shows_the_fleet_follows_the_window_and_ends() {
    let home = Home::new("view");
    let hub = FakeHub::start(&home);
    let mut view = home.watch(WIDE);
    view.until("live", is_live);
    assert!(view.screen.is_second && !view.screen.has_cursor);
    assert!(has("Example PC")(&view.screen));
    // Nothing of the old size stays.
    for size in [(45, 24), (120, 40), (38, 12), WIDE] {
        view.resize(size);
        view.until("in the new size", |screen| {
            is_live(screen) && !has(UNKNOWN)(screen)
        });
    }
    view.press("m");
    view.until("one machine", |screen| {
        let names = [
            "Example Mac",
            "Example PC",
            "Example Laptop",
            "Example Desktop",
        ];
        names.iter().filter(|name| has(name)(screen)).count() == 1
    });
    view.press("mmmm");
    view.until("all again", |screen| {
        has("Example PC")(screen) && is_live(screen)
    });
    view.press("?");
    view.until("explained", has(" Explain ─"));
    view.press("\u{1b}");
    view.until("closed", is_live);
    // One question each second, and a picture in which nothing is new is not written.
    let (start, before) = (Instant::now(), hub.questions.load(SeqCst));
    let pictures = view.screen.pictures;
    view.until("later", |_| hub.questions.load(SeqCst) >= before + 5);
    // The first question can have been late.
    assert!(start.elapsed() > Duration::from_secs(3));
    assert!(view.screen.pictures < pictures + 5);
    view.press("q");
    assert_end(&mut view, 0);
}

#[test]
fn each_end_gives_the_terminal_back() {
    let home = Home::new("ends");
    let _hub = FakeHub::start(&home);
    let end = |code, end: &dyn Fn(&mut Pty)| {
        let mut view = home.watch(WIDE);
        view.until("live", is_live);
        end(&mut view);
        assert_end(&mut view, code);
    };
    end(0, &|view| view.press("\u{3}"));
    for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        end(128 + signal, &|view| view.signal(signal));
    }
    // The window is closed, or ssh has lost its connection.
    let mut view = home.watch(WIDE);
    view.until("live", is_live);
    view.close();
    let code = view.end();
    assert!([1, 128 + libc::SIGHUP].contains(&code), "{code}");
}

/// A shell with jobs, as somebody has it. While somebody types a line, it has modes of its own, and those are not the
/// ones that have to come back.
#[test]
fn a_pause_gives_the_shell_its_terminal() {
    let home = Home::new("pause");
    let _hub = FakeHub::start(&home);
    let mut command = Command::new("/bin/bash");
    command.args(["--norc", "--noprofile", "-i"]);
    let mut command = home.set(command);
    command.env("PS1", "ready> ");
    let mut shell = Pty::start(command, WIDE);
    let start = format!("'{}' watch\n", env!("CARGO_BIN_EXE_t3th3r"));
    // Also a program that waits for the terminal can end.
    shell.press(&start);
    shell.until("live", is_live);
    shell.press("\u{1a}");
    shell.until_text("Stopped");
    shell.press("bg\n");
    until_jobs(&mut shell, "(tty output)");
    shell.press("kill %1\n");
    until_jobs(&mut shell, "Exit 143");
    shell.rest();
    // The same after a stop that it did not notice. The shell then writes on the second screen.
    shell.press(&start);
    shell.until("live", is_live);
    shell.bytes.clear();
    shell.screen.is_second = false;
    shell.signal_front(libc::SIGSTOP);
    shell.until_text("Stopped");
    shell.press("kill %1\n");
    until_jobs(&mut shell, "Exit 143");
    shell.rest();
    shell.press(&start);
    shell.until("live", is_live);
    for is_key in [true, false] {
        shell.bytes.clear();
        match is_key {
            true => shell.press("\u{1a}"),
            false => shell.signal_front(libc::SIGTSTP),
        }
        shell.until_text("Stopped");
        shell.rest();
        // In the background the program leaves the terminal alone.
        shell.press("bg\n");
        until_jobs(&mut shell, "(tty output)");
        shell.rest();
        shell.press("fg\n");
        shell.until("live again", is_live);
    }
    shell.bytes.clear();
    shell.press("q");
    shell.until_text("ready> ");
    shell.press("exit 7\n");
    assert_eq!(shell.end(), 7);
    shell.rest();
    shell.assert_modes();
}

/// Asks the shell about its programs until it says this.
fn until_jobs(shell: &mut Pty, text: &str) {
    let prompts = |shell: &Pty| shell.text().matches("ready> ").count();
    eventually(text, || {
        let before = prompts(shell);
        shell.press("jobs -l\n");
        eventually("a prompt", || {
            shell.read();
            prompts(shell) > before
        });
        shell.text().contains(text)
    });
}

/// The program can still be writing one when somebody changes the window. The next one wipes it.
#[test]
fn a_picture_for_the_old_window_leaves_nothing() {
    let mut screen = Screen::new(WIDE, true);
    screen.read(b"\x1b[?2026h\x1b[1;1Hold");
    screen.resize((45, 24));
    screen.read(b" rest\x1b[1;44Houtside\x1b[?2026l");
    assert!(!has("rest")(&screen) && !has("outside")(&screen));
    screen.read(whole((45, 24), "new").as_bytes());
    assert_eq!(screen.line(0).trim_end(), "new");
}

/// The program looks at the size for each picture, and hears later that somebody has changed it. Then it draws
/// everything a second time, and by then the window can have another size again.
#[test]
fn a_whole_picture_for_the_old_window_is_not_the_new_one() {
    for (old, new) in [(WIDE, (45, 24)), ((45, 24), WIDE)] {
        let mut screen = Screen::new(old, true);
        screen.resize(new);
        screen.read(whole(old, "old").as_bytes());
        assert!(has(UNKNOWN)(&screen), "{old:?} is not {new:?}");
        screen.read(whole(new, "new").as_bytes());
        assert!(!has(UNKNOWN)(&screen) && !has("old")(&screen));
        assert_eq!(screen.line(0).trim_end(), "new");
    }
}

/// A picture that wipes the window and has a letter for each cell, as the program sends it.
fn whole((columns, rows): (usize, usize), text: &str) -> String {
    let lines = (1..=rows).map(|y| format!("\u{1b}[{y};1H{text:columns$}"));
    let lines: String = lines.collect();
    format!("\u{1b}[?2026h\u{1b}[0m\u{1b}[2J{lines}\u{1b}[0m\u{1b}[?2026l")
}

/// Only a change of the window makes a letter outside of it possible.
#[test]
#[should_panic(expected = "nobody knows where")]
fn a_letter_outside_of_the_window_is_a_fault() {
    let mut screen = Screen::new((45, 24), true);
    screen.resize((45, 24));
    screen.read(whole((45, 24), "new").as_bytes());
    screen.read(b"\x1b[1;45Hab");
}

/// After a stop that nobody can catch, something else can stand on the screen.
#[test]
fn a_program_that_was_frozen_draws_everything_again() {
    let home = Home::new("frozen");
    let _hub = FakeHub::start(&home);
    let mut view = home.watch(WIDE);
    view.until("live", is_live);
    view.freeze();
    view.read();
    view.screen.resize(WIDE);
    view.signal(libc::SIGCONT);
    view.until("live again", |screen| {
        is_live(screen) && !has(UNKNOWN)(screen)
    });
    view.press("q");
    assert_end(&mut view, 0);
}

/// Somebody has updated the program of this computer, and the hub still runs with the old one.
#[test]
fn a_hub_from_before_the_model_servers_is_said_to_be_old() {
    let home = Home::new("old hub");
    let hub = FakeHub::start(&home);
    let mut all: Value = serde_json::from_str(DEVICES).unwrap();
    let mut forget = |place: &str| {
        let parts = all.pointer_mut(place).unwrap().as_object_mut().unwrap();
        assert!(parts.remove("servers").is_some());
    };
    forget("/totals");
    (0..4).for_each(|number| forget(&format!("/devices/{number}")));
    *hub.other.lock().unwrap() = Some(all);
    let mut view = home.watch((120, 40));
    view.until("live", is_live);
    let text = "─ this hub needs an update to show models ─";
    // The other two machines are off.
    assert_eq!(view.screen.text().matches(text).count(), 2);
    view.press("q");
    assert_end(&mut view, 0);
}

/// "Example Mac" has three programs, "Example PC" sends none, and the hub says the same each second.
#[test]
fn the_keys_order_hide_and_choose_the_programs() {
    let home = Home::new("programs");
    let _hub = FakeHub::start(&home);
    let mut view = home.watch((120, 40));
    let chosen = |name: &'static str| {
        move |screen: &Screen| {
            let text = screen.text();
            text.contains(&format!("│ ▶ {name} ")) && text.contains(&format!("╭─ {name} ─"))
        }
    };
    let names = ["Browser", "model-server", "Beispiel", "Töne", "example-"];
    let has_name = move |screen: &Screen| names.iter().any(|name| has(name)(screen));
    view.until("the largest by CPU", chosen("Example Browser"));
    assert!(has("▼ CPU")(&view.screen));
    view.press("s");
    view.until("the largest by memory", chosen("model-server"));
    assert!(has("▼ Memory")(&view.screen));
    view.press("s");
    view.until("by name", chosen("Beispiel für \"Töne\""));
    assert!(has("▲ Program")(&view.screen));
    // Both arrows, as a terminal sends them.
    view.press("\u{1b}[B\u{1b}[B");
    view.until("two further down", chosen("model-server"));
    view.press("\u{1b}[A");
    view.until("one up", chosen("Example Browser"));
    view.press("h");
    view.until("hidden", chosen("hidden"));
    assert!(!has_name(&view.screen) && has("h Show names")(&view.screen));
    view.resize((45, 42));
    view.until("hidden in a narrow window", has("│ hidden "));
    assert!(!has_name(&view.screen));
    view.resize((120, 40));
    view.press("h");
    view.until("visible, with the same choice", chosen("Example Browser"));
    // One machine alone has the names of its models too.
    view.press("m");
    view.until("its models", has("example-chat:8b"));
    view.press("h");
    view.until("hidden models", |screen| !has_name(screen));
    assert!(has("up to 32.8K")(&view.screen));
    view.press("h");
    view.until("visible models", has("example-chat:8b"));
    view.press("m");
    view.until(
        "without a list",
        has("Example PC does not send its programs."),
    );
    assert!(!has_name(&view.screen) && !has("s Sort")(&view.screen));
    view.press("q");
    assert_end(&mut view, 0);
}

/// Stands on each cell of the last row.
fn has_colors_of(ground: &'static str) -> impl Fn(&Screen) -> bool {
    move |screen| screen.is_second && screen.cells.last().unwrap().ground == ground
}

const T3TH3R: &str = "2;34;42;53";
const SOFT: &str = "2;32;32;32";
const DRACULA: &str = "2;52;54;65";
const DARK_MODERN: &str = "2;41;41;41";
const NIGHT_OWL: &str = "2;14;34;51";

#[test]
fn a_theme_changes_all_colors_and_the_next_start_has_it_too() {
    let home = Home::new("theme");
    let _hub = FakeHub::start(&home);
    let file = home.data().join("hub.scheme");
    let start = |words: &[&str]| {
        let mut command = home.command(&[&["watch"][..], words].concat());
        command.env("COLORTERM", "truecolor");
        Pty::start(command, WIDE)
    };
    let is_open = has(" Color theme ─");
    let mut view = start(&[]);
    view.until("live", is_live);
    assert!(has_colors_of(T3TH3R)(&view.screen) && !is_open(&view.screen));
    // Enter keeps something only while the list is open.
    view.press("\rt");
    view.until("the list", &is_open);
    assert!(!file.exists());
    // The numbers go on behind it.
    assert!(is_live(&view.screen) && has("▶ T3TH3R")(&view.screen));
    // Both arrows, as a terminal sends them, and then `t`.
    view.press("\u{1b}[B\u{1b}[Bt");
    view.until("the third one further", |screen| {
        has_colors_of(DRACULA)(screen) && has("▶ Dracula")(screen)
    });
    // Nothing of the old theme stays.
    let has_old = |screen: &Screen| {
        let old = [T3TH3R, "2;12;14;18", "2;22;26;34"];
        // The row of a theme has its own ground.
        let own = screen
            .cells
            .iter()
            .filter(|cell| old.contains(&&*cell.ground));
        own.count()
    };
    assert!(has_old(&view.screen) <= 38);
    view.press("\u{1b}");
    view.until("the old one", |screen| {
        has_colors_of(T3TH3R)(screen) && !is_open(screen)
    });
    assert!(!file.exists());
    view.press("tt");
    view.until("the next one", has_colors_of(SOFT));
    assert!(!file.exists());
    view.press("\r");
    view.until("closed", |screen| !is_open(screen));
    view.until("kept", |_| file.exists());
    assert_eq!(has_old(&view.screen), 0);
    // Another terminal begins with it, and what somebody chooses there changes nothing here.
    let mut other = start(&[]);
    other.until("the same", |screen| {
        is_live(screen) && has_colors_of(SOFT)(screen)
    });
    other.press("tt\r");
    let text = || fs::read_to_string(&file).unwrap();
    other.until("kept", |_| text() == "dark-modern\n");
    // The end with an open list keeps nothing.
    other.press("tt");
    other.until("Dracula", has_colors_of(DRACULA));
    other.press("q");
    assert_end(&mut other, 0);
    assert_eq!(text(), "dark-modern\n");
    // The last one counts.
    assert!(has_colors_of(SOFT)(&view.screen));
    view.press("t\r");
    view.until("kept again", |_| text() == "soft\n");
    view.press("q");
    assert_end(&mut view, 0);
    // Only for this start, also with the name as it stands in the list.
    for (name, ground) in [("dracula", DRACULA), ("Night Owl", NIGHT_OWL)] {
        let mut view = start(&["--scheme", name]);
        view.until("the one of the option", has_colors_of(ground));
        view.press("q");
        assert_end(&mut view, 0);
        assert_eq!(text(), "soft\n");
    }
    // Nobody knows this one.
    fs::write(&file, "\u{1b}[31mgone").unwrap();
    let mut view = start(&[]);
    view.until("the first one", has_colors_of(T3TH3R));
    view.press("t");
    view.until("the list", &is_open);
    view.press("tt");
    view.until("the third one", has_colors_of(DARK_MODERN));
    view.press("q");
    assert_end(&mut view, 0);
    let mut names: Vec<_> = fs::read_dir(home.data())
        .unwrap()
        .map(|file| file.unwrap().file_name())
        .collect();
    names.sort();
    assert_eq!(names, ["hub.lock", "hub.scheme", "hub.viewer"]);
}

#[test]
fn an_unknown_theme_is_a_mistake_and_all_names_help() {
    let home = Home::new("unknown theme");
    let output = |words: &[&str]| {
        let mut command = home.command(words);
        let output = command.stdin(Stdio::null()).output().unwrap();
        assert!(output.stdout.is_empty());
        (
            output.status.code(),
            String::from_utf8(output.stderr).unwrap(),
        )
    };
    let all = "There is no such color theme. These are: t3th3r, soft, dark-modern, dracula, night-owl, one-dark, \
               tokyo-night, gruvbox-dark, catppuccin-mocha, lime, light-modern, flexoki-light\n";
    for name in ["draculaa", "dracula soft", "", "\u{1b}[31m"] {
        let own = output(&["watch", "--scheme", name]);
        assert_eq!(own, (Some(2), all.into()), "{name:?}");
    }
    let (code, text) = output(&["watch", "--scheme"]);
    assert!(code == Some(2) && text.starts_with("Usage: "), "{text}");
}

/// Each answer wakes the view. Without that it would come with the next second.
#[test]
fn an_answer_is_shown_at_once() {
    let home = Home::new("at once");
    let hub = FakeHub::start(&home);
    // A slow computer needs more time, but not each time.
    eventually("at once", || {
        hub.hangs.store(true, SeqCst);
        let mut view = home.watch(WIDE);
        view.until("connecting", has("Connecting"));
        let start = Instant::now();
        hub.hangs.store(false, SeqCst);
        view.until("live", is_live);
        let is_fast = start.elapsed() < Duration::from_millis(500);
        view.press("q");
        assert_end(&mut view, 0);
        is_fast
    });
}

/// Over ssh, the three bytes of an arrow can come in two pieces.
#[test]
fn an_arrow_in_two_pieces_scrolls_and_closes_nothing() {
    let home = Home::new("pieces");
    let _hub = FakeHub::start(&home);
    eventually("in time", || {
        let mut view = home.watch(WIDE);
        view.until("live", is_live);
        view.press("?");
        view.until("explained", has(" 1–20 of "));
        let start = Instant::now();
        view.press("\u{1b}");
        // `sleep` can take much longer.
        while start.elapsed() < Duration::from_millis(10) {
            thread::yield_now();
        }
        view.press("[B");
        // If this computer was too slow, the first piece was the key Esc.
        let is_in_time = start.elapsed() < Duration::from_millis(40);
        if is_in_time {
            view.until("further down", |screen| {
                has(" Explain ─")(screen) && !has(" 1–20 of ")(screen)
            });
        }
        view.press("q");
        assert_end(&mut view, 0);
        is_in_time
    });
}

/// A picture for each of them would hold up the key that comes after them, also Ctrl-C.
#[test]
fn many_keys_at_once_make_only_one_picture() {
    let home = Home::new("many");
    let _hub = FakeHub::start(&home);
    let mut view = home.watch((200, 50));
    view.until("live", is_live);
    let start = Instant::now();
    view.press(&("x".repeat(10_000) + "?"));
    view.until("explained", has(" Explain ─"));
    let time = start.elapsed();
    // With all the pictures it was more than half a minute.
    assert!(time < Duration::from_secs(10), "{time:?}");
    view.press("q");
    assert_end(&mut view, 0);
}

/// A key in it would end the program, and the shell would run the lines behind it.
#[test]
fn a_pasted_text_is_no_key() {
    let home = Home::new("paste");
    let _hub = FakeHub::start(&home);
    let mut view = home.watch(WIDE);
    view.until("live", is_live);
    assert!(view.text().contains("\u{1b}[?2004h"));
    view.press("\u{1b}[200~q\nrm example\n\u{3}\u{1b}[20");
    sleep(Duration::from_millis(100));
    view.press("1~?");
    view.until("explained", has(" Explain ─"));
    // The end of this one never comes, and the answers of the hub in the meantime do not keep it open.
    for is_open in [false, true, false] {
        view.press("\u{1b}[200~q");
        sleep(Duration::from_secs(2));
        view.press("?");
        view.until("a key again", |screen| has(" Explain ─")(screen) == is_open);
    }
    view.press("q");
    assert_end(&mut view, 0);
}

#[test]
fn a_hub_that_hangs_holds_nobody_up() {
    let home = Home::new("hangs");
    // Without a hub.
    let mut view = home.watch(WIDE);
    view.until("without a hub", has("▲ "));
    let hub = FakeHub::start(&home);
    view.until("live", is_live);
    hub.hangs.store(true, SeqCst);
    // The old names stay.
    view.until("old", |screen| {
        has("◐ Reconnecting")(screen) && has("Example PC")(screen)
    });
    view.press("?");
    view.until("explained", has(" Explain ─"));
    view.press("?q");
    assert_end(&mut view, 0);
    // From the start.
    let mut view = home.watch(WIDE);
    view.until("no answer", has("▲ Hub unreachable"));
    hub.hangs.store(false, SeqCst);
    view.until("live", is_live);
    // While a question is open, which takes less than a second.
    hub.hangs.store(true, SeqCst);
    view.press("q");
    assert_end(&mut view, 0);
}

/// A graph can come late or not at all, and nobody waits for it.
#[test]
fn the_graphs_hold_no_number_up() {
    let home = Home::new("history");
    let hub = FakeHub::start(&home);
    // The four machines have graphs in a window of this size.
    let size = (120, 40);
    let is_full = has("▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇▇");
    for mode in [
        "hangs",
        "broken",
        "unauthorized",
        "refused",
        "missing",
        "good",
    ] {
        *hub.history.lock().unwrap() = mode;
        let asked = hub.histories.load(SeqCst);
        let mut view = home.watch(size);
        view.until("live", is_live);
        let (start, answered) = (Instant::now(), hub.questions.load(SeqCst));
        view.until("later", |screen| {
            let text = screen.text();
            // These two would say that the numbers wait.
            assert!(
                !text.contains("Hub unreachable") && !text.contains("Install"),
                "{mode}: {text}"
            );
            hub.questions.load(SeqCst) >= answered + 3
        });
        // One question each second, also on a computer that needs ten times as long.
        assert!(start.elapsed() < Duration::from_secs(30), "{mode}");
        view.until("a question for a graph", |_| {
            hub.histories.load(SeqCst) > asked
        });
        if mode == "refused" {
            view.until("a reason", has(" no graph ─"));
        }
        if mode == "hangs" {
            assert!(!is_full(&view.screen));
            // It asks again by itself.
            *hub.history.lock().unwrap() = "good";
        }
        if ["hangs", "good"].contains(&mode) {
            view.until("graphs", &is_full);
        }
        view.press("q");
        assert_end(&mut view, 0);
    }
}

/// A phone without a network takes nothing more. What is new then waits, and does not pile up.
#[test]
fn a_slow_line_gets_only_the_newest_picture() {
    let home = Home::new("slow");
    let hub = FakeHub::start(&home);
    // The shell stays, because the last program of a terminal would wait for a reader.
    let end = home.0.join("end");
    let script = format!("\"$0\" watch; echo $? > '{}'; read", end.display());
    let mut view = Pty::start(home.shell(&script), WIDE);
    view.until("live", is_live);
    // Larger than all sizes before, so that nothing of them stands outside.
    let last = (130, 45);
    view.screen.resize(last);
    let before = view.bytes.len();
    let sizes = [(120, 40), (60, 30), (100, 30)];
    for size in sizes.iter().cycle().take(40) {
        view.set_size(*size);
        sleep(Duration::from_millis(20));
    }
    let asked = hub.questions.load(SeqCst);
    eventually("asks", || hub.questions.load(SeqCst) >= asked + 2);
    view.set_size(last);
    view.until("the newest", |screen| {
        is_live(screen) && !has(UNKNOWN)(screen)
    });
    // One whole picture has less than 15 bytes for each cell.
    let new = view.bytes.len() - before;
    assert!(new < 3 * 130 * 45 * 15, "{new} bytes");
    // Nobody reads, and the program ends.
    for size in sizes {
        view.set_size(size);
        sleep(Duration::from_millis(20));
    }
    view.press("q");
    eventually("ends", || {
        fs::read_to_string(&end).is_ok_and(|text| text == "0\n")
    });
    view.press("\n");
    assert_eq!(view.end(), 0);
    assert_eq!(view.rest(), "\r\n");
    view.assert_modes();
}

#[test]
fn without_a_terminal_it_says_what_to_do() {
    const NO_TERMINAL: &str =
        "\"watch\" needs a terminal. For one line of text use: t3th3r status --line\n";
    let home = Home::new("no terminal");
    let mut command = home.command(&["watch"]);
    let output = command.stdin(Stdio::null()).output().unwrap();
    let text = String::from_utf8(output.stderr).unwrap();
    assert_eq!((output.status.code(), &*text), (Some(2), NO_TERMINAL));
    assert!(output.stdout.is_empty());
    // In a real one, but one side is something else, or it knows no codes.
    let no_terminal = NO_TERMINAL.replace('\n', "\r\n");
    for script in [
        r#""$0" watch | cat; exit ${PIPESTATUS[0]}"#,
        r#""$0" watch < /dev/null; exit $?"#,
        r#"TERM=dumb "$0" watch; exit $?"#,
        r#"TERM= "$0" watch; exit $?"#,
        r#"unset TERM; "$0" watch; exit $?"#,
    ] {
        let mut shell = Pty::start(home.shell(script), WIDE);
        assert_eq!(shell.end(), 2, "{script}");
        assert_eq!(shell.text(), no_terminal, "{script}");
        shell.assert_modes();
    }
    // Never on the first screen, where it would stay.
    let mut command = home.command(&["watch"]);
    command.env("HOME", "relative");
    let mut view = Pty::start(command, WIDE);
    assert_eq!(view.end(), 1);
    assert!(view.text().ends_with("\r\n") && !view.text().contains('\u{1b}'));
}

#[test]
fn a_terminal_gets_only_the_colors_that_it_has() {
    let home = Home::new("colors");
    let _hub = FakeHub::start(&home);
    let ground = "48;2;12;14;18";
    for (variables, expected) in [
        (&[][..], "48;5;233"),
        (&[("COLORTERM", "truecolor")], ground),
        (&[("COLORTERM", "24bit")], ground),
        (&[("COLORTERM", "yes")], "48;5;233"),
        (&[("COLORTERM", "truecolor"), ("NO_COLOR", "")], ground),
        (&[("COLORTERM", "truecolor"), ("NO_COLOR", "1")], ""),
    ] {
        let mut command = home.command(&["watch"]);
        command.envs(variables.iter().copied());
        let mut view = Pty::start(command, WIDE);
        view.until("live", is_live);
        let is_form = |code: &str| view.text().contains(code);
        assert!(is_form(expected), "{variables:?}");
        assert_eq!(is_form("8;2;"), expected == ground, "{variables:?}");
        assert_eq!(is_form("8;5;"), expected == "48;5;233", "{variables:?}");
        // Without colors there is nothing to choose.
        let has_key = has("t Theme")(&view.screen);
        assert_eq!(has_key, !expected.is_empty(), "{variables:?}");
        view.press("q");
        assert_end(&mut view, 0);
    }
}

/// Typed by hand, the line has the room of the window.
#[test]
fn a_status_line_is_as_wide_as_the_terminal() {
    let home = Home::new("line");
    let hub = FakeHub::start(&home);
    let line = |script: &str, columns| {
        let mut text = String::new();
        // The command waits for less than a second, and a slow computer can need longer for an answer.
        eventually("an answer", || {
            let mut shell = Pty::start(home.shell(script), (columns, 24));
            assert_eq!(shell.end(), 0);
            text = shell.text();
            !text.contains("does not answer")
        });
        // Without its codes.
        let parts = text.trim_end().split('\u{1b}').map(|part| {
            let is_code = part.starts_with('[');
            if is_code {
                part.split_once('m').unwrap().1
            } else {
                part
            }
        });
        parts.collect::<String>()
    };
    let wide = |room: u16| line(&format!("\"$0\" status --line --width {room} | cat"), 80);
    assert_ne!(wide(60), wide(100));
    assert_ne!(wide(160), wide(100));
    let own = r#""$0" status --line; exit $?"#;
    for columns in [60, 160] {
        assert_eq!(line(own, columns.into()), wide(columns), "{columns}");
    }
    // What somebody says comes first, and a pipe has no width.
    assert_eq!(
        line(r#""$0" status --line --width 60; exit $?"#, 160),
        wide(60)
    );
    assert_eq!(
        line(r#"COLUMNS=64 "$0" status --line; exit $?"#, 160),
        wide(60)
    );
    assert_eq!(line(r#""$0" status --line | cat"#, 160), wide(100));
    // A terminal that does not know its size.
    assert_eq!(line(own, 0), wide(100));
    // The number of the models has room as soon as there is no alert.
    assert!(!wide(100).contains("model"));
    let mut calm: Value = serde_json::from_str(DEVICES).unwrap();
    calm["alerts"] = json!([]);
    *hub.other.lock().unwrap() = Some(calm);
    let line = wide(100);
    assert!(line.starts_with("○ 2 not online  2 models  "), "{line}");
}
