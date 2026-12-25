//! What a terminal shows of an answer of the hub, by the rules of the page.

use super::words;
use t3th3r_proto::api::{Alert, Device, Devices, Total, Totals, Value};

/// The shape before a machine. The page draws the same ones.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sign {
    Online,
    Stale,
    Paused,
    Offline,
    /// Somebody has to do something.
    Look,
    Unknown,
}

pub struct State {
    pub sign: Sign,
    pub word: String,
    /// How long ago the hub has heard it, if that belongs to the word.
    pub age: Option<String>,
}

pub fn state(device: &Device, now_ms: u64) -> State {
    let is = |sign, word: &str, age| State {
        sign,
        word: word.into(),
        age,
    };
    if device
        .problems
        .iter()
        .any(|problem| problem == "unsupported_version")
    {
        return is(Sign::Look, "update needed", None);
    }
    match &*device.state {
        "stale" if !has_reading(device) => is(Sign::Stale, "waiting", None),
        "stale" => {
            let seen = device.last_seen_ms;
            let age = seen.map(|seen| words::old(now_ms.saturating_sub(seen)));
            is(Sign::Stale, "stale", age)
        }
        "online" => is(Sign::Online, "online", None),
        "paused" => is(Sign::Paused, "paused", None),
        "offline" => is(Sign::Offline, "offline", None),
        other => is(Sign::Unknown, words::visible(other).trim(), None),
    }
}

fn has_reading(device: &Device) -> bool {
    let gpus = device.gpus.iter().flat_map(|gpu| gpu.metrics.values());
    // Only hardware has no age.
    let mut all = device.metrics.values().chain(gpus);
    all.any(|metric| metric.age_ms.is_some())
}

/// The most important one first.
const ORDER: [&str; 4] = ["offline", "heat", "memory_pressure", "stale"];

/// What each alert says, in this order.
pub fn alerts(all: &Devices) -> Vec<String> {
    let mut alerts: Vec<_> = all.alerts.iter().collect();
    let rank = |kind: &str| ORDER.iter().position(|known| *known == kind);
    alerts.sort_by_key(|alert| rank(&alert.kind).unwrap_or(ORDER.len()));
    let text = |alert: &Alert| {
        let device = all.devices.iter().find(|device| device.id == alert.device);
        let name = words::name(device.map_or("", |device| &device.name));
        words::alert(&alert.kind, &name)
    };
    alerts.into_iter().map(text).collect()
}

/// The watts of all machines that are on, and what they cost. None if nobody knows. A cost is always an
/// estimate.
pub struct Sums {
    pub watts: Option<String>,
    /// Whether the watts are an estimate.
    pub is_estimated: bool,
    /// The cost of an hour, and its unit.
    pub an_hour: Option<(String, &'static str)>,
    /// The cost since midnight.
    pub today: Option<String>,
}

pub fn sums(all: &Devices) -> Sums {
    let Totals {
        power,
        energy_today,
        ..
    } = &all.totals;
    let number = |total: &Total| match total.value {
        Value::Whole(value) => value as f64,
        Value::Real(value) => value,
    };
    let cost = |total: &Option<Total>| {
        let price = all.price.as_ref()?.cents_per_kwh;
        Some(words::cost_of(number(total.as_ref()?), price))
    };
    Sums {
        watts: power.as_ref().map(|power| words::watts(number(power))),
        is_estimated: power
            .as_ref()
            .is_some_and(|power| power.status == "estimated"),
        an_hour: cost(power).map(words::an_hour),
        today: cost(energy_today).map(words::dollars),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;
    use serde_json::{Value as Json, json};

    /// The page has a test that reads the same cases (web/tests/unit/shown.test.ts). So a change of a text here is
    /// red there, until both say the same.
    const CASES: &str = include_str!("../../../proto/tests/fixtures/shown.json");
    const DEVICES: &str = include_str!("../../../hub/tests/fixtures/devices.json");
    const HARD: &str = include_str!("../../../hub/tests/fixtures/devices-hard.json");

    #[derive(Deserialize)]
    struct Case {
        rule: String,
        #[serde(rename = "in")]
        from: Json,
        out: Json,
    }

    fn cost(value: &Json, price: &Json) -> f64 {
        words::cost_of(value.as_f64().unwrap(), price.as_f64().unwrap())
    }

    fn an_hour(cents: f64) -> String {
        let (value, unit) = words::an_hour(cents);
        format!("{value} {unit}")
    }

    /// All numbers from 0.00 to 99.99, but only those at which the text becomes another one.
    fn changes(text: impl Fn(f64) -> String) -> Json {
        let (mut last, mut all) = (String::new(), Vec::new());
        for value in (0..10_000).map(|number| f64::from(number) / 100.0) {
            let own = text(value);
            if own != last {
                all.push(format!("{value:.2}: {own}"));
                last = own;
            }
        }
        json!(all)
    }

    /// The sign and the words.
    fn said_state(device: &Device, all: &Devices) -> [String; 2] {
        let State { sign, word, age } = state(device, all.now_ms);
        let word = age.map_or(word.clone(), |age| format!("{word} {age}"));
        [format!("{sign:?}").to_lowercase(), word]
    }

    fn said_sums(all: &Devices) -> Json {
        let sums = sums(all);
        let est = if sums.is_estimated { " est." } else { "" };
        let an_hour = sums
            .an_hour
            .map(|(value, unit)| format!("{value} {unit} est."));
        json!([
            sums.watts.map(|watts| format!("{watts} W{est}")),
            an_hour,
            sums.today
        ])
    }

    /// One of the two frozen answers of the hub, as it is.
    fn answer(name: &Json) -> Json {
        let text = match name.as_str().unwrap() {
            "devices" => DEVICES,
            "devices-hard" => HARD,
            name => panic!("no answer has the name {name}"),
        };
        let all: Devices = serde_json::from_str(text).unwrap();
        let machine = |device: &Device| {
            let [sign, word] = said_state(device, &all);
            [words::name(&device.name), sign, word]
        };
        let machines: Vec<_> = all.devices.iter().map(machine).collect();
        json!({"machines": machines, "alerts": alerts(&all), "sums": said_sums(&all)})
    }

    fn state_of(from: &Json) -> Json {
        let mut all: Devices = serde_json::from_str(HARD).unwrap();
        let device = &mut all.devices[0];
        device.state = from["state"].as_str().unwrap().to_string().into();
        let seen = from["seen_ms_ago"].as_i64();
        device.last_seen_ms = seen.map(|ago| all.now_ms.checked_add_signed(-ago).unwrap());
        device.problems = serde_json::from_value(from["problems"].clone()).unwrap();
        if from["readings"] == false {
            device.metrics.clear();
        }
        json!(said_state(&all.devices[0], &all))
    }

    fn alerts_of(from: &Json) -> Json {
        let mut all: Devices = serde_json::from_str(DEVICES).unwrap();
        for (device, name) in all
            .devices
            .iter_mut()
            .zip(from["names"].as_array().unwrap())
        {
            device.name = name.as_str().unwrap().into();
        }
        let alerts: Vec<(String, usize)> = serde_json::from_value(from["alerts"].clone()).unwrap();
        let alert = |(kind, index): (String, usize)| Alert {
            kind: kind.into(),
            device: match all.devices.get(index) {
                Some(device) => device.id.clone(),
                None => "unknown".into(),
            },
            since_ms: None,
        };
        all.alerts = alerts.into_iter().map(alert).collect();
        json!(super::alerts(&all))
    }

    fn sums_of(from: &Json) -> Json {
        let mut all: Json = serde_json::from_str(DEVICES).unwrap();
        for (path, value) in [
            ("/totals/power", &from["watts"]),
            ("/totals/energy_today", &from["watt_hours"]),
        ] {
            let sum = all.pointer_mut(path).unwrap();
            match value.is_null() {
                true => *sum = Json::Null,
                false => sum["value"] = value.clone(),
            }
        }
        if !from["watts"].is_null() {
            all["totals"]["power"]["status"] = from["status"].clone();
        }
        match from["cents"].is_null() {
            true => all["price"] = Json::Null,
            false => all["price"]["cents_per_kwh"] = from["cents"].clone(),
        }
        said_sums(&serde_json::from_value(all).unwrap())
    }

    #[test]
    fn the_terminal_says_what_the_page_says() {
        let cases: Vec<Case> = serde_json::from_str(CASES).unwrap();
        assert!(!cases.is_empty());
        let mut wrong = Vec::new();
        for Case { rule, from, out } in cases {
            let said = match &*rule {
                "watts" => json!(words::watts(from.as_f64().unwrap())),
                "watts from 0.00 to 99.99" => changes(words::watts),
                "cost of an hour" => json!(an_hour(cost(&from["watts"], &from["cents"]))),
                // At 20 cents, 50 W cost one cent.
                "cents an hour from 0.00 to 99.99" => {
                    changes(|cents| an_hour(words::cost_of(cents * 50.0, 20.0)))
                }
                "cost of a day" => {
                    json!(words::dollars(cost(&from["watt_hours"], &from["cents"])))
                }
                "name" => json!(words::name(from.as_str().unwrap())),
                "state" => state_of(&from),
                "alerts" => alerts_of(&from),
                "sums" => sums_of(&from),
                "answer" => answer(&from),
                _ => panic!("nobody here knows the rule \"{rule}\""),
            };
            if said != out {
                wrong.push(format!("{rule} {from}: {said} instead of {out}"));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}
