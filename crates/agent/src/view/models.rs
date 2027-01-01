//! The model servers of a machine and the models that they have loaded, in the words of the page.

use super::card::DASH;
use super::cells::{Grid, cut, ink, width};
use super::colors::{QUIET, WHITE};
use super::machines::name_of;
use super::shown::{Machine, has_reading};
use super::{card, words};
use t3th3r_proto::api::{Count, Device, Server, Servers};

/// How many lines the only machine has for its models, also if fewer are needed, so that nothing below them moves.
pub const LINES: usize = 4;
/// Where the names begin in the lower edge of a frame.
const NAMES: usize = 38;
/// So much room the first name needs. With less only the number of the models stands there.
const LEAST: usize = 12;
/// "32+ models", which has to stay beside a note about the graphs.
const NUMBER: usize = 10;
/// "example-chat:8b, 2 more", which has to stay beside "last 5 minutes".
const CALM: usize = 23;
const EMPTY: &str = "no model loaded";
const NO_ANSWER: &str = "no answer";
const NOT_REPORTED: &str = "not reported";

pub struct Models {
    /// Behind "— tok/s", and on the page below the dash of "Decode".
    pub decode: &'static str,
    /// "1+", or a dash.
    pub loaded: String,
    /// "7+ on disk", or nothing.
    pub disk: String,
    pub names: Vec<Name>,
    /// One for each server, those first that need somebody.
    pub rows: Vec<Row>,
    /// Why there is no list, as the page says it.
    pub text: String,
    /// The kinds with a model that do not say how fast they are.
    silent: Vec<String>,
}

pub struct Name {
    /// The beginning, and the end that says most.
    pub parts: (String, String),
    /// Its server does not say now which models are loaded.
    pub is_old: bool,
    /// "up to 32.8K", or nothing.
    limit: String,
}

pub struct Row {
    pub name: String,
    pub text: String,
    /// Without the time.
    short: String,
    pub is_bright: bool,
    /// The word behind "— tok/s" is about this server.
    is_said: bool,
}

impl Row {
    /// "Ollama, port 8080: no answer since 14:09", without the time, and then only with the port.
    fn texts(&self, between: &str) -> [String; 3] {
        let port = self.name.rsplit(", ").next().unwrap_or_default();
        [
            (&*self.name, &self.text),
            (&*self.name, &self.short),
            (port, &self.short),
        ]
        .map(|(name, text)| format!("{name}{between}{text}"))
    }
}

type Parts = Vec<(String, bool)>;

fn size(parts: &Parts) -> usize {
    parts.iter().map(|(text, _)| width(text)).sum()
}

/// The first one that fits, or as much as fits of the last one, which is the shortest.
fn fit(texts: &[String], room: usize) -> String {
    let text = texts.iter().find(|text| width(text) <= room);
    text.cloned()
        .unwrap_or_else(|| cut(&texts[texts.len() - 1], room))
}

/// Nobody knows what is behind a port of this kind.
pub fn is_server(one: &Server) -> bool {
    one.kind != "unknown"
}

fn kind_name(kind: &str) -> String {
    match kind {
        "ollama" => "Ollama".into(),
        "lm_studio" => "LM Studio".into(),
        _ => words::visible(kind),
    }
}

/// Why "Decode" is a dash. Ollama comes first, and then the others in the order of their names.
pub fn no_speed<'a>(kinds: impl IntoIterator<Item = &'a str>) -> String {
    let mut names: Vec<_> = kinds.into_iter().map(kind_name).collect();
    names.sort();
    names.sort_by_key(|name| name != "Ollama");
    names.dedup();
    let end = if names.len() == 1 { "s" } else { "" };
    format!("{} report{end} no live speed", words::with_and(&names))
}

fn server_name(one: &Server, list: &[Server]) -> String {
    let has_two = list.iter().filter(|other| other.kind == one.kind).count() > 1;
    match &*one.kind {
        "unknown" => format!("port {}", one.port),
        kind if has_two => format!("{}, port {}", kind_name(kind), one.port),
        kind => kind_name(kind),
    }
}

pub fn no_answer(age: Option<u64>, now_ms: u64) -> String {
    let Some(ms) = age else {
        return NO_ANSWER.into();
    };
    match words::clock(now_ms.saturating_sub(ms), now_ms).filter(|_| ms >= 60_000) {
        Some(time) => format!("{NO_ANSWER} since {time}"),
        None => format!("{NO_ANSWER} for {}", words::old(ms)),
    }
}

fn row(one: &Server, list: &[Server], decode: &str, now_ms: u64) -> Row {
    let number = one.models.as_ref().map(Vec::len);
    let short = match &*one.state {
        "up" if number == Some(0) => EMPTY.into(),
        "up" => String::new(),
        "loading" => "busy or loading".into(),
        "bad_answer" => "no usable answer".into(),
        "no_answer" => NO_ANSWER.into(),
        state => words::visible(state),
    };
    Row {
        name: server_name(one, list),
        text: match &*one.state {
            "no_answer" => no_answer(one.age_ms, now_ms),
            _ => short.clone(),
        },
        is_said: decode == NO_ANSWER && short == NO_ANSWER && number.is_some(),
        short,
        is_bright: one.attention,
    }
}

pub fn least(count: Option<&Count>) -> String {
    count.map_or(DASH.into(), |count| {
        let more = if count.at_least { "+" } else { "" };
        words::whole(count.value as f64) + more
    })
}

/// "3+ models"
pub fn count(loaded: &str) -> String {
    let end = if loaded == "1" { "" } else { "s" };
    format!("{loaded} model{end}")
}

/// The last one or two parts of a long name, such as ":8b", have to stay.
pub fn split(name: &str) -> (&str, &str) {
    let mut at = name.len();
    for _ in 0..2 {
        let Some(place) = name[..at].rfind(['-', ':', '/']) else {
            break;
        };
        let letters = name[place + 1..at].chars().count();
        if !(1..=9).contains(&letters) || name[..place].chars().count() < 12 {
            break;
        }
        at = place;
    }
    name.split_at(at)
}

fn cut_name(Name { parts, .. }: &Name, room: usize) -> String {
    let (start, end) = parts;
    let left = room.saturating_sub(width(end));
    if width(start) <= left || left < 8 || end.is_empty() {
        return cut(&format!("{start}{end}"), room);
    }
    cut(start, left) + end
}

/// "32.8K"
pub fn tokens(number: u64) -> String {
    let number = number as f64;
    match number {
        ..1_000.0 => format!("{number}"),
        ..99_950.0 => words::fixed(number / 1e3, 1) + "K",
        ..999_500.0 => words::fixed(number / 1e3, 0) + "K",
        ..99.95e6 => words::fixed(number / 1e6, 1) + "M",
        _ => words::fixed(number / 1e6, 0) + "M",
    }
}

/// Why there is no server.
fn reason(servers: &Servers) -> String {
    if servers.status == "measured" {
        return match servers.list.is_empty() {
            true => "No model server found here.".into(),
            false => String::new(),
        };
    }
    match servers.reason.as_deref() {
        Some("not_yet") => "Looking for model servers.".into(),
        Some("switched_off") => "Switched off on this machine.".into(),
        Some("read_failed") => "This agent needs a restart to show models.".into(),
        reason => format!("Model servers not known: {}.", words::reason(reason)),
    }
}

impl Models {
    fn of_text(text: &str) -> Self {
        Self {
            decode: "",
            loaded: DASH.into(),
            disk: String::new(),
            names: vec![],
            rows: vec![],
            text: text.into(),
            silent: vec![],
        }
    }

    /// None if the machine says nothing now.
    pub fn new(device: &Device, now_ms: u64, is_old_hub: bool) -> Option<Self> {
        match &device.servers {
            _ if card::is_silent(device) => None,
            Some(servers) => Some(Self::read(servers, now_ms)),
            None if !has_reading(device) => None,
            None if is_old_hub => Some(Self::of_text("This hub needs an update to show models.")),
            None => Some(Self::of_text("This agent needs an update to show models.")),
        }
    }

    fn read(servers: &Servers, now_ms: u64) -> Self {
        let Servers { sum, list, .. } = servers;
        let known = || list.iter().filter(|one| is_server(one));
        let mut silent = known().filter(|one| one.is_silent).peekable();
        let decode = match () {
            () if known().next().is_none() || sum.streams.is_some() => "",
            () if silent.peek().is_none() => "no model",
            () if silent.all(|one| one.state == "no_answer") => NO_ANSWER,
            () => NOT_REPORTED,
        };
        let names = known().flat_map(|one| {
            let is_old = ["no_answer", "bad_answer", "loading"].contains(&&*one.state);
            one.models.iter().flatten().map(move |model| {
                let name = words::visible(&model.name);
                let (start, end) = split(name.trim());
                Name {
                    parts: (start.into(), end.into()),
                    is_old,
                    limit: model
                        .context
                        .map_or(String::new(), |most| format!("up to {}", tokens(most))),
                }
            })
        });
        let names: Vec<_> = names.collect();
        let kinds = sum.silent_kinds.iter().map(ToString::to_string);
        let has_reason = decode == NOT_REPORTED && !names.is_empty();
        let mut rows: Vec<_> = list
            .iter()
            .map(|one| row(one, list, decode, now_ms))
            .collect();
        rows.sort_by_key(|row| !row.is_bright);
        Self {
            decode,
            loaded: least(sum.models.as_ref()),
            disk: match &sum.on_disk {
                None => String::new(),
                count => format!("{} on disk", least(count.as_ref())),
            },
            names,
            rows,
            text: reason(servers),
            silent: kinds.filter(|_| has_reason).collect(),
        }
    }

    /// The names of the models become "hidden".
    pub fn hide(&mut self) {
        for name in &mut self.names {
            name.parts = ("hidden".into(), String::new());
        }
    }

    /// The first server that needs somebody, if nothing else says it.
    fn attention(&self) -> Option<&Row> {
        self.rows.iter().find(|row| row.is_bright && !row.is_said)
    }

    /// "no model loaded, 7 on disk" from long to short, if each server says that none is.
    fn empty(&self) -> Vec<String> {
        match (&*self.loaded, &*self.disk) {
            ("0", "") => vec![EMPTY.into()],
            ("0", disk) => vec![format!("{EMPTY}, {disk}"), EMPTY.into()],
            _ => vec![],
        }
    }

    /// What is wrong stays longer than that no model is loaded.
    fn without_names(&self, room: usize) -> Parts {
        if !self.text.is_empty() {
            let mut text = self.text.trim_end_matches('.').to_string();
            text[..1].make_ascii_lowercase();
            let own = text.trim_start_matches("this ").to_string();
            let short = own.trim_end_matches(" to show models").to_string();
            return vec![(fit(&[text, own, short], room), false)];
        }
        let empty = self.empty();
        if empty.is_empty() {
            let mut rows = self.rows.iter().filter(|row| row.text != EMPTY);
            let text = |row: &Row| (fit(&row.texts(": "), room), row.is_bright);
            return rows.next().map(text).into_iter().collect();
        }
        let Some(row) = self.attention() else {
            return vec![(fit(&empty, room), false)];
        };
        // Beside both there is no room for the time.
        let [_, texts @ ..] = row.texts(": ");
        let before = format!("{EMPTY}, ");
        match width(&before) + width(&texts[0]) <= room {
            true => vec![(before, false), (texts[0].clone(), true)],
            false => vec![(fit(&texts, room), true)],
        }
    }

    /// As many names as fit, or what is wrong with a server.
    fn with_names(&self, room: usize, is_short: bool) -> Parts {
        if let Some(row) = self.attention().filter(|_| !is_short) {
            let [_, short, port] = row.texts(" ");
            let long = format!("{}, {short}", count(&self.loaded));
            return vec![(fit(&[long, short, port], room), true)];
        }
        let all = &self.names;
        let rest = |shown| match all.len() - shown {
            0 => String::new(),
            more if is_short => format!(" +{more}"),
            more => format!(", {more} more"),
        };
        let with = |shown: usize, room: usize| {
            let mut parts = Parts::new();
            for (index, name) in all[..shown].iter().enumerate() {
                if index > 0 {
                    parts.push((", ".into(), false));
                }
                parts.push((cut_name(name, room), !name.is_old));
            }
            parts.push((rest(shown), false));
            parts
        };
        let most = if is_short { 1 } else { all.len() };
        let mut forms = (1..=most).rev().map(|shown| with(shown, usize::MAX));
        if let Some(parts) = forms.find(|parts| size(parts) <= room) {
            return parts;
        }
        let left = room.saturating_sub(width(&rest(1)));
        if !is_short && left < LEAST {
            let is_new = all.iter().all(|name| !name.is_old);
            return vec![(cut(&count(&self.loaded), room), is_new)];
        }
        with(1, left)
    }
}

/// White text is gray on a machine that is silent.
fn put(grid: &mut Grid, x: usize, y: usize, parts: &Parts, is_old: bool) -> usize {
    let look = |is_bright| ink(if is_bright && !is_old { WHITE } else { QUIET });
    parts.iter().fold(x, |x, (text, is_bright)| {
        grid.put(x, y, text, look(*is_bright))
    })
}

/// A number, its unit and a word, always at the same places. No server says a speed yet.
fn put_speed(grid: &mut Grid, x: usize, y: usize, text: &str) {
    grid.put(x + 3, y, DASH, ink(QUIET).bold());
    grid.put(x + 5, y, "tok/s", ink(QUIET));
    grid.put(x + 11, y, text, ink(QUIET));
}

/// The first place of the lower edge for words about the graphs: for those that warn, for the note about a gap that
/// nobody sees, and for "last 5 minutes". Only what is wrong with a server can move it, and no name does.
pub fn free(one: &Machine) -> [usize; 3] {
    let Some(models) = &one.models else {
        return [2; 3];
    };
    // Behind the text a space and a piece of the edge.
    let from = if models.names.is_empty() { 3 } else { NAMES } + 2;
    let wrong = models.attention().map_or(2, |row| {
        let [.., port] = row.texts(if models.names.is_empty() { ": " } else { " " });
        from + width(&port)
    });
    [
        wrong,
        wrong.max(NAMES + 2 + NUMBER),
        wrong.max(NAMES + 2 + CALM),
    ]
}

/// In the lower edge of the frame. `end` is its first place that is taken.
pub fn draw_edge(grid: &mut Grid, y: usize, one: &Machine, end: usize) {
    let Some(models) = &one.models else { return };
    let is_old = one.card.is_old;
    let mut put_at = |x: usize, parts: &Parts| {
        if !parts.is_empty() {
            grid.put(x - 1, y, &" ".repeat(size(parts) + 2), ink(QUIET));
            put(grid, x, y, parts, is_old);
        }
    };
    if models.names.is_empty() {
        put_at(3, &models.without_names(end - 5));
        return;
    }
    let room = end.saturating_sub(NAMES + 2);
    if room >= NUMBER {
        put_at(NAMES, &models.with_names(room, false));
    }
    // What an old graph says can begin right behind "tok/s".
    let word = match models.decode {
        text if 22 + width(text) < end => text,
        _ => "",
    };
    let size = if word.is_empty() { 0 } else { 1 + width(word) };
    grid.put(2, y, &" ".repeat(19 + size), ink(QUIET));
    grid.put(3, y, "Decode", ink(QUIET).bold());
    put_speed(grid, 10, y, word);
}

/// A line of its own. `number` is where the numbers of the bars end, and the names begin at `x`.
pub fn draw_line(grid: &mut Grid, y: usize, one: &Machine, number: usize, x: usize) {
    let Some(models) = &one.models else { return };
    let end = grid.put(2, y, "Decode", ink(QUIET).bold());
    grid.right(number, y, DASH, ink(QUIET).bold());
    let room = grid.columns - 2 - x;
    let parts = match models.names.is_empty() {
        true => models.without_names(room),
        false => {
            grid.put(end + 1, y, models.decode, ink(QUIET));
            grid.put(number + 1, y, "tok/s", ink(QUIET));
            models.with_names(room, false)
        }
    };
    put(grid, x, y, &parts, one.card.is_old);
}

/// A line in a narrow window: the names stand at the right.
pub fn draw_short(grid: &mut Grid, x: usize, y: usize, one: &Machine) {
    let Some(models) = &one.models else { return };
    let (end, is_old) = (grid.columns - 2, one.card.is_old);
    let Some(Name { parts, .. }) = models.names.first() else {
        put(grid, x, y, &models.without_names(end - x), is_old);
        return;
    };
    // A whole name says more than "not reported". " +31" always has its room, so that nothing leaves or is cut when one
    // more model comes.
    let name = width(&parts.0) + width(&parts.1) + 4;
    let text = match models.decode {
        NOT_REPORTED if x + 24 + name > end => "",
        text => text,
    };
    put_speed(grid, x, y, text);
    let used = if text.is_empty() {
        10
    } else {
        11 + width(text)
    };
    let parts = models.with_names(end - x - used - 1, true);
    put(grid, end - size(&parts), y, &parts, is_old);
}

/// What is wrong with a server of a machine whose line in a narrow window has a name, behind the first of these texts
/// that leaves room for it. False: it is an old message.
pub fn wrong(one: &Machine, before: &[String], room: usize) -> Option<(String, bool)> {
    let models = one.models.as_ref().filter(|one| !one.names.is_empty())?;
    let [_, texts @ ..] = models.attention()?.texts(" ");
    let of_one = |before| texts.iter().map(move |text| format!("{before}{text}"));
    let texts: Vec<_> = before.iter().flat_map(of_one).collect();
    Some((fit(&texts, room), !one.card.is_old))
}

/// What stands below all machines of a narrow window: a server that needs somebody, or who says no speed.
/// `machines` are those of the `fleet` that are shown.
pub fn below(fleet: &[Machine], machines: &[Machine], room: usize) -> Option<(String, bool)> {
    // The name of the machine gets shorter before the text does, but never so short that another one has it too.
    let names = |one: &Machine| {
        let short = name_of(one, fleet, 10);
        let mut others = fleet.iter().filter(|other| other.id != one.id);
        let is_own = others.all(|other| name_of(other, fleet, 10) != short);
        let all = [Some(name_of(one, fleet, 16)), is_own.then_some(short)];
        let all = all.into_iter().flatten().map(|name| format!("{name}: "));
        all.collect::<Vec<_>>()
    };
    let mut all = machines.iter();
    if let Some(text) = all.find_map(|one| wrong(one, &names(one), room)) {
        return Some(text);
    }
    let models = machines.iter().filter_map(|one| one.models.as_ref());
    let kinds: Vec<_> = models.flat_map(|one| &one.silent).collect();
    let text = no_speed(kinds.iter().map(|kind| kind.as_str()));
    (!kinds.is_empty() && width(&text) <= room).then_some((text, false))
}

/// Everything about the models of the only machine, in `LINES` lines. A server that needs somebody has the last one.
pub fn draw_list(grid: &mut Grid, x: usize, y: usize, room: usize, one: &Machine) {
    let Some(models) = &one.models else { return };
    let is_old = one.card.is_old;
    let empty = models.empty();
    if models.names.is_empty() && empty.is_empty() {
        put(grid, x, y, &models.without_names(room), is_old);
        return;
    }
    let wrong = models.attention();
    if let Some(row) = wrong {
        let text = fit(&row.texts(": "), room);
        put(grid, x, y + LINES - 1, &vec![(text, true)], is_old);
    }
    if models.names.is_empty() {
        grid.put(x, y, &fit(&empty, room), ink(QUIET));
        return;
    }
    grid.put(x, y, "Decode", ink(QUIET).bold());
    put_speed(grid, x + 7, y, models.decode);
    let lines = LINES - 1 - usize::from(wrong.is_some());
    let shown = match models.names.len() {
        all if all <= lines => all,
        _ => lines - 1,
    };
    for (y, name) in (y + 1..).zip(&models.names[..shown]) {
        // Each name has the same room, if its server sends no nonsense.
        let limit = 14.max(width(&name.limit) + 1);
        let parts = vec![(cut_name(name, room - limit), !name.is_old)];
        put(grid, x, y, &parts, is_old);
        grid.right(x + room, y, &name.limit, ink(QUIET));
    }
    let rest = models.names.len() - shown;
    if rest > 0 {
        let text = format!("{rest} more");
        grid.put(x, y + 1 + shown, &text, ink(QUIET));
    }
}
