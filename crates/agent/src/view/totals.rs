//! The numbers of the whole fleet, and what each of them leaves out, by the rules of the page (`web/src/totals.ts`).
//! `shown.json` has the cases, and `shown.rs` the test.

use super::card::{DASH, is_card, is_mac, value};
use super::shown::number;
use super::words::{self, list};
use t3th3r_proto::api::{Device, Devices, Total};

/// One sum with its name.
#[derive(Debug, Default)]
pub struct Sum {
    pub label: &'static str,
    /// A dash if nobody knows.
    pub value: String,
    /// Also with "est.".
    pub unit: String,
    /// The line below.
    pub below: String,
    /// What stays of that line in a narrow window.
    pub missing: String,
}

const PARTLY: &str = "partly measured";
/// An agent sends its steps of 10 seconds when they are over, so the newest one is never in a sum.
const OPEN_MS: u64 = 15_000;

/// Machines, cores, GPU, memory, power, cost and energy.
pub fn totals(all: &Devices) -> [Sum; 7] {
    [
        machines(all),
        cores(all),
        gpus(all),
        memory(all),
        power(all),
        cost(all),
        energy(all),
    ]
}

fn none(label: &'static str, below: &str) -> Sum {
    Sum {
        label,
        value: DASH.into(),
        below: below.into(),
        ..Sum::default()
    }
}

fn without(counted: u64, all: u64) -> String {
    match counted < all {
        true => format!("{counted} of {all} machines"),
        false => String::new(),
    }
}

fn estimated(unit: &str, total: &Total) -> String {
    let est = if total.status == "estimated" {
        " est."
    } else {
        ""
    };
    format!("{unit}{est}")
}

fn online(all: &Devices) -> impl Iterator<Item = &Device> {
    all.devices.iter().filter(|device| device.state == "online")
}

fn machines(all: &Devices) -> Sum {
    let own = &all.machines;
    let others = [
        (own.stale, "stale"),
        (own.paused, "paused"),
        (own.offline, "offline"),
    ];
    let others = others.map(|(number, state)| match number {
        0 => String::new(),
        _ => format!("{number} {state}"),
    });
    Sum {
        label: "ONLINE",
        value: own.online.to_string(),
        unit: format!("of {}", all.devices.len()),
        below: list(others.iter().map(|text| &**text)),
        missing: String::new(),
    }
}

fn cores(all: &Devices) -> Sum {
    let Some(total) = &all.totals.cpu_cores else {
        return none("CPU CORES", "");
    };
    let missing = without(total.machines, all.machines.online);
    Sum {
        label: "CPU CORES",
        value: words::whole(number(total.value)),
        unit: String::new(),
        below: missing.clone(),
        missing,
    }
}

fn gpus(all: &Devices) -> Sum {
    let (apple, other) = (&all.totals.apple_gpu_cores, &all.totals.other_gpus);
    let machines = |total: &Option<Total>| total.as_ref().map_or(0, |total| total.machines);
    let missing = without(machines(apple) + machines(other), all.machines.online);
    let counted = online(all).filter(|one| value(&one.metrics, "gpu_count").is_some());
    let cards = counted
        .flat_map(|one| one.gpus.iter().filter(|gpu| is_card(one, gpu)))
        .count();
    let others = other.as_ref().map(|other| number(other.value));
    let are_cards = others.is_some_and(|others| others > 0.0 && others == cards as f64);
    if let Some(apple) = apple {
        let one = if are_cards {
            "graphics card"
        } else {
            "other GPU"
        };
        let more = others.filter(|others| *others > 0.0);
        let more = more.map(|others| format!("and {}", words::count(others, one)));
        return Sum {
            label: "GPU",
            value: words::whole(number(apple.value)),
            unit: "cores".into(),
            below: list([&*more.unwrap_or_default(), &missing]),
            missing,
        };
    }
    let Some(others) = others else {
        return none("GPU", "");
    };
    let text = words::count(others, if are_cards { "card" } else { "GPU" });
    let (value, unit) = text.split_once(' ').unwrap_or((&text, ""));
    Sum {
        label: "GPU",
        value: value.into(),
        unit: unit.into(),
        below: missing.clone(),
        missing,
    }
}

fn memory(all: &Devices) -> Sum {
    let vram = all.totals.vram.as_ref();
    let Some(ram) = &all.totals.memory else {
        return none("MEMORY", "");
    };
    let pcs = online(all).filter(|one| !is_mac(one) && !one.gpus.is_empty());
    let (mut count, mut is_partly) = (0, false);
    for pc in pcs {
        count += 1;
        is_partly |= pc
            .gpus
            .iter()
            .any(|gpu| value(&gpu.metrics, "vram_total").is_none());
    }
    let cards = vram.map(|vram| match without(vram.machines, count) {
        text if text.is_empty() && is_partly => PARTLY.into(),
        text => text,
    });
    let cards = cards
        .filter(|text| !text.is_empty())
        .map(|text| format!("VRAM {text}"));
    let missing = without(ram.machines, all.machines.online);
    let missing = list([&*missing, &cards.unwrap_or_default()]);
    let (value, unit) =
        words::size(number(ram.value) + vram.map_or(0.0, |vram| number(vram.value)));
    let what = if vram.is_some() {
        "RAM and VRAM"
    } else {
        "RAM"
    };
    Sum {
        label: "MEMORY",
        // What is built in has no ".0", as on the cards.
        value: value.strip_suffix(".0").unwrap_or(&value).into(),
        unit: unit.into(),
        below: list([what, &missing]),
        missing,
    }
}

/// Without a machine there is nothing to measure.
fn unmeasured(label: &'static str, all: &Devices) -> Sum {
    let has_none = all.devices.is_empty();
    none(label, if has_none { "" } else { "not measured" })
}

fn power(all: &Devices) -> Sum {
    let Some(total) = &all.totals.power else {
        return unmeasured("POWER", all);
    };
    let missing = without(total.machines, all.machines.online);
    let scopes = online(all)
        .filter_map(|one| one.power.as_ref())
        .map(|power| &*power.scope);
    let parts: Vec<_> = scopes.filter(|scope| *scope != "machine").collect();
    let left_out = match parts.iter().all(|scope| *scope == "processor_and_gpus") {
        _ if parts.is_empty() => "",
        true => "PCs: CPU and GPU only",
        false => PARTLY,
    };
    Sum {
        label: "POWER",
        value: words::short(number(total.value)),
        unit: estimated("W", total),
        below: list([&*missing, left_out]),
        missing,
    }
}

/// What an hour costs. It has the machines of the power.
fn cost(all: &Devices) -> Sum {
    let Some(price) = &all.price else {
        return Sum {
            missing: "no price".into(),
            ..none("COST", "no price for today")
        };
    };
    let Some(total) = &all.totals.power else {
        return unmeasured("COST", all);
    };
    let cents = words::cost_of(number(total.value), price.cents_per_kwh);
    let (value, unit) = words::an_hour(cents);
    let missing = without(total.machines, all.machines.online);
    let month = format!("{} a month est.", words::a_month(cents));
    Sum {
        label: "COST",
        value,
        unit: format!("{unit} est."),
        below: list([&*month, &missing]),
        missing,
    }
}

/// The page also says what it costs. Here that stands in the head.
fn energy(all: &Devices) -> Sum {
    let Some(total) = &all.totals.energy_today else {
        return none("ENERGY TODAY", "");
    };
    let is_partly = all
        .devices
        .iter()
        .filter_map(|one| one.energy_today.as_ref())
        .any(|one| {
            // The hub adds it up once a minute, so the day goes only up to then.
            let day = all
                .now_ms
                .saturating_sub(one.age_ms)
                .saturating_sub(one.since_ms);
            let missing = day.saturating_sub(one.covered_ms);
            one.scope != "machine" || missing > OPEN_MS.max(day / 20)
        });
    let missing = without(total.machines, all.devices.len() as u64);
    let missing = list([&*missing, if is_partly { PARTLY } else { "" }]);
    let (value, unit) = words::energy(number(total.value));
    Sum {
        label: "ENERGY TODAY",
        value,
        unit: estimated(unit, total),
        below: missing.clone(),
        missing,
    }
}
