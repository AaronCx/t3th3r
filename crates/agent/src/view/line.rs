//! `status --line`: the fleet in one line, for a script, tmux or the status line of another program.

use super::ask::Problem;
use super::shown::{self, Sign, State, Sums};
use super::words;
use t3th3r_proto::api::Devices;

// The numbers of the 256 colors that are nearest to those of the page.
const PAGE: u8 = 233;
const QUIET: u8 = 248;
const GREEN: u8 = 77;
const EMBER: u8 = 208;

/// A text in one style.
struct Part {
    text: String,
    /// The codes of its style. Without a color it has the one of the terminal, which is right on a light one too.
    style: String,
}

fn colored(text: impl Into<String>, color: u8) -> Part {
    let style = format!("0;38;5;{color}");
    Part {
        text: text.into(),
        style,
    }
}

fn bold(text: impl Into<String>) -> Part {
    let style = "0;1".into();
    Part {
        text: text.into(),
        style,
    }
}

/// The whole line with its codes for the terminal.
pub fn line(answer: Result<Devices, Problem>) -> String {
    let parts = match answer {
        Ok(all) => of_fleet(&all),
        Err(Problem::NotRunning) => vec![Part {
            text: format!("▲ {}", Problem::NotRunning.text()),
            style: format!("0;1;38;5;{EMBER}"),
        }],
        Err(problem) => vec![colored(problem.text(), QUIET)],
    };
    let parts = parts
        .iter()
        .map(|part| format!("\u{1b}[{}m{}", part.style, part.text));
    parts.collect::<String>() + "\u{1b}[0m"
}

fn of_fleet(all: &Devices) -> Vec<Part> {
    if all.devices.is_empty() {
        return vec![colored("No machine yet", QUIET)];
    }
    let mut parts = first(all);
    parts.extend(sums(&shown::sums(all)));
    parts
}

/// The alert, or who is away, or how many are online.
fn first(all: &Devices) -> Vec<Part> {
    let alerts = shown::alerts(all);
    if let Some(alert) = alerts.first() {
        let more = match alerts.len() - 1 {
            0 => String::new(),
            more => format!(", {more} more"),
        };
        return vec![Part {
            text: format!(" ▲ {alert}{more} "),
            style: format!("0;1;38;5;{PAGE};48;5;{EMBER}"),
        }];
    }
    let devices = all.devices.iter();
    let states = devices.map(|device| (device, shown::state(device, all.now_ms)));
    let away: Vec<_> = states
        .filter(|(_, state)| state.sign != Sign::Online)
        .collect();
    let Some((device, State { sign, word, age })) = away.first() else {
        let number = all.devices.len();
        return vec![
            colored("● ", GREEN),
            bold(number.to_string()),
            colored(format!(" of {number} online"), QUIET),
        ];
    };
    let is_same =
        |same: fn(&State, &State) -> bool| away.iter().all(|(_, one)| same(one, &away[0].1));
    let text = match away.len() {
        1 => {
            let age = age.as_ref().map(|age| format!(" {age}"));
            format!(
                "{} {word}{}",
                words::name(&device.name),
                age.unwrap_or_default()
            )
        }
        number if is_same(|a, b| a.word == b.word) => format!("{number} {word}"),
        number => format!("{number} not online"),
    };
    let sign = match sign {
        _ if !is_same(|a, b| a.sign == b.sign) => "○",
        Sign::Online => "●",
        Sign::Stale => "◐",
        Sign::Paused => "║",
        Sign::Offline => "○",
        Sign::Look => "▲",
        Sign::Unknown => "—",
    };
    vec![colored(format!("{sign} "), QUIET), bold(text)]
}

/// Watts, the cost of an hour and the one of today. "est." stands once, at the end.
fn sums(sums: &Sums) -> Vec<Part> {
    let watts = sums.watts.as_ref().map(|watts| (watts, "W"));
    let an_hour = sums.an_hour.as_ref().map(|(cost, unit)| (cost, *unit));
    let today = sums.today.as_ref().map(|cost| (cost, "today"));
    let all: Vec<_> = [watts, an_hour, today].into_iter().flatten().collect();
    let est = match (all.len(), sums.is_estimated) {
        (0, _) => return Vec::new(),
        (1, false) if watts.is_some() => "",
        (1, _) => " est.",
        (_, true) => ", all est.",
        (_, false) => ", cost est.",
    };
    let mut parts = Vec::new();
    for (value, unit) in all {
        let gap = Part {
            text: "  ".into(),
            style: "0".into(),
        };
        parts.extend([gap, bold(value), colored(format!(" {unit}"), QUIET)]);
    }
    if !est.is_empty() {
        parts.push(colored(est, QUIET));
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value as Json, json};

    const DEVICES: &str = include_str!("../../../hub/tests/fixtures/devices.json");
    const HARD: &str = include_str!("../../../hub/tests/fixtures/devices-hard.json");

    /// The line for an answer after a change, without the codes.
    fn plain(answer: &str, change: impl FnOnce(&mut Json)) -> String {
        let mut all: Json = serde_json::from_str(answer).unwrap();
        change(&mut all);
        let parts = of_fleet(&serde_json::from_value(all).unwrap());
        parts.into_iter().map(|part| part.text).collect()
    }

    /// Without the alerts. The machines have these states.
    fn with_states(states: &[&str]) -> String {
        plain(DEVICES, |all| {
            all["alerts"] = json!([]);
            let devices = all["devices"].as_array_mut().unwrap();
            devices.truncate(states.len());
            for (device, state) in devices.iter_mut().zip(states) {
                device["state"] = json!(state);
            }
        })
    }

    #[test]
    fn the_first_thing_is_an_alert_or_who_is_away_or_how_many_are_online() {
        let sums = "  204 W  4.1 ¢/h  $0.11 today, all est.";
        let frozen = plain(DEVICES, |_| ());
        assert_eq!(frozen, format!(" ▲ Example Mac is hot, 1 more {sums}"));
        // The frozen answer with the hard cases has no watts and no price.
        assert_eq!(plain(HARD, |_| ()), " ▲ Rack does not answer ");
        let calm = |all: &mut Json| all["alerts"] = json!([]);
        assert_eq!(plain(HARD, calm), "○ 3 not online");
        for (away, expected) in [
            (0, "● 1 of 1 online"),
            (1, "◐ Studio waiting"),
            (2, "▲ Laptop update needed"),
            (3, "◐ Rack stale 22 s"),
        ] {
            let text = plain(HARD, |all| {
                calm(all);
                let devices = all["devices"].as_array_mut().unwrap();
                devices.swap(0, away);
                devices.truncate(1);
            });
            assert_eq!(text, expected);
        }
        for (states, expected) in [
            (&["online"; 4][..], "● 4 of 4 online"),
            (&["online", "online", "offline"], "○ Example Laptop offline"),
            (&["online", "paused"], "║ Example PC paused"),
            (&["online", "asleep"], "— Example PC asleep"),
            (&["offline", "online", "offline"], "○ 2 offline"),
            (&["paused", "paused", "paused"], "║ 3 paused"),
            (&["offline", "online", "paused"], "○ 2 not online"),
        ] {
            assert_eq!(with_states(states), format!("{expected}{sums}"));
        }
        assert_eq!(
            plain(DEVICES, |all| all["devices"] = json!([])),
            "No machine yet"
        );
    }

    #[test]
    fn a_sum_that_nobody_knows_is_left_out_and_est_stands_once() {
        let with = |change: &dyn Fn(&mut Json)| {
            let line = plain(DEVICES, |all| {
                all["alerts"] = json!([]);
                all["devices"].as_array_mut().unwrap().truncate(1);
                change(all);
            });
            let rest = line.strip_prefix("● 1 of 1 online").unwrap();
            rest.to_string()
        };
        let none = |all: &mut Json, names: &[&str]| {
            for name in names {
                *all.pointer_mut(name).unwrap() = Json::Null;
            }
        };
        const POWER: &str = "/totals/power";
        const TODAY: &str = "/totals/energy_today";
        let measured = |all: &mut Json| all["totals"]["power"]["status"] = json!("measured");
        assert_eq!(with(&measured), "  204 W  4.1 ¢/h  $0.11 today, cost est.");
        assert_eq!(with(&|all| none(all, &["/price"])), "  204 W est.");
        let text = with(&|all| {
            measured(all);
            none(all, &["/price"]);
        });
        assert_eq!(text, "  204 W");
        assert_eq!(with(&|all| none(all, &[POWER])), "  $0.11 today est.");
        assert_eq!(
            with(&|all| none(all, &[TODAY])),
            "  204 W  4.1 ¢/h, all est."
        );
        assert_eq!(with(&|all| none(all, &[POWER, TODAY])), "");
        let much = with(&|all| all["totals"]["power"]["value"] = json!(5000));
        assert_eq!(much, "  5,000 W  $1.00 /h  $0.11 today, all est.");
    }

    #[test]
    fn the_codes_give_each_part_its_color_and_end_with_the_line() {
        let read = |text: &str, change: &dyn Fn(&mut Json)| {
            let mut all: Json = serde_json::from_str(text).unwrap();
            change(&mut all);
            line(Ok(serde_json::from_value(all).unwrap()))
        };
        let online = |all: &mut Json| {
            all["alerts"] = json!([]);
            all["devices"].as_array_mut().unwrap().truncate(1);
            all["totals"]["energy_today"] = Json::Null;
            all["price"] = Json::Null;
        };
        assert_eq!(
            read(DEVICES, &online),
            "\u{1b}[0;38;5;77m● \u{1b}[0;1m1\u{1b}[0;38;5;248m of 1 online\u{1b}[0m  \
             \u{1b}[0;1m204\u{1b}[0;38;5;248m W\u{1b}[0;38;5;248m est.\u{1b}[0m"
        );
        assert_eq!(
            read(HARD, &|_| ()),
            "\u{1b}[0;1;38;5;233;48;5;208m ▲ Rack does not answer \u{1b}[0m"
        );
        let gray = |text: &str| format!("\u{1b}[0;38;5;248m{text}\u{1b}[0m");
        assert_eq!(
            read(DEVICES, &|all| all["devices"] = json!([])),
            gray("No machine yet")
        );
        for (problem, text) in [
            (Problem::NoHub, "No hub on this computer"),
            (Problem::NoAnswer, "Hub does not answer"),
            (Problem::OtherVersion, "Install the hub again"),
        ] {
            assert_eq!(line(Err(problem)), gray(text));
        }
        let orange = "\u{1b}[0;1;38;5;208m▲ Hub not running\u{1b}[0m";
        assert_eq!(line(Err(Problem::NotRunning)), orange);
    }

    #[test]
    fn a_hostile_name_or_word_gives_no_code() {
        let text = plain(HARD, |all| {
            all["alerts"] = json!([]);
            let devices = all["devices"].as_array_mut().unwrap();
            devices.truncate(1);
            devices[0]["name"] = json!("\u{1b}[2JDesk\u{202e}\r\n");
            devices[0]["state"] = json!("\u{1b}]0;gone\u{7}");
        });
        assert_eq!(text, "— [2JDesk ]0;gone");
        let alert = plain(HARD, |all| {
            all["devices"][3]["name"] = json!("\u{1b}cRack");
            all["alerts"][0]["kind"] = json!("\u{1b}cnew");
        });
        assert_eq!(alert, " ▲ cnew: cRack ");
    }
}
