//! `watch`: one thread asks the hub, and this one has the screen and the keys. So a hub that hangs holds no key up.

use super::ask::{Hub, Problem};
use super::cells::changes;
use super::colors::Colors;
use super::layout::{self, Link, State};
use super::terminal::{self, Event, Key, Terminal};
use crate::background::HUB;
use crate::background::files::Files;
use std::io::{self, IsTerminal, Write};
use std::process::ExitCode;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant, SystemTime};
use std::{env, thread};
use t3th3r_proto::api::Devices;

const NO_TERMINAL: &str =
    "\"watch\" needs a terminal. For one line of text use: t3th3r status --line";
const SECOND: Duration = Duration::from_secs(1);
/// So old the last answer is shown as if it were new. Nobody has to see an update of the hub.
const CALM: Duration = Duration::from_secs(5);
/// Older numbers are not shown.
const LONG: Duration = Duration::from_secs(60);

type Answer = Result<Devices, Problem>;

pub fn run() -> ExitCode {
    let (files, terminal) = match start() {
        Ok(both) => both,
        Err((problem, code)) => {
            let _ = writeln!(io::stderr(), "{problem}");
            return ExitCode::from(code);
        }
    };
    let (send, answers) = mpsc::channel();
    // Nobody waits for it. It ends with the program, also in the middle of a question.
    thread::spawn(move || ask(&files, &send));
    ExitCode::from(show(terminal, &answers))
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

fn ask(files: &Files, answers: &Sender<Answer>) {
    terminal::block_signals();
    let mut hub = Hub::new(files);
    loop {
        let next = Instant::now() + SECOND;
        if answers.send(hub.devices()).is_err() {
            return;
        }
        terminal::wake();
        thread::sleep(next.saturating_duration_since(Instant::now()));
    }
}

/// Gives the exit code.
fn show(mut terminal: Terminal, answers: &Receiver<Answer>) -> u8 {
    let has = |name: &str| env::var_os(name).unwrap_or_default();
    // See https://no-color.org. The other variable is not a standard, and ssh does not send it.
    let colors = match has("COLORTERM") {
        _ if !has("NO_COLOR").is_empty() => Colors::None,
        text if text == "truecolor" || text == "24bit" => Colors::All,
        _ => Colors::Indexed,
    };
    let mut heard = Heard::new(Instant::now());
    let mut state = State::default();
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
                if press(&mut state, key, link, terminal.size()) {
                    return 0;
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
        let picture = layout::draw(link, now_ms, terminal.size(), &state);
        let codes = changes(last.as_ref(), &picture, colors);
        if !codes.is_empty() {
            terminal.show(&codes);
        }
        last = Some(picture);
    }
}

/// Does what a key says. True for the end.
fn press(state: &mut State, key: Key, link: Link, size: (usize, usize)) -> bool {
    let last = layout::last_scroll(link, size, state);
    let step = layout::step(size, state);
    let letter = match key {
        Key::Letter(letter) => letter.to_ascii_lowercase(),
        _ => '\0',
    };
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
        }
        ('?', None) => state.explained = Some(0),
        ('?', Some(_)) => state.explained = None,
        (_, Some(line)) => match key {
            Key::Up => state.explained = Some(line.min(last).saturating_sub(step)),
            Key::Down => state.explained = Some((line + step).min(last)),
            Key::Esc => state.explained = None,
            Key::Letter(_) => {}
        },
        _ => match key {
            Key::Up => state.scrolled = state.scrolled.min(last).saturating_sub(step),
            Key::Down => state.scrolled = (state.scrolled + step).min(last),
            Key::Esc | Key::Letter(_) => {}
        },
    }
    false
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
    use super::*;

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
        let last = layout::last_scroll(Link::Live(&all), (45, 12), &State::default());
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

    #[test]
    fn the_explanation_opens_scrolls_and_closes() {
        let small = (45, 12);
        let last = layout::last_scroll(
            Link::Connecting,
            small,
            &State {
                explained: Some(0),
                ..State::default()
            },
        );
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
