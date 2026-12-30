//! The list of the programs, and what is known about one of them, by the rules of the page (`web/src/programs.ts`).
//! `shown.json` has the cases, and `shown.rs` the test.

use super::card::{self, DASH};
use super::past::Lines;
use super::shown::{Machine, number};
use super::words;
use std::cmp::Ordering;
use t3th3r_proto::api::{Device, Devices, Program};

/// So long an order stays at least, and so long nothing moves after somebody has gone through the list.
pub const ORDER_MS: u64 = 5_000;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Sort {
    #[default]
    Cpu,
    Memory,
    Name,
}

impl Sort {
    /// What the `s` key does. With hidden names nobody could see an order by name.
    pub fn next(self, is_hidden: bool) -> Self {
        match self {
            Self::Cpu => Self::Memory,
            Self::Memory if !is_hidden => Self::Name,
            _ => Self::Cpu,
        }
    }
}

/// What a person wants to see.
pub struct View<'a> {
    pub sort: Sort,
    /// The `id` of a machine, or none for all.
    pub tab: Option<&'a str>,
    pub is_hidden: bool,
    /// Somebody goes through the list, so that no row may move.
    pub is_held: bool,
}

/// A program of a machine.
// Without `Debug`, so that its name cannot get into a log. The same for all that contains it.
#[derive(Clone, PartialEq)]
pub struct Choice {
    /// The `id` of the machine.
    pub device: String,
    /// As the machine calls it. Only `Row::label` and `Details::label` may be shown.
    pub name: String,
    /// When it was in the list last.
    pub seen_ms: u64,
}

#[derive(Clone, PartialEq)]
pub struct Row {
    pub program: Choice,
    key: String,
    pub label: String,
    pub cpu: String,
    /// With its unit.
    pub size: (String, &'static str),
    /// CPU and memory, from 0 to 100.
    pub bars: [f64; 2],
    /// From a silent machine, or not in the list any more.
    pub is_old: bool,
    has_left: bool,
}

/// What has to be said about the lists of some machines.
#[derive(Clone, PartialEq)]
pub struct Note {
    /// For one machine, for several, and in a few words. The names stand at `{}`.
    forms: [String; 3],
    /// The `id` of each.
    machines: Vec<String>,
    /// It is about a machine that sends nothing, and the machine says so itself.
    pub is_silent: bool,
}

impl Note {
    pub fn text(&self, name: impl Fn(&str) -> String) -> String {
        let names: Vec<_> = self.machines.iter().map(|id| name(id)).collect();
        let (form, names) = match names.split_last() {
            Some((last, others)) if !others.is_empty() => {
                (&self.forms[1], format!("{} and {last}", others.join(", ")))
            }
            _ => (&self.forms[0], names.concat()),
        };
        form.replace("{}", &names)
    }

    pub fn short(&self, name: impl Fn(&str) -> String) -> String {
        let names: Vec<_> = self.machines.iter().map(|id| name(id)).collect();
        self.forms[2].replace("{}", &names.join(", "))
    }
}

#[derive(Clone, PartialEq)]
pub struct List {
    pub sort: Sort,
    pub tab: Option<String>,
    /// The machines with a list, and how many programs each has. Empty if there is nothing to choose.
    pub tabs: Vec<(String, Option<usize>)>,
    /// How many programs all of them have.
    pub count: usize,
    pub rows: Vec<Row>,
    pub notes: Vec<Note>,
    /// The program that somebody has chosen last, or the first one.
    pub program: Option<Choice>,
    /// Its row, or the last one that it had.
    pub place: usize,
    /// Whether it is in the list now.
    pub is_there: bool,
    /// Somebody has chosen it, so it stays until it is another one.
    pub is_picked: bool,
    /// The machines that have switched off the names of their programs, and have sent no list since then.
    secret: Vec<String>,
    /// When this order began.
    since_ms: u64,
}

/// What Windows and macOS call something that most people know by another name.
const FRIENDLY: [(&str, &str); 5] = [
    ("svchost", "Windows services"),
    ("msmpeng", "Microsoft Defender"),
    ("vmmem", "virtual machine"),
    ("vmmemwsl", "virtual machine"),
    ("com.apple.webkit.webcontent", "web pages"),
];

fn label_of(name: &str, is_hidden: bool) -> String {
    if is_hidden {
        return "hidden".into();
    }
    let title = words::visible(name).trim().to_string();
    let lower = title.to_lowercase();
    match FRIENDLY.iter().find(|(own, _)| *own == lower) {
        Some((_, friendly)) => friendly.to_string(),
        None if title.contains(char::is_alphabetic) => title,
        None => format!("unnamed ({title})"),
    }
}

/// Windows does not tell `A.exe` from `a.exe`, so its agent can change the spelling.
fn key_of(device: &Device, name: &str) -> String {
    let is_windows = device.platform.as_deref() == Some("windows");
    let name = if is_windows {
        &name.to_lowercase()
    } else {
        name
    };
    format!("{} {name}", device.id)
}

/// All programs of a machine by their keys. The same one can be in both lists.
fn programs_of(device: &Device) -> Vec<(String, &Program)> {
    let mut all: Vec<(String, &Program)> = Vec::new();
    let lists = device.programs.iter();
    for one in lists.flat_map(|lists| lists.by_cpu.iter().chain(&lists.by_memory)) {
        let key = key_of(device, &one.name);
        match all.iter_mut().find(|(own, _)| *own == key) {
            Some((_, old)) => *old = one,
            None => all.push((key, one)),
        }
    }
    all
}

fn has_list(device: &Device) -> bool {
    let programs = device.programs.as_ref();
    programs.is_some_and(|programs| programs.status == "measured")
}

fn total_of(device: &Device) -> Option<f64> {
    card::value(&device.metrics, "memory_total")
}

fn share(part: f64, whole: Option<f64>) -> f64 {
    let whole = whole.filter(|whole| *whole > 0.0);
    whole.map_or(0.0, |whole| (part * 100.0 / whole).min(100.0))
}

fn rows_of(device: &Device, machine: &Machine, now_ms: u64) -> Vec<Row> {
    if !has_list(device) || machine.card.is_silent {
        return vec![];
    }
    // The bars are short, and nobody would see less than this.
    let seen = |percent: f64| if percent > 0.0 { percent.max(1.0) } else { 0.0 };
    let row = |(key, one): (String, &Program)| {
        let bytes = one.memory_bytes as f64;
        Row {
            program: Choice {
                device: device.id.clone(),
                name: one.name.clone(),
                seen_ms: now_ms,
            },
            key,
            label: String::new(),
            cpu: words::percent(one.cpu_percent),
            size: words::size(bytes),
            bars: [one.cpu_percent.min(100.0), share(bytes, total_of(device))].map(seen),
            is_old: machine.card.is_old,
            has_left: false,
        }
    };
    programs_of(device).into_iter().map(row).collect()
}

/// The number that a text shows. Those with the same text are equal, so that their rows do not jump.
fn shown(text: &str, unit: &str) -> f64 {
    let number: String = text
        .chars()
        .filter(|letter| !"<,%".contains(*letter))
        .collect();
    let number: f64 = number.parse().unwrap_or(0.0);
    let part = if text.starts_with('<') { 0.5 } else { 1.0 };
    number * part * if unit == "TB" { 1_024.0 } else { 1.0 }
}

/// The order of a browser for most names: signs, digits, letters, and a small letter before the same large one.
/// Without the tables of Unicode, a letter with a mark comes behind all others.
fn by_name(one: &str, other: &str) -> Ordering {
    const SIGNS: &str = " _-,;:!?.'‘’\"“”()[]{}@*/\\&#%`^+<=>|~$";
    let key = |text: &str| -> Vec<(usize, char)> {
        let letters = text.chars().flat_map(char::to_lowercase);
        let class = |letter: char| match letter {
            _ if letter.is_alphabetic() => SIGNS.len() + 2,
            _ if letter.is_numeric() => SIGNS.len() + 1,
            _ => SIGNS.find(letter).unwrap_or(SIGNS.len()),
        };
        letters.map(|letter| (class(letter), letter)).collect()
    };
    key(one).cmp(&key(other)).then_with(|| other.cmp(one))
}

fn sorted(mut rows: Vec<Row>, sort: Sort) -> Vec<Row> {
    let cpu = |row: &Row| shown(&row.cpu, "");
    let memory = |row: &Row| shown(&row.size.0, row.size.1);
    let name = |row: &Row| label_of(&row.program.name, false);
    // Equal ones stay in the order of the machines.
    rows.sort_by(|one, other| {
        let by_cpu = cpu(other).total_cmp(&cpu(one));
        let by_memory = memory(other).total_cmp(&memory(one));
        let by_number = match sort {
            Sort::Cpu => by_cpu.then(by_memory),
            Sort::Memory => by_memory.then(by_cpu),
            Sort::Name => Ordering::Equal,
        };
        by_number.then_with(|| by_name(&name(one), &name(other)))
    });
    rows
}

/// What has to be said about the list of one machine, in the forms of a `Note`.
fn forms_of(device: &Device, machine: &Machine) -> Option<[String; 3]> {
    let forms = |one: &str, many: &str, short: &str| {
        Some([one.into(), many.into(), format!("{{}}: {short}")])
    };
    let word = &*machine.state.word;
    if machine.card.is_silent {
        return match device.state == word {
            true => forms(
                &format!("{{}} is {word}, so it has no list."),
                &format!("{{}} are {word}, so they have no list."),
                word,
            ),
            false => forms(
                &format!("{{}} has no list: {word}."),
                &format!("{{}} have no list: {word}."),
                word,
            ),
        };
    }
    let Some(programs) = &device.programs else {
        return forms(
            "The agent of {} is older or cannot do this.",
            "The agents of {} are older or cannot do this.",
            "no list",
        );
    };
    if has_list(device) {
        let text = "{}: No program in the list.";
        if programs.by_cpu.is_empty() && programs.by_memory.is_empty() {
            return forms(text, text, "no program");
        }
        let text = "On {} only the programs of one account.";
        let is_part = programs.scope.as_deref() == Some("account");
        return forms(text, text, "only one account").filter(|_| is_part);
    }
    let reason = programs.reason.as_deref();
    let short = words::reason(reason);
    let text = match reason {
        Some("switched_off") => {
            return forms(
                "{} does not send its programs. Somebody has switched that off there.",
                "{} do not send their programs. Somebody has switched that off there.",
                "switched off",
            );
        }
        Some("no_window") => "{}: The first list comes in a few seconds.",
        Some("read_failed") => "{}: The system did not give the list.",
        _ => &format!("{{}}: {short}."),
    };
    forms(text, text, &short)
}

fn notes_of(lists: &[(&Device, &Machine)]) -> Vec<Note> {
    let mut all: Vec<Note> = Vec::new();
    for (device, machine) in lists {
        let Some(forms) = forms_of(device, machine) else {
            continue;
        };
        match all.iter_mut().find(|note| note.forms == forms) {
            Some(note) => note.machines.push(device.id.clone()),
            None => all.push(Note {
                forms,
                machines: vec![device.id.clone()],
                is_silent: machine.card.is_silent,
            }),
        }
    }
    if lists.len() == 1 {
        // Everybody knows which machine this is.
        for form in all.iter_mut().flat_map(|note| &mut note.forms) {
            *form = form.trim_start_matches("{}: ").into();
        }
    }
    all
}

/// `machines` are those of `all`, and `before` is the list from before this answer or this key.
pub fn list(before: Option<&List>, all: &Devices, machines: &[Machine], view: &View) -> List {
    let now_ms = all.now_ms;
    let sort = match view.sort {
        Sort::Name if view.is_hidden => Sort::Cpu,
        sort => sort,
    };
    let device_of = |id: &str| all.devices.iter().find(|device| device.id == id);
    let tab = view.tab.filter(|id| device_of(id).is_some());
    let is_own = |id: &str| tab.is_none_or(|tab| tab == id);
    let lists: Vec<_> = all.devices.iter().zip(machines).collect();
    let rows = lists.iter();
    let newest: Vec<Row> = rows
        .flat_map(|(one, own)| rows_of(one, own, now_ms))
        .collect();
    let is_in = |key: &str| newest.iter().any(|row| row.key == key);
    let next = newest.iter().filter(|row| is_own(&row.program.device));
    let next = sorted(next.cloned().collect(), sort);

    let same = before.filter(|old| old.sort == sort && old.tab.as_deref() == tab);
    let same = same.filter(|old| !old.rows.is_empty() && !next.is_empty());
    let (mut rows, since_ms) = match same {
        Some(old) => {
            let is_due = !view.is_held && now_ms.abs_diff(old.since_ms) >= ORDER_MS;
            let is_other = !next
                .iter()
                .map(|row| &row.key)
                .eq(old.rows.iter().map(|row| &row.key));
            match is_due && is_other {
                true => (next, now_ms),
                false => (old.rows.clone(), old.since_ms),
            }
        }
        None => (next, now_ms),
    };
    // Its rows and the choice can still be here, also when it goes away or the hub starts again and says nothing of that.
    let mut secret = before.map_or(vec![], |old| old.secret.clone());
    secret.retain(|id| !device_of(id).is_some_and(|one| has_list(one) || has_switched_off(one)));
    let off = all.devices.iter().filter(|one| has_switched_off(one));
    secret.extend(off.map(|one| one.id.clone()));
    for row in &mut rows {
        if let Some(new) = newest.iter().find(|new| new.key == row.key) {
            row.clone_from(new);
        } else {
            (row.is_old, row.has_left) = (true, true);
            if now_ms.saturating_sub(row.program.seen_ms) > ORDER_MS {
                (row.cpu, row.size, row.bars) = (DASH.into(), (DASH.into(), ""), [0.0; 2]);
            }
        }
        let is_secret = view.is_hidden || secret.contains(&row.program.device);
        row.label = label_of(&row.program.name, is_secret);
    }

    let key = |program: &Choice| device_of(&program.device).map(|one| key_of(one, &program.name));
    let first = rows.iter().find(|row| !row.has_left);
    let last = before.and_then(|old| Some((old, old.program.as_ref()?)));
    let last = last.filter(|(_, program)| device_of(&program.device).is_some());
    let is_picked = last.is_some_and(|(old, _)| old.is_picked);
    // If nobody has chosen one, it is the first row of the tab, until that is gone with the next order.
    let stays = last.filter(|(old, program)| {
        let is_same = first.is_none() || since_ms == old.since_ms;
        let is_same = is_same || key(program).is_some_and(|key| is_in(&key));
        is_picked || old.tab.as_deref() == tab && is_same
    });
    let program = stays.map(|(_, program)| program);
    let mut program = program.or(first.map(|row| &row.program)).cloned();
    let own = program.as_ref().and_then(key);
    if let Some(program) = program
        .as_mut()
        .filter(|_| own.as_deref().is_some_and(is_in))
    {
        program.seen_ms = now_ms;
    }
    let place = rows.iter().position(|row| Some(&row.key) == own.as_ref());
    let is_there = place.is_some_and(|place| !rows[place].has_left);
    let place = place.or(before.map(|old| old.place)).unwrap_or(0);

    let count = |id: &str| newest.iter().filter(|row| row.program.device == id).count();
    let tabs = lists
        .iter()
        .filter(|(one, _)| has_list(one) || tab == Some(&one.id));
    let mut tabs: Vec<_> = tabs
        .map(|(one, own)| {
            let has_rows = has_list(one) && !own.card.is_silent;
            (one.id.clone(), has_rows.then(|| count(&one.id)))
        })
        .collect();
    if tabs.len() < 2 && tab.is_none() {
        tabs.clear();
    }
    // Not one of them has more to say.
    let is_older = |(one, own): &(&Device, &Machine)| !own.card.is_silent && one.programs.is_none();
    let is_none = lists.iter().any(is_older)
        && lists
            .iter()
            .all(|list| is_older(list) || list.1.card.is_silent);
    let notes = match is_none {
        true => vec![Note {
            forms: ["No machine sends its programs yet."; 3].map(String::from),
            machines: vec![],
            is_silent: false,
        }],
        false => {
            let own = lists.iter().filter(|(one, _)| is_own(&one.id));
            notes_of(&own.copied().collect::<Vec<_>>())
        }
    };
    List {
        sort,
        tab: tab.map(String::from),
        tabs,
        count: newest.len(),
        place: place.min(rows.len().saturating_sub(1)),
        rows,
        notes,
        program,
        is_there,
        is_picked,
        secret,
        since_ms,
    }
}

fn has_switched_off(device: &Device) -> bool {
    let programs = device.programs.as_ref();
    programs.is_some_and(|programs| programs.reason.as_deref() == Some("switched_off"))
}

impl List {
    /// Whether nobody may see the names of the programs of this machine.
    pub fn is_secret(&self, id: &str) -> bool {
        self.secret.iter().any(|own| own == id)
    }

    /// What an arrow does: the next program that is still in the list. If the last one has left, any arrow finds one.
    pub fn step(&mut self, is_down: bool) {
        let rows = self.rows.iter().enumerate();
        let live: Vec<_> = rows
            .filter(|(_, row)| !row.has_left)
            .map(|(place, _)| place)
            .collect();
        let from = self.place + usize::from(self.is_there);
        let next = match is_down {
            true => live.iter().find(|place| **place >= from),
            false => live.iter().rfind(|place| **place < self.place),
        };
        let other = if is_down { live.last() } else { live.first() };
        if let Some(place) = next.or(other.filter(|_| !self.is_there)) {
            self.place = *place;
            self.program = Some(self.rows[*place].program.clone());
            (self.is_there, self.is_picked) = (true, true);
        }
    }
}

/// A number of a program, and the same of the whole machine behind it.
pub struct Part {
    pub value: String,
    pub unit: String,
    /// From 0 to 100.
    pub percent: f64,
    /// What else is in use.
    pub rest: f64,
}

pub struct Details {
    pub label: String,
    pub cpu: Part,
    pub ram: Part,
    /// One sentence each.
    pub texts: Vec<String>,
}

/// The CPU usage of the machine in the same seconds, or nothing if this program has not seen most of them.
fn average(lines: &Lines, end_ms: u64, window_ms: u64) -> Option<f64> {
    let points = lines.kinds[0].iter().flat_map(|piece| &piece.points);
    let is_in = |at: u64| at.saturating_add(window_ms) > end_ms && at <= end_ms;
    let values: Vec<f64> = points
        .filter(|(at, _)| is_in(*at))
        .map(|(_, value)| *value)
        .collect();
    let is_most = values.len() as u64 * 2_000 > window_ms;
    is_most.then(|| values.iter().sum::<f64>() / values.len() as f64)
}

/// `device` and `machine` are those of the program, and `now_ms` is the time of now and not that of the answer.
pub fn details(
    choice: &Choice,
    device: &Device,
    machine: &Machine,
    lines: Option<&Lines>,
    all: &Devices,
    now_ms: u64,
    is_hidden: bool,
) -> Details {
    let key = key_of(device, &choice.name);
    let own = programs_of(device).into_iter().find(|(own, _)| *own == key);
    let own = own.filter(|_| !machine.card.is_silent).map(|(_, one)| one);
    // Somebody has just asked for that on the machine.
    let is_hidden = is_hidden || has_switched_off(device);
    let name = own.map_or(&choice.name, |one| &one.name);
    let label = label_of(name, is_hidden);
    let title = words::visible(name).trim().to_string();
    let is_said = is_hidden || label.contains(&title);
    let real = (!is_said).then(|| format!("Its real name is “{title}”."));
    let Some((one, programs)) = own.zip(device.programs.as_ref()) else {
        let mut texts = vec![match words::clock(choice.seen_ms, now_ms) {
            Some(time) => format!("Not in the list since {time}."),
            None => "Not in the list now.".into(),
        }];
        if has_list(device) && !machine.card.is_silent {
            texts.push("It can still run, because the list has only the largest ones.".into());
        }
        texts.extend(real);
        let [cpu, ram] = [(); 2].map(|()| Part {
            value: DASH.into(),
            unit: String::new(),
            percent: 0.0,
            rest: 0.0,
        });
        return Details {
            label,
            cpu,
            ram,
            texts,
        };
    };
    let is_mac = machine.card.is_mac;
    let (cpu, bytes, total) = (one.cpu_percent, one.memory_bytes as f64, total_of(device));
    let window_ms = programs.window_ms.unwrap_or(0);
    let end_ms = all.now_ms.saturating_sub(programs.age_ms);
    // The two readings have different times, so a part can be larger than its whole.
    let busy = lines.and_then(|lines| average(lines, end_ms, window_ms));
    let busy = busy.filter(|busy| *busy >= cpu && *busy > 0.0);
    let used = device.metrics.get("memory_used").filter(|_| !is_mac);
    let used = used.and_then(|used| used.value).map(number);
    let used = used.filter(|used| *used >= bytes && *used > 0.0);
    let (value, unit) = match used {
        Some(used) => words::part(bytes, used),
        None => {
            let (value, unit) = words::size(bytes);
            (value, unit.into())
        }
    };
    let ram = Part {
        value,
        unit,
        percent: share(bytes, total),
        rest: used.map_or(0.0, |used| share(used, total) - share(bytes, total)),
    };
    let middle = match (busy, used) {
        (None, None) => None,
        (Some(_), None) => Some("Middle part of the CPU: everything else in use."),
        _ => Some("Middle part: everything else in use."),
    };
    let long = match window_ms {
        ..1_000 => "<1 s".into(),
        _ => format!("{:.0} s", (window_ms as f64 / 1_000.0).round()),
    };
    let age = words::old(
        now_ms
            .saturating_sub(all.now_ms)
            .saturating_add(programs.age_ms),
    );
    let read = match window_ms {
        0 => format!("Read {age} ago."),
        _ => format!("Average of {long}, read {age} ago."),
    };
    let not_there: &[&str] = match is_mac {
        true => &[
            "Memory includes what is compressed or on the disk.",
            "The GPU is not measured per program.",
        ],
        false => &["GPU and VRAM are not measured per program."],
    };
    let texts = middle.map(String::from).into_iter().chain([read]);
    let texts = texts.chain(not_there.iter().map(|text| text.to_string()));
    Details {
        label,
        cpu: Part {
            value: words::percent(cpu),
            unit: busy.map_or(String::new(), |busy| format!("of {}", words::percent(busy))),
            percent: cpu.min(100.0),
            rest: busy.map_or(0.0, |busy| busy - cpu),
        },
        ram,
        texts: texts.chain(real).collect(),
    }
}
