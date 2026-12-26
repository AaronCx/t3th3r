//! What the live view says about one machine, by the rules of the card on the page (`web/src/card.ts`). `shown.json`
//! has the cases, and `shown.rs` the test.

use super::shown::{Metrics, Readings, has_reading, number};
use super::words;
use t3th3r_proto::api::{Alert, Device, Gpu, Metric};

pub const DASH: &str = "—";
/// Of a PC without a GPU. A dash would say that nobody knows.
pub const NONE: &str = "none";

/// What a number is about, for its color and its place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Cpu,
    Gpu,
    /// And the swap of a Mac.
    Ram,
    Vram,
    PageFile,
    Heat,
    Power,
    Cost,
    Fan,
}

/// A number with its name.
#[derive(Clone, Debug)]
pub struct Field {
    pub kind: Kind,
    pub label: String,
    /// `DASH` or `NONE` if there is no number.
    pub value: String,
    pub unit: String,
    /// Whether "est." belongs behind the unit.
    pub is_estimated: bool,
    /// The percent of its bar. None if it has no bar.
    pub bar: Option<f64>,
    /// A word about the value, or why there is none.
    pub note: String,
    /// Somebody should look at it.
    pub is_high: bool,
}

impl Field {
    fn new(kind: Kind, label: &str, value: impl Into<String>, unit: &str) -> Self {
        Self {
            kind,
            label: label.into(),
            value: value.into(),
            unit: unit.into(),
            is_estimated: false,
            bar: None,
            note: String::new(),
            is_high: false,
        }
    }

    fn none(kind: Kind, label: &str, note: String) -> Self {
        Self {
            note,
            ..Self::new(kind, label, DASH, "")
        }
    }

    pub fn has_number(&self) -> bool {
        self.value != DASH && self.value != NONE
    }
}

#[derive(Debug)]
pub struct Card {
    pub is_mac: bool,
    /// What is built in, such as "12 CPU cores", without the parts that nobody knows.
    pub hardware: Vec<String>,
    /// CPU, GPU, RAM, and one of VRAM, swap and page file.
    pub bars: [Field; 4],
    pub heat: Field,
    pub power: Field,
    pub cost: Field,
    pub fan: Option<Field>,
    /// How long it runs.
    pub up: Option<String>,
    /// What is in the watts of a PC, and its page file.
    pub parts: Vec<Field>,
    /// It sends nothing now.
    pub is_silent: bool,
    /// Its numbers are some seconds old. Its state can say something that is more important.
    pub is_old: bool,
    /// What there is to say then, and whether that is orange.
    pub foot: Vec<(String, bool)>,
    pub problem: String,
}

const CARD_BYTES: f64 = (2_u64 << 30) as f64;

/// Whether this is a graphics card. A processor can contain a GPU, which has little memory of its own.
pub fn is_card(device: &Device, gpu: &Gpu) -> bool {
    !is_mac(device) && value(&gpu.metrics, "vram_total").is_some_and(|bytes| bytes >= CARD_BYTES)
}

/// Whether it has no numbers now. The hub takes those of a machine away that is offline or paused.
pub fn is_silent(device: &Device) -> bool {
    matches!(&*device.state, "offline" | "paused")
        || device.state == "stale" && !has_reading(device)
}

pub fn is_mac(device: &Device) -> bool {
    device.platform.as_deref() == Some("macos")
}

pub fn value(metrics: &Metrics, name: &str) -> Option<f64> {
    metrics.get(name)?.value.map(number)
}

pub fn main_gpu(device: &Device) -> Option<&Gpu> {
    let key = device.main_gpu.as_ref()?;
    device.gpus.iter().find(|gpu| gpu.key == *key)
}

/// `own` are the readings of the same machine.
pub fn card(device: &Device, own: &Readings, alerts: &[Alert], now_ms: u64) -> Card {
    let is_silent = is_silent(device);
    let problems = &device.problems;
    let problem = match problems.iter().any(|one| one == "unsupported_version") {
        true => Some("unsupported_version"),
        false => problems.first().map(|one| &**one),
    };
    let up = value(&device.metrics, "uptime").filter(|_| !is_silent);
    let power = power(device, own, is_silent);
    Card {
        is_mac: is_mac(device),
        hardware: hardware(device),
        bars: bars(device, own, is_silent),
        heat: heat(device, own, is_silent),
        cost: match &own.an_hour {
            Some((value, unit)) => Field {
                is_estimated: true,
                ..Field::new(Kind::Cost, "Cost", value, unit)
            },
            None => Field::none(Kind::Cost, "Cost", String::new()),
        },
        power,
        fan: if is_silent { None } else { fan(device) },
        up: up.map(words::duration),
        parts: if is_silent { vec![] } else { parts(device) },
        is_silent,
        is_old: device.state == "stale",
        foot: if is_silent {
            foot(device, alerts, now_ms)
        } else {
            vec![]
        },
        problem: problem.map_or(String::new(), words::problem),
    }
}

fn hardware(device: &Device) -> Vec<String> {
    let of = |name| value(&device.metrics, name);
    let cores = of("cpu_physical_cores").map(|number| words::count(number, "CPU core"));
    let ram = of("memory_total").map(words::installed);
    let all = if is_mac(device) {
        let chip = device.facts.cpu_name.as_ref();
        let gpu = main_gpu(device).and_then(|gpu| value(&gpu.metrics, "cores"));
        let gpu = gpu.map(|number| words::count(number, "GPU core"));
        [
            chip.map(|chip| words::visible(&chip.value)),
            cores,
            gpu,
            ram,
        ]
    } else {
        let cards = device.gpus.iter().filter(|gpu| is_card(device, gpu));
        let sizes: Vec<_> = cards
            .filter_map(|gpu| value(&gpu.metrics, "vram_total"))
            .collect();
        let largest = words::installed(sizes.iter().copied().fold(0.0, f64::max));
        let gpus = match sizes.len() {
            0 if !device.gpus.is_empty() => Some(words::count(device.gpus.len() as f64, "GPU")),
            0 => (of("gpu_count") == Some(0.0)).then(|| "no GPU".into()),
            1 => Some(format!("1 graphics card with {largest}")),
            many => Some(format!("{many} graphics cards, the largest with {largest}")),
        };
        [cores, gpus, ram, None]
    };
    all.into_iter()
        .flatten()
        .filter(|part| !part.is_empty())
        .collect()
}

/// Of a silent machine the state says already why there is no value.
fn why(is_silent: bool, metric: Option<&Metric>) -> String {
    match is_silent {
        true => String::new(),
        false => words::reason(metric.and_then(|metric| metric.reason.as_deref())),
    }
}

fn bars(device: &Device, own: &Readings, is_silent: bool) -> [Field; 4] {
    let of = |name: &str| device.metrics.get(name);
    let main = main_gpu(device);
    let of_gpu = |name: &str| main.and_then(|gpu| gpu.metrics.get(name));
    let read = |metric: Option<&Metric>| {
        metric
            .and_then(|metric| metric.value)
            .map(number)
            .filter(|_| !is_silent)
    };
    let is_high = |metric: Option<&Metric>| metric.is_some_and(|metric| metric.high);
    let usage = |kind, label, value: Option<super::shown::Reading>, metric| match value {
        Some(own) => Field {
            is_estimated: is_estimated(metric),
            bar: Some(own.value),
            is_high: own.is_high,
            ..Field::new(kind, label, words::percent(own.value), "")
        },
        None => Field {
            bar: is_silent.then_some(0.0),
            ..Field::none(kind, label, why(is_silent, metric))
        },
    };
    // The size is hardware, so it always stays.
    let share = |kind, label, metric, total: Option<f64>, pressure| {
        let (used, unit) = match (read(metric), total) {
            (Some(bytes), Some(total)) => words::memory(bytes, total),
            (Some(bytes), None) => {
                let (value, unit) = words::size(bytes);
                (value, unit.into())
            }
            (None, total) => {
                let unit = total.map(|total| format!("of {}", words::installed(total)));
                (DASH.into(), unit.unwrap_or_default())
            }
        };
        let field = Field::new(kind, label, used, &unit);
        match read(metric) {
            Some(bytes) => Field {
                is_estimated: is_estimated(metric),
                bar: total
                    .filter(|total| *total > 0.0)
                    .map(|total| bytes * 100.0 / total),
                note: read(pressure).map_or(String::new(), words::pressure),
                is_high: is_high(metric) || is_high(pressure),
                ..field
            },
            None => Field {
                bar: Some(0.0),
                note: why(is_silent, metric),
                ..field
            },
        }
    };
    let size = |kind, label, metric| match read(metric) {
        Some(bytes) => {
            let (value, unit) = words::size(bytes);
            Field {
                is_estimated: is_estimated(metric),
                is_high: is_high(metric),
                ..Field::new(kind, label, value, unit)
            }
        }
        None => Field::none(kind, label, why(is_silent, metric)),
    };

    let is_mac = is_mac(device);
    let gpu = match (is_mac, main) {
        (true, _) => usage(Kind::Gpu, "GPU", own.gpu, of_gpu("active_residency")),
        (_, Some(_)) => usage(Kind::Gpu, "GPU", own.gpu, of_gpu("busiest_engine_usage")),
        _ if read(of("gpu_count")) == Some(0.0) => Field {
            note: "no GPU in here".into(),
            ..Field::new(Kind::Gpu, "GPU", NONE, "")
        },
        _ => usage(Kind::Gpu, "GPU", None, of("gpu_count")),
    };
    let vram = main.and_then(|gpu| value(&gpu.metrics, "vram_total"));
    let vram = vram.filter(|total| *total > 0.0);
    let total = value(&device.metrics, "memory_total");
    [
        usage(Kind::Cpu, "CPU", own.cpu, of("cpu_usage")),
        gpu,
        share(
            Kind::Ram,
            "RAM",
            of("memory_used"),
            total,
            of("memory_pressure"),
        ),
        match vram {
            _ if is_mac => size(Kind::Ram, "Swap", of("swap_used")),
            Some(_) => share(Kind::Vram, "VRAM", of_gpu("vram_used"), vram, None),
            None => size(Kind::PageFile, "Page file", of("page_file_used")),
        },
    ]
}

fn is_estimated(metric: Option<&Metric>) -> bool {
    metric.is_some_and(|metric| metric.status == "estimated")
}

fn heat(device: &Device, own: &Readings, is_silent: bool) -> Field {
    let level = value(&device.metrics, "thermal_state");
    let level = level
        .filter(|_| is_mac(device) && !is_silent)
        .map(words::heat);
    let main = main_gpu(device);
    let metric = match is_mac(device) {
        true => device.metrics.get("die_temperature"),
        false => main.and_then(|gpu| gpu.metrics.get("temperature")),
    };
    let field = match (
        own.heat.as_ref().and_then(|heat| heat.degrees.as_ref()),
        level,
    ) {
        (Some(degrees), level) => Field {
            is_estimated: is_estimated(metric),
            note: match level {
                Some(level) => level,
                None if is_mac(device) => String::new(),
                None if main.is_some_and(|gpu| is_card(device, gpu)) => "graphics card".into(),
                None => "GPU".into(),
            },
            ..Field::new(Kind::Heat, "Heat", degrees, "°C")
        },
        (None, Some(level)) => Field::new(Kind::Heat, "Heat", level, ""),
        (None, None) => {
            let reason = metric.and_then(|metric| metric.reason.as_deref());
            let has_none = !is_silent && matches!(reason, None | Some("not_present"));
            let note = if has_none {
                "no sensor".into()
            } else {
                why(is_silent, metric)
            };
            Field::none(Kind::Heat, "Heat", note)
        }
    };
    Field {
        is_high: own.heat.as_ref().is_some_and(|heat| heat.is_high),
        ..field
    }
}

fn power(device: &Device, own: &Readings, is_silent: bool) -> Field {
    let Some((watts, power)) = own.watts.as_ref().zip(device.power.as_ref()) else {
        return Field::none(Kind::Power, "Power", why(is_silent, None));
    };
    let measured = device
        .gpus
        .iter()
        .filter(|gpu| value(&gpu.metrics, "board_power").is_some());
    Field {
        is_estimated: own.is_estimated,
        note: words::scope(&power.scope, measured.count() > 1),
        ..Field::new(Kind::Power, "Power", watts, "W")
    }
}

fn fan(device: &Device) -> Option<Field> {
    let (label, metric) = match is_mac(device) {
        true => ("Fan", device.metrics.get("system_fan_speed")),
        false => ("GPU fan", main_gpu(device)?.metrics.get("fan_speed")),
    };
    let metric = metric.filter(|metric| metric.reason.as_deref() != Some("not_present"))?;
    Some(match metric.value.map(number) {
        Some(speed) => Field::new(Kind::Fan, label, words::whole(speed), "rpm"),
        None => Field::none(Kind::Fan, label, String::new()),
    })
}

/// Of a Mac, one number is the whole machine. Its frame has it already, and also the swap.
fn parts(device: &Device) -> Vec<Field> {
    if is_mac(device) {
        return vec![];
    }
    let main = main_gpu(device);
    // The main one first.
    let mut gpus: Vec<_> = device.gpus.iter().enumerate().collect();
    gpus.sort_by_key(|(_, gpu)| main.is_none_or(|main| main.key != gpu.key));
    let watts = |gpu: &'_ Gpu| gpu.metrics.get("board_power").cloned();
    gpus.retain(|(_, gpu)| watts(gpu).is_some());
    let has_many = gpus.len() > 1;
    let labels = gpus.iter().map(|(index, gpu)| match has_many {
        true => gpu_name(device, *index),
        false => kind(device, gpu).into(),
    });
    let gpus = labels.zip(gpus.iter().map(|(_, gpu)| watts(gpu)));
    let gpus = gpus.map(|(label, watts)| (Kind::Power, label, watts));
    let own = |name: &str| device.metrics.get(name).cloned();
    let more = [
        (Kind::Power, "Processor", "processor_power"),
        (Kind::PageFile, "Page file", "page_file_used"),
    ];
    let more = more.map(|(kind, label, name)| (kind, label.to_string(), own(name)));
    let all = gpus.chain(more);
    all.filter_map(|(kind, label, metric)| Some(part(kind, &label, &metric?)))
        .collect()
}

/// The same of a Mac, for the details of a program. They have no other place for it.
pub fn whole_mac(device: &Device) -> Vec<Field> {
    let all = [
        (Kind::Power, "Whole Mac", "system_power"),
        (Kind::Ram, "Swap", "swap_used"),
    ];
    let all = all.into_iter();
    all.filter_map(|(kind, label, name)| Some(part(kind, label, device.metrics.get(name)?)))
        .collect()
}

fn part(kind: Kind, label: &str, metric: &Metric) -> Field {
    let note = match &*metric.status {
        "measured" => "measured".into(),
        "estimated" => "estimate".into(),
        // "Processor: none here" would say that the machine has no processor.
        "unavailable"
            if metric.unit == "watts" && metric.reason.as_deref() == Some("not_present") =>
        {
            "not measured here".into()
        }
        "unavailable" => why(false, Some(metric)),
        other => words::visible(other),
    };
    let (value, unit) = match metric.value.map(number) {
        Some(value) if metric.unit == "watts" => (words::short(value), "W"),
        Some(value) => words::size(value),
        None => (DASH.into(), ""),
    };
    Field {
        note,
        ..Field::new(kind, label, value, unit)
    }
}

fn kind(device: &Device, gpu: &Gpu) -> &'static str {
    if is_card(device, gpu) {
        "Graphics card"
    } else {
        "GPU"
    }
}

/// Those with the same name have a number.
fn gpu_name(device: &Device, index: usize) -> String {
    let name = |gpu: &Gpu| {
        let name = gpu.name.as_ref().map(|name| words::visible(&name.value));
        let name = name.unwrap_or_default().trim().to_string();
        if name.is_empty() {
            kind(device, gpu).into()
        } else {
            name
        }
    };
    let names: Vec<_> = device.gpus.iter().map(name).collect();
    let own = &names[index];
    let same = |names: &[String]| names.iter().filter(|name| *name == own).count();
    match same(&names) {
        1 => own.clone(),
        _ => format!("{own} ({})", same(&names[..=index])),
    }
}

fn at(text: &str, ms: u64, now_ms: u64) -> String {
    match words::clock(ms, now_ms) {
        Some(time) => format!("{text} {time}"),
        None => text.into(),
    }
}

/// When the hub has heard it last.
pub fn seen(device: &Device, now_ms: u64) -> String {
    match device.last_seen_ms {
        Some(seen) => at("Last seen", seen, now_ms),
        None => "never seen".into(),
    }
}

/// When the hub has heard it, and whether its silence makes an alert.
fn foot(device: &Device, alerts: &[Alert], now_ms: u64) -> Vec<(String, bool)> {
    if device.state == "paused" {
        let since = device
            .last_seen_ms
            .map_or("Paused".into(), |seen| at("Paused since", seen, now_ms));
        return vec![(since, false), ("No alert in a pause".into(), false)];
    }
    let mut all = vec![(seen(device, now_ms), false)];
    if device.state != "offline" {
        return all;
    }
    let is_own = |alert: &&Alert| alert.device == device.id && alert.kind == "offline";
    if let Some(alert) = alerts.iter().find(is_own) {
        let text = match alert.since_ms {
            Some(since) => at("silent since", since, now_ms),
            None => "silent, beginning not known".into(),
        };
        all.push((text, true));
        return all;
    }
    let form = device.facts.form_factor.as_ref().map(|form| &*form.value);
    all.extend(match form {
        Some("laptop") => Some(("Laptops may sleep, no alert".into(), false)),
        // It would have an alert if somebody had not paired it with `--may-sleep`.
        Some("desktop") => Some(("may sleep, no alert".into(), false)),
        _ => None,
    });
    all
}
