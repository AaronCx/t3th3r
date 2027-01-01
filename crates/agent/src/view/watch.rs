//! `watch`: one thread asks the hub, and this one has the screen and the keys. So a hub that hangs holds no key up.

use super::ask::{Hub, Problem};
use super::cells::changes;
use super::colors::Colors;
use super::layout::{self, Arrows, Link, State, Uses};
use super::past::Past;
use super::programs::Sort;
use super::schemes::Scheme;
use super::terminal::{self, Event, Key, Terminal};
use super::words;
use crate::background::HUB;
use crate::background::files::{self, Files, Replacement};
use crate::background::pair::computer_name;
use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::process::ExitCode;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};
use std::{env, fs, thread};
use t3th3r_proto::api::Devices;

const NO_TERMINAL: &str =
    "\"watch\" needs a terminal. For one line of text use: t3th3r status --line";
const SECOND: Duration = Duration::from_secs(1);
/// So old the last answer is shown as if it were new. Nobody has to see an update of the hub.
const CALM: Duration = Duration::from_secs(5);
/// Older numbers are not shown.
const LONG: Duration = Duration::from_secs(60);
/// So long a history can take, and no question for one begins if there is less time than the second one before the next
/// numbers.
const HISTORY: Duration = Duration::from_millis(700);
const SHORT: Duration = Duration::from_millis(300);

type Answer = Result<Devices, Problem>;

/// With the name of a color theme, only for this start.
pub fn run(name: Option<&str>) -> ExitCode {
    let stop = |problem: &str, code: u8| {
        let _ = writeln!(io::stderr(), "{problem}");
        ExitCode::from(code)
    };
    // Also the name as it stands in the list.
    let own = name.map(|name| Scheme::of_id(&name.to_ascii_lowercase().replace(' ', "-")));
    if own == Some(None) {
        let all: Vec<_> = Scheme::all().map(Scheme::id).collect();
        let text = format!(
            "There is no such color theme. These are: {}",
            all.join(", ")
        );
        return stop(&text, 2);
    }
    let (files, terminal) = match start() {
        Ok(both) => both,
        Err((problem, code)) => return stop(problem, code),
    };
    let file = files.scheme.clone();
    let scheme = own.flatten().or_else(|| kept(&file));
    let scheme = scheme.unwrap_or(Scheme::FIRST);
    let (send, answers) = mpsc::channel();
    let past = Arc::new(Mutex::new(Past::default()));
    let own = past.clone();
    // Nobody waits for it. It ends with the program, also in the middle of a question.
    thread::spawn(move || ask(&files, &send, &own));
    ExitCode::from(show(terminal, &answers, &past, scheme, &file))
}

/// The theme that somebody has kept. Anything else in its place counts as none, also a large file or a pipe.
fn kept(file: &Path) -> Option<Scheme> {
    let about = fs::metadata(file).ok()?;
    if !about.is_file() || about.len() > 64 {
        return None;
    }
    Scheme::of_id(fs::read_to_string(file).ok()?.trim())
}

fn keep(file: &Path, scheme: Scheme) -> io::Result<()> {
    if let Some(folder) = file.parent() {
        files::create_folder(folder)?;
    }
    // Somebody can have this view in two terminals.
    Replacement::shared(file)?.finish(&format!("{}\n", scheme.id()))
}

/// Nobody has it while waiting for the hub.
fn lock(past: &Mutex<Past>) -> MutexGuard<'_, Past> {
    past.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Or a problem and the exit code.
fn start() -> Result<(Files, Terminal), (&'static str, u8)> {
    super::refuse_root().map_err(|problem| (problem, 1))?;
    const REFUSED: (&str, u8) = (NO_TERMINAL, 2);
    let is_dumb = matches!(&*env::var("TERM").unwrap_or_default(), "" | "dumb");
    if is_dumb || !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(REFUSED);
    }
    let files = Files::of_user(HUB).map_err(|problem| (problem, 1))?;
    Ok((files, Terminal::open().map_err(|_| REFUSED)?))
}

fn ask(files: &Files, answers: &Sender<Answer>, past: &Mutex<Past>) {
    terminal::block_signals();
    let mut hub = Hub::new(files);
    loop {
        let next = Instant::now() + SECOND;
        let answer = hub.devices();
        lock(past).hear(answer.as_ref().ok(), Instant::now());
        if answers.send(answer).is_err() {
            return;
        }
        terminal::wake();
        // The graphs get the time that is left, one machine after the other.
        while Instant::now() + SHORT < next {
            let Some(id) = lock(past).question() else {
                break;
            };
            let limit = next.saturating_duration_since(Instant::now());
            let answer = hub.history(&id, limit.min(HISTORY));
            let has_failed = answer.is_err();
            lock(past).hear_history(&id, answer);
            if has_failed {
                break;
            }
            terminal::wake();
        }
        thread::sleep(next.saturating_duration_since(Instant::now()));
    }
}

/// Gives the exit code. `file` is for the theme that somebody keeps.
fn show(
    mut terminal: Terminal,
    answers: &Receiver<Answer>,
    past: &Mutex<Past>,
    scheme: Scheme,
    file: &Path,
) -> u8 {
    let has = |name: &str| env::var_os(name).unwrap_or_default();
    // See https://no-color.org. The other variable is not a standard, and ssh does not send it.
    let colors = match has("COLORTERM") {
        _ if !has("NO_COLOR").is_empty() => Colors::None,
        text if text == "truecolor" || text == "24bit" => Colors::All,
        _ => Colors::Indexed,
    };
    let mut heard = Heard::new(Instant::now());
    let mut state = State {
        scheme: (colors != Colors::None).then_some(scheme),
        ..State::default()
    };
    let mut last = None;
    loop {
        let event = terminal.next(Instant::now() + SECOND);
        for answer in answers.try_iter() {
            heard.hear(answer, Instant::now());
        }
        match event {
            Event::End(code) => return code,
            Event::Key(key) => {
                let link = heard.link(Instant::now());
                let had_list = state.old_scheme.is_some();
                if press(&mut state, key, link, terminal.size()) {
                    return 0;
                }
                let has_list = state.old_scheme.is_some();
                if has_list && state.computer.is_empty() {
                    state.computer = words::name(&computer_name());
                }
                if let (Key::Enter, true, Some(scheme)) = (key, had_list, state.scheme) {
                    // Without a file it stays until the end.
                    let _ = keep(file, scheme);
                }
            }
            Event::Fresh => {
                last = None;
                heard.start = Instant::now();
            }
            Event::Look => {}
        }
        if !terminal.is_free() {
            continue;
        }
        let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
        let now_ms = now.map_or(0, |now| now.as_millis() as u64);
        let link = heard.link(Instant::now());
        go_on(&mut state, link, terminal.size());
        let picture = layout::draw(link, &lock(past), now_ms, terminal.size(), &state);
        let codes = changes(last.as_ref(), &picture, colors);
        if !codes.is_empty() {
            terminal.show(&codes);
        }
        last = Some(picture);
    }
}

/// The programs after an answer or a key.
fn go_on(state: &mut State, link: Link, size: (usize, usize)) {
    state.list = layout::list(link, state).or(state.list.take());
    match layout::uses(link, size, state).arrows {
        Arrows::Choice(room) if state.is_followed => follow(state, room),
        // The details are about the first row. Somebody can have scrolled in a window without details.
        Arrows::Choice(_) => state.scrolled = 0,
        _ => {}
    }
}

/// The list stands still, and scrolls only as far as the chosen row needs. So many rows are visible.
fn follow(state: &mut State, room: usize) {
    if let Some(list) = state.list.as_ref().filter(|list| list.is_there) {
        let last = list.rows.len().saturating_sub(room);
        let least = (list.place + 1).saturating_sub(room);
        state.scrolled = state.scrolled.min(last).min(list.place).max(least);
    }
}

/// Does what a key says. True for the end.
fn press(state: &mut State, key: Key, link: Link, size: (usize, usize)) -> bool {
    let Uses {
        can_sort,
        can_hide,
        arrows,
    } = layout::uses(link, size, state);
    let letter = match key {
        Key::Letter(letter) => letter.to_ascii_lowercase(),
        _ => '\0',
    };
    if state.old_scheme.is_some() {
        choose(state, key, letter);
        return letter == 'q';
    }
    match (letter, state.explained) {
        ('q', _) => return true,
        ('m', None) if link.is_known() => {
            let devices = link.devices().map_or(&[][..], |all| &all.devices);
            let mut ids = devices.iter().map(|device| &device.id);
            // After the last one come all again.
            state.machine = match &state.machine {
                Some(old) if devices.iter().any(|device| device.id == *old) => {
                    ids.skip_while(|id| *id != old).nth(1).cloned()
                }
                _ if devices.len() > 1 => ids.next().cloned(),
                _ => None,
            };
            state.scrolled = 0;
            // The details are about a program of this machine.
            let program = state.list.as_ref().and_then(|list| list.program.as_ref());
            let is_own = |own: &String| program.is_none_or(|program| program.device == *own);
            if !state.machine.as_ref().is_none_or(is_own) {
                state.list = None;
            }
        }
        ('s', None) if can_sort => {
            let now = layout::list(link, state).map_or(state.sort, |list| list.sort);
            state.sort = now.next(state.is_hidden);
            begin_order(state);
        }
        ('h', None) if can_hide => {
            state.is_hidden = !state.is_hidden;
            if state.sort == Sort::Name {
                begin_order(state);
            }
        }
        // The list of the themes opens. Without colors there is none.
        ('t', None) => state.old_scheme = state.scheme,
        ('?', None) => state.explained = Some(0),
        ('?', Some(_)) => state.explained = None,
        (_, Some(_)) if key == Key::Esc => state.explained = None,
        _ if key == Key::Up || key == Key::Down => {
            arrow(state, key == Key::Down, arrows, link, size)
        }
        _ => {}
    }
    false
}

/// A key while the list of the themes is open. The whole view has the colors of each one at once.
fn choose(state: &mut State, key: Key, letter: char) {
    let now = state.scheme.unwrap_or(Scheme::FIRST);
    match key {
        Key::Up => state.scheme = Some(now.step(-1)),
        Key::Down => state.scheme = Some(now.step(1)),
        _ if letter == 't' => state.scheme = Some(now.next()),
        Key::Enter => state.old_scheme = None,
        Key::Esc => state.scheme = state.old_scheme.take(),
        _ => {}
    }
}

/// Somebody wants to see the first rows of a new order. The first program is chosen again, if nobody has chosen another
/// one.
fn begin_order(state: &mut State) {
    (state.scrolled, state.is_followed) = (0, false);
    state.list = state.list.take().filter(|list| list.is_picked);
}

fn arrow(state: &mut State, is_down: bool, arrows: Arrows, link: Link, size: (usize, usize)) {
    let after = |line: usize, step: usize, last: usize| match is_down {
        true => (line + step).min(last),
        false => line.min(last).saturating_sub(step),
    };
    match arrows {
        Arrows::Explanation(last) => {
            let line = state.explained.unwrap_or(0);
            state.explained = Some(after(line, layout::step(size), last));
            return;
        }
        Arrows::Machines(last) | Arrows::Programs(last) => {
            state.scrolled = after(state.scrolled, 1, last);
        }
        Arrows::Nothing => state.scrolled = 0,
        Arrows::Choice(room) => {
            state.list = layout::list(link, state);
            if let Some(list) = &mut state.list {
                list.step(is_down);
            }
            state.is_followed = true;
            follow(state, room);
        }
    }
    state.moved_ms = link.devices().map(|all| all.now_ms);
}

/// What the hub has said. The times are those of a clock that nobody sets and that stands still while the computer
/// sleeps, so nothing is old after that.
struct Heard {
    /// Or the end of a pause, in which nobody asked.
    start: Instant,
    last: Option<(Instant, Devices)>,
    /// Since the last answer.
    problem: Option<Problem>,
}

impl Heard {
    fn new(start: Instant) -> Self {
        Self {
            start,
            last: None,
            problem: None,
        }
    }

    fn hear(&mut self, answer: Answer, now: Instant) {
        match answer {
            Ok(devices) => (self.last, self.problem) = (Some((now, devices)), None),
            Err(problem) => self.problem = Some(problem),
        }
    }

    fn link(&self, now: Instant) -> Link<'_> {
        let is_early = now.saturating_duration_since(self.start) < SECOND;
        let Some((time, devices)) = &self.last else {
            return match self.problem {
                None if is_early => Link::Connecting,
                problem => Link::Gone(problem.unwrap_or(Problem::NoAnswer), None),
            };
        };
        let age = now.saturating_duration_since(*time);
        match self.problem {
            _ if age < CALM => Link::Live(devices),
            // It will not go away by itself.
            Some(problem @ Problem::OtherVersion) => Link::Gone(problem, Some(devices)),
            _ if age < LONG => Link::Reconnecting(devices),
            None if is_early => Link::Reconnecting(devices),
            problem => Link::Gone(problem.unwrap_or(Problem::NoAnswer), Some(devices)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::screen::Screen;
    use super::*;
    use crate::background::client::tests::{Answer as Reply, FakeHub, answer};
    use crate::background::files::tests::TestHome;
    use crate::background::lock as hold;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::PermissionsExt;

    const DEVICES: &str = include_str!("../../../hub/tests/fixtures/devices.json");

    fn devices() -> Devices {
        serde_json::from_str(DEVICES).unwrap()
    }

    fn name(link: Link) -> String {
        let has = if link.devices().is_some() {
            ""
        } else {
            " alone"
        };
        match link {
            Link::Connecting => "connecting".into(),
            Link::Live(_) => "live".into(),
            Link::Reconnecting(_) => "reconnecting".into(),
            Link::Gone(problem, _) => format!("{problem:?}{has}"),
        }
    }

    #[test]
    fn a_silent_hub_is_calm_then_old_then_gone() {
        let start = Instant::now();
        let after = |ms| start + Duration::from_millis(ms);
        let mut heard = Heard::new(start);
        assert_eq!(name(heard.link(start)), "connecting");
        assert_eq!(name(heard.link(after(999))), "connecting");
        assert_eq!(name(heard.link(after(1_000))), "NoAnswer alone");
        // The first problem is shown at once.
        heard.hear(Err(Problem::NoHub), start);
        assert_eq!(name(heard.link(start)), "NoHub alone");
        for (problem, late, gone) in [
            (Problem::NotRunning, "reconnecting", "NotRunning"),
            (Problem::NoAnswer, "reconnecting", "NoAnswer"),
            (Problem::OtherVersion, "OtherVersion", "OtherVersion"),
        ] {
            heard.hear(Ok(devices()), start);
            heard.hear(Err(problem), after(1_000));
            for (ms, expected) in [
                (4_999, "live"),
                (5_000, late),
                (59_999, late),
                (60_000, gone),
                (90_000_000, gone),
            ] {
                assert_eq!(name(heard.link(after(ms))), expected, "{ms} ms");
            }
        }
        // It comes back by itself.
        heard.hear(Ok(devices()), after(90_000_000));
        assert_eq!(name(heard.link(after(90_000_100))), "live");
        // After a long pause it is not gone before somebody has asked.
        heard.start = after(100_000_000);
        assert_eq!(name(heard.link(after(100_000_999))), "reconnecting");
        assert_eq!(name(heard.link(after(100_001_000))), "NoAnswer");
        heard.hear(Err(Problem::NotRunning), after(100_000_100));
        assert_eq!(name(heard.link(after(100_000_100))), "NotRunning");
    }

    /// Each picture needs the past too, so the view would stand still as long as the hub needs for a history.
    #[test]
    fn nobody_holds_the_past_while_the_hub_looks_for_it() {
        let home = TestHome::new("past");
        let files = Files::new(HUB, &home.0);
        let _hub = hold(HUB, &files).unwrap();
        let past = Arc::new(Mutex::new(Past::default()));
        let (send, answers) = mpsc::channel();
        let (say, said) = mpsc::channel();
        let (own, mut answers, mut left) = (past.clone(), Some(answers), 9);
        let hub = FakeHub::start(move |request| {
            let is_history = request.head.contains("/v1/history?");
            if is_history {
                let _ = say.send(own.try_lock().is_ok());
            }
            left -= 1;
            if is_history || left == 0 {
                // The thread that asks ends when nobody wants its next answer.
                drop(answers.take());
            }
            Reply::Bytes(answer(200, if is_history { "{}" } else { DEVICES }))
        });
        let text = format!("{}\n127.0.0.1\n{}\n", hub.address, "a".repeat(64));
        fs::write(&files.viewer, text).unwrap();
        // It blocks the signals of its thread.
        thread::scope(|threads| {
            threads.spawn(|| ask(&files, &send, &past));
        });
        let said: Vec<_> = said.try_iter().collect();
        assert!(!said.is_empty() && said.iter().all(|is_free| *is_free));
    }

    /// The theme of the view, and whether the list is open.
    fn after(state: &mut State, key: Key) -> (&'static str, bool) {
        assert!(!press(state, key, Link::Connecting, (80, 24)));
        (
            state.scheme.map_or("", Scheme::name),
            state.old_scheme.is_some(),
        )
    }

    #[test]
    fn t_opens_the_list_of_the_themes_and_goes_through_it() {
        let mut state = State {
            scheme: Some(Scheme::FIRST),
            ..State::default()
        };
        // Not behind the explanation, and also with Caps Lock.
        for key in ['?', 't', '?'] {
            assert_eq!(after(&mut state, Key::Letter(key)), ("T3TH3R", false));
        }
        for (key, name, is_open) in [
            (Key::Letter('T'), "T3TH3R", true),
            // The first one and the last one are the ends for the arrows, and `t` begins again.
            (Key::Up, "T3TH3R", true),
            (Key::Down, "Soft", true),
            (Key::Letter('t'), "Dark Modern", true),
            (Key::Up, "Soft", true),
            // These belong to what is behind the list.
            (Key::Letter('m'), "Soft", true),
            (Key::Letter('?'), "Soft", true),
            (Key::Esc, "T3TH3R", false),
            (Key::Letter('t'), "T3TH3R", true),
            (Key::Down, "Soft", true),
            (Key::Enter, "Soft", false),
            // Without the list these two do nothing.
            (Key::Esc, "Soft", false),
            (Key::Enter, "Soft", false),
            (Key::Letter('t'), "Soft", true),
            (Key::Letter('t'), "Dark Modern", true),
            (Key::Esc, "Soft", false),
        ] {
            assert_eq!(after(&mut state, key), (name, is_open), "{key:?}");
        }
        assert!(state.machine.is_none() && state.explained.is_none());
        after(&mut state, Key::Letter('t'));
        for _ in 0..20 {
            after(&mut state, Key::Down);
        }
        assert_eq!(after(&mut state, Key::Down), ("Flexoki Light", true));
        assert_eq!(after(&mut state, Key::Letter('t')), ("T3TH3R", true));
        assert!(press(
            &mut state,
            Key::Letter('q'),
            Link::Connecting,
            (80, 24)
        ));
        // A terminal without colors has no list.
        assert_eq!(after(&mut State::default(), Key::Letter('t')), ("", false));
    }

    #[test]
    fn a_theme_is_kept_for_the_next_start() {
        let home = TestHome::new("scheme");
        // The first one also makes the folder.
        let file = home.0.join("data/hub.scheme");
        assert_eq!(kept(&file), None);
        for one in Scheme::all() {
            keep(&file, one).unwrap();
            assert_eq!(kept(&file), Some(one));
        }
        let mode = fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let folder = || fs::read_dir(file.parent().unwrap()).unwrap().count();
        assert_eq!(folder(), 1);
        // Another terminal, with another file until its end, writes at the same moment. The last one counts.
        let other = Replacement::new(&file).unwrap();
        keep(&file, Scheme::FIRST).unwrap();
        other.finish("lime").unwrap();
        assert_eq!(kept(&file).map(Scheme::name), Some("Lime"));
        // Another program or somebody has written it.
        for (text, expected) in [
            ("dracula", Some("Dracula")),
            (" night-owl\r\n", Some("Night Owl")),
            ("", None),
            ("Dracula", None),
            ("dracula soft", None),
            ("\0\u{1b}[31m", None),
        ] {
            fs::write(&file, text).unwrap();
            assert_eq!(kept(&file).map(Scheme::name), expected, "{text:?}");
        }
        fs::write(&file, [0xFF, 0xFE]).unwrap();
        assert_eq!(kept(&file), None);
        // Nobody waits for a large file or a pipe before the first picture.
        fs::write(&file, format!("dracula{}", " ".repeat(99))).unwrap();
        assert_eq!(kept(&file), None);
        let (pipe, mut other_end) = io::pipe().unwrap();
        other_end.write_all(b"dracula").unwrap();
        drop(other_end);
        let pipe = format!("/dev/fd/{}", pipe.as_raw_fd());
        assert_eq!(kept(Path::new(&pipe)), None);
        // Nobody can write there, and nothing stays.
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
        assert!(keep(&file, Scheme::FIRST).is_err());
        assert_eq!((kept(&file), folder()), (None, 1));
    }

    #[test]
    fn m_goes_through_the_machines_and_back_to_all() {
        let mut all = devices();
        let ids: Vec<_> = all.devices.iter().map(|device| device.id.clone()).collect();
        let mut state = State::default();
        let mut after = |link: Link, key| {
            assert!(!press(&mut state, Key::Letter(key), link, (80, 24)));
            state.machine.clone()
        };
        for id in &ids {
            assert_eq!(after(Link::Live(&all), 'm').as_ref(), Some(id));
        }
        assert_eq!(after(Link::Live(&all), 'm'), None);
        // Not behind the explanation, and also with Caps Lock.
        after(Link::Live(&all), '?');
        assert_eq!(after(Link::Live(&all), 'm'), None);
        after(Link::Live(&all), '?');
        assert_eq!(after(Link::Live(&all), 'M').as_ref(), Some(&ids[0]));
        // The hub has forgotten this one.
        all.devices.remove(0);
        assert_eq!(after(Link::Live(&all), 'm').as_ref(), Some(&ids[1]));
        all.devices.truncate(1);
        assert_eq!(after(Link::Live(&all), 'm'), None);
        assert_eq!(after(Link::Live(&all), 'm'), None);
        assert_eq!(after(Link::Connecting, 'm'), None);
        // While nothing is known there is nothing to choose.
        let all = devices();
        let gone = Link::Gone(Problem::NotRunning, Some(&all));
        assert_eq!(after(gone, 'm'), None);
        after(Link::Live(&all), 'm');
        assert_eq!(after(gone, 'm').as_ref(), Some(&ids[0]));
    }

    #[test]
    fn the_arrows_scroll_a_list_without_room() {
        let mut all = devices();
        for _ in 0..4 {
            all.devices.extend(devices().devices);
        }
        let Arrows::Machines(last) =
            layout::uses(Link::Live(&all), (45, 12), &State::default()).arrows
        else {
            panic!("nothing to scroll");
        };
        assert!(last > 1);
        let mut state = State::default();
        let mut press = |key, size| {
            assert!(!super::press(&mut state, key, Link::Live(&all), size));
            state.scrolled
        };
        assert_eq!(press(Key::Up, (45, 12)), 0);
        assert_eq!(press(Key::Down, (45, 12)), 1);
        for _ in 0..last + 5 {
            press(Key::Down, (45, 12));
        }
        assert_eq!(press(Key::Down, (45, 12)), last);
        assert_eq!(press(Key::Up, (45, 12)), last - 1);
        // All of them have room.
        assert_eq!(press(Key::Down, (120, 60)), 0);
    }

    /// The first machine has these programs with their CPU usage, and the others have none.
    fn running(after_ms: u64, programs: &[(&str, f64)]) -> Devices {
        let mut all = devices();
        all.now_ms += after_ms;
        for one in &mut all.devices {
            one.programs = None;
        }
        let row = |(name, cpu): &(&str, f64)| serde_json::json!({"name": name, "cpu_percent": cpu, "memory_bytes": 0});
        let own = serde_json::json!({
            "status": "measured", "source": "example", "scope": "machine", "age_ms": 600, "window_ms": 5_000,
            "by_cpu": programs.iter().map(row).collect::<Vec<_>>(), "by_memory": [],
        });
        all.devices[0].programs = Some(serde_json::from_value(own).unwrap());
        all
    }

    /// An answer of the hub, and the order of the programs then. The chosen one has a sign.
    fn order(state: &mut State, all: &Devices) -> String {
        order_in(state, all, WIDE)
    }

    fn order_in(state: &mut State, all: &Devices, size: (usize, usize)) -> String {
        go_on(state, Link::Live(all), size);
        let list = state.list.as_ref().unwrap();
        let rows = list.rows.iter().enumerate();
        let rows = rows.map(|(place, row)| match list.is_there && place == list.place {
            true => format!(">{}", row.label),
            false => row.label.clone(),
        });
        rows.collect::<Vec<_>>().join(" ")
    }

    const WIDE: (usize, usize) = (120, 60);

    fn wide(state: &mut State, key: Key, all: &Devices) {
        assert!(!press(state, key, Link::Live(all), WIDE));
    }

    /// Somebody reads a row, or goes to it. It does not run away.
    #[test]
    fn the_order_waits_and_the_choice_stays() {
        let mut state = State::default();
        let first = [("a", 9.0), ("b", 8.0), ("c", 7.0)];
        let second = [("c", 30.0), ("a", 20.0), ("b", 1.0)];
        assert_eq!(order(&mut state, &running(0, &first)), ">a b c");
        // A new order at most every 5 seconds.
        assert_eq!(order(&mut state, &running(4_999, &second)), ">a b c");
        assert_eq!(order(&mut state, &running(5_000, &second)), "c >a b");
        // For 5 seconds after an arrow there is none.
        let all = running(9_000, &second);
        wide(&mut state, Key::Down, &all);
        assert_eq!(order(&mut state, &all), "c a >b");
        assert_eq!(order(&mut state, &running(14_000, &first)), "c a >b");
        assert_eq!(order(&mut state, &running(14_001, &first)), "a >b c");
        // The last row and the first one are the ends.
        let all = running(14_001, &first);
        for (key, expected) in [
            (Key::Down, "a b >c"),
            (Key::Down, "a b >c"),
            (Key::Up, "a >b c"),
            (Key::Up, ">a b c"),
            (Key::Up, ">a b c"),
            (Key::Down, "a >b c"),
        ] {
            wide(&mut state, key, &all);
            assert_eq!(order(&mut state, &all), expected);
        }
        // It leaves the list, and no other one is taken for it until the next arrow.
        let left = [("a", 9.0), ("c", 7.0), ("d", 6.0)];
        assert_eq!(order(&mut state, &running(20_000, &left)), "a c d");
        assert_eq!(
            state.list.as_ref().unwrap().program.as_ref().unwrap().name,
            "b"
        );
        // It can come back.
        assert_eq!(order(&mut state, &running(26_000, &first)), "a >b c");
        let all = running(32_000, &left);
        assert_eq!(order(&mut state, &all), "a c d");
        wide(&mut state, Key::Down, &all);
        assert_eq!(order(&mut state, &all), "a >c d");
    }

    /// Nothing runs away from somebody who reads, and `s` begins with the largest.
    #[test]
    fn the_list_moves_only_as_far_as_the_choice_needs() {
        const LOW: (usize, usize) = (120, 40);
        // 20 programs, with this one at this place.
        let with = |seconds: u64, name: &str, place: usize| {
            let mut names: Vec<_> = ('a'..='t').map(String::from).collect();
            names.retain(|own| own != name);
            names.insert(place, name.into());
            let rows = names.iter().zip(1..);
            let rows: Vec<_> = rows
                .map(|(name, place)| (&**name, 90.0 - f64::from(place)))
                .collect();
            running(seconds * 1_000, &rows)
        };
        // Which rows somebody sees after this answer.
        let after = |state: &mut State, all: &Devices| {
            order_in(state, all, LOW);
            let grid = layout::draw(Link::Live(all), &Past::default(), all.now_ms, LOW, state);
            let mut screen = Screen::new(LOW, true);
            screen.read(changes(None, &grid, Colors::None).as_bytes());
            let text = screen.text();
            let (rows, _) = text.split_once(" of 20 ").expect("a whole list");
            rows.rsplit(' ').next().unwrap().to_string()
        };
        let press = |state: &mut State, key, all: &Devices| {
            assert!(!press(state, key, Link::Live(all), LOW));
        };
        // Nobody has chosen the first one.
        let mut state = State::default();
        assert_eq!(after(&mut state, &with(0, "a", 0)), "1–7");
        assert_eq!(after(&mut state, &with(6, "a", 12)), "1–7");

        let mut state = State::default();
        let all = with(0, "c", 2);
        after(&mut state, &all);
        press(&mut state, Key::Down, &all);
        press(&mut state, Key::Down, &all);
        for (seconds, place, rows) in [
            (0, 2, "1–7"),
            (6, 5, "1–7"),
            (12, 6, "1–7"),
            (18, 9, "4–10"),
            (24, 3, "4–10"),
            (30, 1, "2–8"),
            (36, 15, "10–16"),
        ] {
            let own = after(&mut state, &with(seconds, "c", place));
            assert_eq!(own, rows, "{seconds} s");
        }
        // The details keep the choice, and its row is further down.
        press(&mut state, Key::Letter('s'), &with(36, "c", 15));
        for (seconds, place) in [(36, 15), (42, 14), (48, 16)] {
            let own = after(&mut state, &with(seconds, "c", place));
            assert_eq!(own, "1–7", "{seconds} s");
            let list = state.list.as_ref().unwrap();
            assert!(list.is_picked && list.place == place);
        }
        // An arrow goes on from there.
        press(&mut state, Key::Down, &with(48, "c", 16));
        assert_eq!(after(&mut state, &with(48, "c", 16)), "12–18");
        press(&mut state, Key::Up, &with(48, "c", 16));
        assert_eq!(after(&mut state, &with(48, "c", 16)), "12–18");
    }

    /// A machine can send its models and no programs.
    #[test]
    fn h_hides_the_models_also_without_a_program() {
        let mut all = devices();
        for one in &mut all.devices {
            one.programs = None;
        }
        // In the smaller window nothing has a name.
        for (size, hides) in [((45, 40), true), ((45, 16), false)] {
            let mut state = State::default();
            for (letter, is_hidden) in [('s', false), ('h', hides), ('s', hides), ('h', false)] {
                press(&mut state, Key::Letter(letter), Link::Live(&all), size);
                assert_eq!(state.is_hidden, is_hidden, "{letter} in {size:?}");
                assert_eq!(state.sort, Sort::default());
            }
        }
    }

    #[test]
    fn s_and_h_change_the_order_and_the_names() {
        let all = running(0, &[("c", 9.0), ("a", 9.0), ("b", 30.0)]);
        let mut state = State::default();
        assert_eq!(order(&mut state, &all), ">b a c");
        let mut after = |key| {
            wide(&mut state, Key::Letter(key), &all);
            let rows = order(&mut state, &all);
            (state.list.as_ref().unwrap().sort, rows)
        };
        // While nobody has chosen one it is the first one.
        assert_eq!(after('s'), (Sort::Memory, ">b a c".into()));
        assert_eq!(after('S'), (Sort::Name, ">a b c".into()));
        // Nobody sees an order by name then.
        assert_eq!(after('h'), (Sort::Cpu, ">hidden hidden hidden".into()));
        assert_eq!(after('s'), (Sort::Memory, ">hidden hidden hidden".into()));
        assert_eq!(after('s'), (Sort::Cpu, ">hidden hidden hidden".into()));
        assert_eq!(after('H'), (Sort::Cpu, ">b a c".into()));
        // A choice moves with its row.
        wide(&mut state, Key::Down, &all);
        for expected in ["b >a c", ">a b c", "b >a c"] {
            wide(&mut state, Key::Letter('s'), &all);
            assert_eq!(order(&mut state, &all), expected);
        }
    }

    /// Not behind the explanation, not without a program, and not while the hub is gone.
    #[test]
    fn s_and_h_do_nothing_without_a_program() {
        let all = running(0, &[("a", 9.0)]);
        let none = devices();
        let mut none = Devices {
            devices: none.devices[2..].to_vec(),
            ..none
        };
        none.devices.truncate(1);
        let gone = Link::Gone(Problem::NotRunning, Some(&all));
        for (link, size, explained) in [
            (Link::Live(&all), WIDE, Some(0)),
            // All lines are for the machines.
            (Link::Live(&all), (45, 12), None),
            (Link::Live(&none), WIDE, None),
            (Link::Connecting, WIDE, None),
            (gone, WIDE, None),
        ] {
            let mut state = State {
                explained,
                ..State::default()
            };
            for key in ['s', 'h'] {
                press(&mut state, Key::Letter(key), link, size);
            }
            assert!((state.sort, state.is_hidden) == (Sort::Cpu, false));
        }
    }

    /// The details beside a machine are about a program of it.
    #[test]
    fn m_keeps_only_a_choice_of_that_machine() {
        let mut all = running(0, &[("a", 9.0), ("b", 8.0)]);
        all.devices[1].programs = running(0, &[("c", 7.0), ("d", 6.0)]).devices[0]
            .programs
            .clone();
        let mut state = State::default();
        order(&mut state, &all);
        wide(&mut state, Key::Down, &all);
        assert_eq!(order(&mut state, &all), "a >b c d");
        for expected in ["a >b", ">c d"] {
            wide(&mut state, Key::Letter('m'), &all);
            assert_eq!(order(&mut state, &all), expected);
        }
    }

    /// Without the details nothing is chosen, and the arrows show more rows.
    #[test]
    fn the_arrows_scroll_the_programs_in_a_narrow_window() {
        let all = running(
            0,
            &["a", "b", "c", "d", "e", "f", "g", "h", "i"].map(|name| (name, 9.0)),
        );
        let (link, small) = (Link::Live(&all), (45, 30));
        let Arrows::Programs(last) = layout::uses(link, small, &State::default()).arrows else {
            panic!("nothing to scroll");
        };
        let mut state = State::default();
        for expected in (1..=last).chain([last, last]) {
            press(&mut state, Key::Down, link, small);
            assert_eq!(state.scrolled, expected);
        }
        assert!(state.list.is_none() && state.moved_ms == Some(all.now_ms));
        press(&mut state, Key::Up, link, small);
        assert_eq!(state.scrolled, last - 1);
        // Another order begins with its first row.
        press(&mut state, Key::Letter('s'), link, small);
        assert_eq!(state.scrolled, 0);
    }

    /// Someone unfolds a phone or makes the window larger. The details are about a row that is visible.
    #[test]
    fn a_larger_window_shows_the_row_of_its_details() {
        let names: Vec<_> = ('a'..='t').map(String::from).collect();
        let rows: Vec<_> = names.iter().map(|name| (&**name, 9.0)).collect();
        let all = running(0, &rows);
        let (link, small, large) = (Link::Live(&all), (80, 24), (120, 40));
        let mut state = State::default();
        for _ in 0..6 {
            press(&mut state, Key::Down, link, small);
            go_on(&mut state, link, small);
        }
        assert_eq!(state.scrolled, 6);
        go_on(&mut state, link, large);
        assert_eq!((state.scrolled, state.list.as_ref().unwrap().place), (0, 0));
        // A chosen row stays, and is visible in each size.
        for _ in 0..9 {
            press(&mut state, Key::Down, link, large);
        }
        for size in [large, small, large] {
            go_on(&mut state, link, size);
        }
        let place = state.list.as_ref().unwrap().place;
        assert!(
            place == 9 && (3..=9).contains(&state.scrolled),
            "{}",
            state.scrolled
        );
    }

    #[test]
    fn the_explanation_opens_scrolls_and_closes() {
        let small = (45, 12);
        let open = State {
            explained: Some(0),
            ..State::default()
        };
        let Arrows::Explanation(last) = layout::uses(Link::Connecting, small, &open).arrows else {
            panic!("nothing to scroll");
        };
        let mut state = State::default();
        let mut press = |key, size| {
            let is_end = super::press(&mut state, key, Link::Connecting, size);
            (state.explained, is_end)
        };
        for key in [Key::Down, Key::Up, Key::Esc, Key::Letter('x')] {
            assert_eq!(press(key, small), (None, false));
        }
        assert_eq!(press(Key::Letter('?'), small), (Some(0), false));
        assert_eq!(press(Key::Up, small), (Some(0), false));
        // Half of the 7 lines that are visible, so nobody has to press it for each line.
        assert_eq!(press(Key::Down, small), (Some(3), false));
        for _ in 0..last {
            press(Key::Down, small);
        }
        assert_eq!(press(Key::Down, small), (Some(last), false));
        assert_eq!(press(Key::Up, small), (Some(last - 3), false));
        // In a larger window all of it has room.
        assert_eq!(press(Key::Up, (80, 60)), (Some(0), false));
        assert_eq!(press(Key::Letter('x'), small), (Some(0), false));
        assert_eq!(press(Key::Esc, small), (None, false));
        press(Key::Letter('?'), small);
        assert_eq!(press(Key::Letter('?'), small), (None, false));
        for key in ['q', 'Q'] {
            assert_eq!(press(Key::Letter(key), small), (None, true));
        }
    }
}
