//! The programs below the machines, with the details of one.

use super::super::super::ask::Problem;
use super::*;
use t3th3r_proto::api::{Program, Programs};

const GB: f64 = (1 << 30) as f64;

/// What an agent sends of these: the five largest by CPU, and the five by memory in GB.
pub fn sends(one: &mut Device, scope: &'static str, all: &[(&str, f64, f64)]) {
    let first = |number: fn(&(&str, f64, f64)) -> f64| {
        let mut all = all.to_vec();
        all.sort_by(|one, other| number(other).total_cmp(&number(one)));
        let all = all.into_iter().take(5);
        let program = |(name, cpu_percent, gb): (&str, f64, f64)| Program {
            name: name.into(),
            cpu_percent,
            memory_bytes: (gb * GB) as u64,
        };
        all.map(program).collect::<Vec<_>>()
    };
    one.programs = Some(Programs {
        status: "measured".into(),
        reason: None,
        source: "example".into(),
        scope: Some(scope.into()),
        age_ms: 3_100,
        window_ms: Some(5_000),
        by_cpu: first(|(_, cpu, _)| *cpu),
        by_memory: first(|(.., gb)| *gb),
    });
}

/// The machines of the drawings with their programs. A silent one has sent none.
pub fn running(mut all: Devices) -> Devices {
    let online = all
        .devices
        .iter_mut()
        .filter(|one| one.state != "offline" && one.state != "paused");
    for one in online {
        let (scope, programs): (_, &[_]) = match &*one.name {
            "Studio" => (
                "account",
                &[
                    ("model-server", 21.4, 24.6),
                    ("python3", 9.1, 1.1),
                    ("Example Browser", 5.2, 4.1),
                    ("Example Editor", 2.3, 1.9),
                    ("Terminal", 0.6, 0.4),
                    ("Example Photos", 0.3, 3.3),
                    ("com.apple.WebKit.WebContent", 0.5, 2.6),
                    ("Example Notes", 0.2, 2.2),
                ],
            ),
            "Desk" => (
                "machine",
                &[
                    ("model-server", 23.8, 9.7),
                    ("Example Game", 4.4, 2.6),
                    ("Example Browser", 2.9, 2.2),
                    ("svchost", 1.2, 0.9),
                    ("node", 0.7, 0.5),
                    ("Example Photos", 0.2, 1.4),
                    ("Example Launcher", 0.3, 1.1),
                ],
            ),
            "Laptop" => (
                "account",
                &[
                    ("Example Browser", 8.3, 3.2),
                    ("Example Mail", 1.9, 0.8),
                    ("Example Music", 1.4, 0.5),
                    ("Terminal", 0.8, 0.3),
                    ("node", 0.5, 0.4),
                    ("com.apple.WebKit.WebContent", 0.3, 1.2),
                    ("Example Photos", 0.1, 0.9),
                    ("Example Notes", 0.2, 0.6),
                ],
            ),
            "DESKTOP-EXAMPLE" => {
                one.programs = devices(FOUR).devices[1].programs.clone();
                continue;
            }
            _ => continue,
        };
        sends(one, scope, programs);
    }
    all
}

/// So many machines with ten programs each.
fn many(machines: usize) -> Devices {
    let names = (1..=machines).map(|number| named(studio(), &format!("Rack {number}")));
    let mut all = fleet(&names.collect::<Vec<_>>(), &[]);
    for one in &mut all.devices {
        let names: Vec<_> = (0..10).map(|number| format!("program {number}")).collect();
        let program = |(index, name): (usize, &'_ String)| {
            // The first five have the CPU, and the others the memory.
            let index = index as f64;
            (
                name.clone(),
                (10.0 - index * 1.1).max(0.1),
                0.1 + index / 2.0,
            )
        };
        let programs: Vec<_> = names.iter().enumerate().map(program).collect();
        let programs: Vec<_> = programs
            .iter()
            .map(|(name, cpu, gb)| (&**name, *cpu, *gb))
            .collect();
        sends(one, "machine", &programs);
    }
    all
}

/// Names that are long, wide, empty or codes, and sizes that no computer has.
fn hostile() -> Devices {
    let mut all = fleet(&[studio(), named(desk(), "書斎のデスクトップ")], &[]);
    let programs = [
        (
            "A program with a very long name that nobody has room for (2)",
            100.0,
            1_023.9,
        ),
        (
            "書斎のとても長い名前のプログラム書斎のとても長い名前",
            99.99,
            8_000_000.0,
        ),
        (
            "\u{1b}[31m#[fg=red]\u{202e}#(date)\u{1b}]0;x\u{7}",
            0.01,
            0.01,
        ),
        ("👩‍💻👩‍💻👩‍💻👩‍💻👩‍💻👩‍💻👩‍💻👩‍💻👩‍💻", 50.0, 0.0),
        ("\u{200b}", 0.0, 104.7),
        ("e\u{301}\u{301}\u{301}\u{301}\r\n\t", 12.0, 99.9),
    ];
    for one in &mut all.devices {
        sends(one, "account", &programs);
    }
    all
}

/// The state after the hub has said this, as `watch` keeps it.
fn after(mut state: State, all: &Devices) -> State {
    state.list = list(Link::Live(all), &state);
    state
}

/// With the choice so many rows further down.
pub fn chosen_at(place: usize, state: State, all: &Devices) -> State {
    let mut state = after(state, all);
    let own = state.list.as_mut().unwrap();
    (0..place).for_each(|_| own.step(true));
    state
}

/// All programs of these machines have ended, and others have begun.
fn others(all: &Devices, later_ms: u64) -> Devices {
    let mut all = all.clone();
    all.now_ms += later_ms;
    for one in &mut all.devices {
        if one.programs.is_some() {
            sends(
                one,
                "machine",
                &[("Example Backup", 6.4, 1.2), ("Example Database", 1.6, 2.4)],
            );
        }
    }
    all
}

/// `put` stops at a text without room and at one that covers another one, and here each frame is whole.
#[test]
fn each_window_and_each_list_has_a_picture() {
    let mut one = fleet(&[studio()], &[]);
    sends(
        &mut one.devices[0],
        "account",
        &[("model-server", 21.4, 24.6)],
    );
    let mut empty = one.clone();
    sends(&mut empty.devices[0], "account", &[]);
    let mut six = running(six());
    sends(
        &mut six.devices[4],
        "machine",
        &[("Example Backup", 6.4, 1.2)],
    );
    let fleets = [
        running(alert()),
        one,
        empty,
        six,
        hostile(),
        many(1),
        many(3),
        many(20),
        devices(FOUR),
    ];
    let mut turn = 0;
    for all in &fleets {
        let past = past_of(all);
        let more = others(all, 0);
        let hidden = State {
            is_hidden: true,
            ..LIVE
        };
        let own = only(&all.devices[0].id);
        let states = [
            LIVE,
            State {
                sort: Sort::Name,
                scrolled: 1_000,
                ..LIVE
            },
            State {
                sort: Sort::Memory,
                ..own.clone()
            },
            chosen_at(1_000, LIVE, all),
            chosen_at(1, own, all),
            // These programs have left.
            chosen_at(1, LIVE, &more),
            chosen_at(1, hidden, &more),
        ];
        for columns in 38..=200 {
            for state in &states {
                // All of them take a minute. Each window has some, and the next one the others.
                turn += 1;
                if turn % 3 > 0 {
                    continue;
                }
                let rows = 12 + turn * 7 % 53;
                for link in [Link::Live(all), Link::Reconnecting(all)] {
                    if turn % 4 > 0 && matches!(link, Link::Reconnecting(_)) {
                        continue;
                    }
                    let mut grid = draw(link, &past, at(NOW), (columns, rows), state);
                    let lines = lines(&mut grid);
                    let head = lines
                        .iter()
                        .position(|line| line.starts_with("╭─ Programs "));
                    let Some(head) = head else { continue };
                    let is_whole =
                        |line: &String| line.starts_with('│') && line.ends_with(['│', '┤']);
                    let own = &lines[head + 1..rows - 2];
                    assert!(
                        own.len() >= 3 && own.iter().all(is_whole),
                        "{}",
                        lines.join("\n")
                    );
                    assert!(lines[rows - 2].starts_with('╰'), "{}", lines.join("\n"));
                }
            }
        }
    }
}

/// Somebody else sees the screen. No name stands anywhere then, also not of a program that has left the list.
#[test]
fn hidden_names_are_nowhere() {
    let mut all = fleet(&[studio(), desk(), stale(laptop())], &[]);
    for (one, own) in
        all.devices
            .iter_mut()
            .zip(["svchost", "svchost", "com.apple.WebKit.WebContent"])
    {
        let names: Vec<_> = (1..=9).map(|number| format!("Xylo {number}")).collect();
        let mut programs: Vec<_> = names.iter().map(|name| (&**name, 9.0, 9.0)).collect();
        programs.insert(1, (own, 10.0, 10.0));
        sends(one, "account", &programs);
    }
    // Also the beginning of one, as a narrow window has it.
    let has_name = |text: &str| {
        ["Xyl", "svch", "Windows s", "com.", "web p"]
            .iter()
            .any(|name| text.contains(name))
    };
    let past = past_of(&all);
    let (soon, later) = (others(&all, 1_000), others(&all, 60_000));
    for state in [
        LIVE,
        only("Desk"),
        State {
            sort: Sort::Name,
            ..LIVE
        },
    ] {
        for place in [0, 1, 1_000] {
            // They were visible until now.
            let mut state = chosen_at(place, state.clone(), &all);
            for size in [(200, 50), (120, 40), (80, 24), (45, 42), (45, 24), (38, 30)] {
                let text = |link, state: &State| {
                    lines(&mut draw(link, &past, at(NOW), size, state)).join("\n")
                };
                state.is_hidden = false;
                assert!(has_name(&text(Link::Live(&all), &state)));
                state.is_hidden = true;
                for link in [
                    Link::Live(&all),
                    Link::Live(&soon),
                    Link::Live(&later),
                    Link::Reconnecting(&all),
                ] {
                    let text = text(link, &state);
                    assert!(!has_name(&text), "{text}");
                    assert!(text.contains(" hidden "), "{text}");
                    assert!(
                        !text.contains("real name") && !text.contains("▲ Program"),
                        "{text}"
                    );
                }
            }
        }
    }
}

/// Somebody has switched them off on the machine, and then it goes away or the hub starts again and does not say so.
#[test]
fn names_that_were_switched_off_do_not_come_back() {
    let start = running(fleet(&[studio(), desk(), laptop()], &[]));
    let has_name = |text: &str| {
        ["python3", "Example Editor", "web p"]
            .iter()
            .any(|name| text.contains(name))
    };
    // "python3" of "Studio".
    let mut state = chosen_at(2, LIVE, &start);
    let off = devices(FOUR).devices[1].programs.clone();
    for (seconds, programs) in [
        (1, off.clone()),
        (2, None),
        (9, None),
        (10, off),
        (90, None),
    ] {
        let mut all = start.clone();
        all.now_ms += seconds * 1_000;
        all.devices[0].programs = programs;
        // The other two have such names too.
        for one in &mut all.devices[1..] {
            sends(one, "machine", &[("Example Backup", 6.4, 1.2)]);
        }
        let text = text(Link::Live(&all), (120, 40), &state);
        assert!(!has_name(&text), "{seconds} s\n{text}");
        assert!(text.contains("╭─ hidden ─"), "{seconds} s\n{text}");
        state = after(state, &all);
    }
    // It sends them again.
    let mut all = start;
    all.now_ms += 100_000;
    let text = text(Link::Live(&all), (120, 40), &state);
    assert!(text.contains("╭─ python3 ─"), "{text}");
}

/// What the arrows move, and what the keys say about it.
#[test]
fn the_arrows_move_the_one_list_that_needs_it() {
    let three = running(alert());
    let small = {
        let mut all = fleet(&[studio()], &[]);
        sends(
            &mut all.devices[0],
            "account",
            &[("model-server", 21.4, 24.6)],
        );
        all
    };
    let (none, large) = (alert(), many(20));
    for (all, size, expected, last) in [
        (&three, (120, 40), Arrows::Choice(10), "↑↓ Program"),
        (&small, (120, 40), Arrows::Choice(10), "↑↓ Program"),
        (&three, (120, 24), Arrows::Programs(18), "↑↓ More"),
        (&three, (116, 40), Arrows::Programs(13), "↑↓ More"),
        (&three, (45, 42), Arrows::Programs(20), "↑↓"),
        (&small, (80, 40), Arrows::Nothing, "Explain"),
        (&none, (120, 40), Arrows::Nothing, "Explain"),
        // The machines are first, and then there is no other list.
        (&large, (120, 20), Arrows::Machines(7), "↑↓ More"),
    ] {
        let link = Link::Live(all);
        let Uses {
            can_sort: has_programs,
            can_hide,
            arrows,
        } = uses(link, size, &LIVE);
        let text = text(link, size, &LIVE);
        assert_eq!(arrows, expected, "{size:?}\n{text}");
        let keys = keys(link, size, &LIVE);
        assert!(keys.ends_with(last), "{keys}");
        assert_eq!(keys.contains("s Sort"), has_programs, "{keys}");
        assert_eq!(keys.contains(" h "), can_hide, "{keys}");
        assert_eq!(text.contains(" ▼ CPU "), has_programs, "{text}");
        let explained = text_of_all(link, size);
        for (sentence, arrow) in [
            ("Choose a program", Arrows::Choice(0)),
            ("See more programs", Arrows::Programs(0)),
            ("See more machines", Arrows::Machines(0)),
        ] {
            let is_same = std::mem::discriminant(&arrow) == std::mem::discriminant(&expected);
            assert_eq!(explained.contains(sentence), is_same, "{explained}");
        }
    }
    // Hidden names have no order, and the key says what it does next.
    let hidden = State {
        is_hidden: true,
        ..LIVE
    };
    assert_eq!(
        keys(Link::Live(&three), (120, 40), &hidden),
        "q Quit s Sort m Machine h Show names t Theme ? Explain ↑↓ Program"
    );
    assert_eq!(
        keys(Link::Live(&three), (45, 42), &LIVE),
        "q Quit s Sort m Machine h t Theme ? ↑↓"
    );
    assert_eq!(
        keys(Link::Live(&three), (40, 30), &hidden),
        "q Quit s Sort m Machine h t Theme ? ↑↓"
    );
    assert_eq!(
        keys(Link::Live(&three), (38, 30), &LIVE),
        "q Quit s Sort m h t Theme ? ↑↓"
    );
}

/// The whole explanation, also what scrolls.
fn text_of_all(link: Link, size: (usize, usize)) -> String {
    let last = last_scroll(link, size, &explained(0));
    let starts = (0..=last).map(|start| text(link, size, &explained(start)));
    starts.collect::<Vec<_>>().join("\n")
}

/// The first row and the last one that stand there, and the edge that says so.
#[test]
fn the_list_scrolls_to_its_last_program() {
    let all = many(20);
    let link = Link::Live(&all);
    // With the rows of the 20 machines there are 100 columns and enough lines for both.
    let size = (100, 50);
    let Arrows::Programs(last) = uses(link, size, &LIVE).arrows else {
        panic!("{}", text(link, size, &LIVE));
    };
    let at = |scrolled| text(link, size, &State { scrolled, ..LIVE });
    let room = 200 - last;
    assert!(at(0).contains(&format!(" 1–{room} of 200 ")), "{}", at(0));
    assert!(
        at(last).contains(&format!(" {}–200 of 200 ", last + 1)),
        "{}",
        at(last)
    );
    assert_eq!(at(last), at(last + 1));
    // The same beside the details. `watch.rs` has the test of what an arrow does then.
    let all = many(3);
    let link = Link::Live(&all);
    for (place, edge) in [
        (0, " 1–10 of 30 "),
        (6, " 7–16 of 30 "),
        (1_000, " 21–30 of 30 "),
    ] {
        let state = State {
            scrolled: place,
            ..chosen_at(place, LIVE, &all)
        };
        let screen = shown(link, (120, 40), &state);
        assert!(screen.text().contains(edge), "{place}\n{}", screen.text());
        assert_eq!(screen.text().matches("▶").count(), 1, "{}", screen.text());
    }
}

/// The row is blue over its whole length, and the details are about it.
#[test]
fn the_choice_is_blue_and_has_its_details() {
    let all = running(alert());
    let state = chosen_at(1, LIVE, &all);
    let screen = shown(Link::Live(&all), (120, 40), &state);
    let rows: Vec<_> = screen.cells.chunks(120).collect();
    let is_blue = |cell: &&Shown| cell.ground == code(CHOSEN_ROW);
    let blue: Vec<_> = rows
        .iter()
        .map(|row| row.iter().filter(is_blue).count())
        .collect();
    assert_eq!(
        blue.iter().filter(|count| **count > 0).collect::<Vec<_>>(),
        [&78],
        "{}",
        screen.text()
    );
    let line = blue.iter().position(|count| *count > 0).unwrap();
    assert!(
        screen.line(line).starts_with("│ ▶ model-server"),
        "{}",
        screen.text()
    );
    assert!(screen.line(line).contains(" Studio "));
    let details: String = (0..40)
        .map(|y| screen.line(y).chars().skip(80).collect::<String>() + "\n")
        .collect();
    for text in [
        "╭─ model-server ─",
        "│ Studio  ",
        " 21% of 4",
        "24.6 GB",
        "read 3 s ago.",
        "GPU is not measured",
    ] {
        assert!(details.contains(text), "{text}\n{details}");
    }
    // Without room for them nothing is chosen.
    for size in [(116, 40), (120, 24), (80, 24)] {
        let screen = shown(Link::Live(&all), size, &state);
        assert!(!screen.text().contains('▶') && !screen.cells.iter().any(|cell| is_blue(&cell)));
    }
}

/// Of a Mac they are one number, and of some machines only the sum is known.
#[test]
fn the_details_have_the_watts_of_the_machine() {
    let mut bare = named(desk(), "Garage");
    for metrics in ["/metrics", "/gpus/0/metrics"] {
        let metrics = bare.pointer_mut(metrics).unwrap().as_object_mut();
        metrics.unwrap().retain(|name, _| {
            !["processor_power", "page_file_used", "board_power"].contains(&&**name)
        });
    }
    let mut all = running(fleet(&[studio(), bare], &[]));
    sends(
        &mut all.devices[1],
        "machine",
        &[("Example Backup", 6.4, 1.2)],
    );
    let live = Link::Live(&all);
    for (size, x) in [((120, 40), 80), ((200, 50), 120)] {
        let details = |place| {
            let screen = shown(live, size, &chosen_at(place, LIVE, &all));
            let line = |y| screen.line(y).chars().skip(x).collect::<String>();
            (0..size.1).map(line).collect::<Vec<_>>()
        };
        let of_mac = [
            "│ Whole Mac       58.0 W measured",
            "│ Swap            6.2 GB measured",
        ];
        for (place, title, parts) in [
            (0, "├─ Studio, power 58.0 W ─", &of_mac[..]),
            (2, "├─ Garage, power 286 W est. ─", &[]),
        ] {
            let lines = details(place);
            let text = lines.join("\n");
            let start = lines.iter().position(|line| line.starts_with(title));
            let start = start.unwrap_or_else(|| panic!("no {title}\n{text}"));
            let below = &lines[start + 1..];
            for (line, part) in below.iter().zip(parts) {
                assert!(line.starts_with(part), "{part}\n{text}");
            }
            let is_scale = |line: &String| line.starts_with("╰─ Power, 0–100 W ─");
            let end = below.iter().position(is_scale);
            let end = end.unwrap_or_else(|| panic!("no scale\n{text}"));
            assert!(below[end].contains("─ last 5 minutes ─╯"), "{text}");
            let graph = &below[parts.len()..end];
            assert!(graph.len() >= 2, "{text}");
            let bottom: Vec<_> = graph[graph.len() - 1].chars().collect();
            let is_block = |letter: &char| BLOCKS.contains(&&*letter.to_string());
            assert!(bottom[2..bottom.len() - 2].iter().all(is_block), "{text}");
        }
    }
    // One machine alone says it above.
    let text = text(live, (120, 60), &only("Studio"));
    assert!(!text.contains("Whole Mac"), "{text}");
}

/// Nor a word about a gap in it. The machine has numbers from after the question too.
#[test]
fn the_details_have_no_graph_without_a_history() {
    let all = running(fleet(&[studio(), desk()], &[]));
    let mut past = past_with(&all, |history| {
        let from_ms = history.from_ms + 45_000;
        history.breaks = vec![Break {
            kind: "paused".into(),
            from_ms,
            to_ms: from_ms + 40_000,
            ms: 40_000,
        }];
    });
    for has_graph in [true, false] {
        // The first program is one of "Desk".
        let screen = shown_with(Link::Live(&all), &past, (120, 40), &LIVE);
        let line = |y| screen.line(y).chars().skip(80).collect::<String>() + "\n";
        let text: String = (0..40).map(line).collect();
        for (word, is_there) in [
            ("├─ Desk, power 286 W est. ─", true),
            ("│ Gap", has_graph),
            (" Power, 0–300 W ", has_graph),
            (" last 5 minutes ─╯", has_graph),
            (" no graph ─╯", !has_graph),
        ] {
            assert_eq!(text.contains(word), is_there, "{word}\n{text}");
        }
        past.hear_history("Desk", Ok(None));
    }
}

/// It stays with its last numbers for a moment, and then the details say since when it is gone.
#[test]
fn a_program_that_left_keeps_its_details() {
    let before = running(fleet(&[studio(), desk(), laptop()], &[]));
    let state = chosen_at(2, LIVE, &before);
    // "python3" of "Studio".
    let mut all = before.clone();
    all.now_ms += 60_000;
    let lists = all.devices[0].programs.as_mut().unwrap();
    lists.by_cpu.retain(|one| one.name != "python3");
    lists.by_memory.retain(|one| one.name != "python3");
    let screen = shown(Link::Live(&all), (120, 40), &state);
    let text = screen.text();
    let since = if cfg!(target_os = "macos") {
        "Not in the list since 14:14."
    } else {
        "Not in the list now."
    };
    for text_of in [
        "╭─ python3 ─",
        since,
        "It can still run, because the",
        "Memory ",
    ] {
        assert!(text.contains(text_of), "{text_of}\n{text}");
    }
    assert!(!text.contains('▶') && !text.contains("│ python3"), "{text}");
    // The next arrow takes one that is there.
    let mut state = after(state, &all);
    state.list.as_mut().unwrap().step(true);
    assert!(
        shown(Link::Live(&all), (120, 40), &state)
            .text()
            .contains('▶')
    );
}

/// The names of the machines get shorter one after the other, and the own one is always there.
#[test]
fn the_tabs_get_shorter_with_the_window() {
    let all = running(alert());
    let tabs = |columns: usize, state: &State| {
        let text = text(Link::Live(&all), (columns, 42), state);
        let line = text
            .lines()
            .find(|line| line.contains(" Programs "))
            .unwrap()
            .to_string();
        let end = line.find(" the largest").unwrap_or(line.len());
        line[..end].trim_matches(['╭', '╮', '─', ' ']).to_string()
    };
    for (columns, state, expected) in [
        (100, LIVE, "Programs ─ All 23  Studio 8  Desk 7  Laptop 8"),
        (45, LIVE, "Programs ─ All  Studio  Desk  Laptop"),
        (38, LIVE, "Programs ─ All 23"),
        (
            100,
            only("Desk"),
            "Programs ─ All 23  Studio 8  Desk 7  Laptop 8",
        ),
        (38, only("Desk"), "Programs ─ Desk, 2 of 3"),
    ] {
        assert_eq!(tabs(columns, &state), expected, "{columns}");
    }
}

/// In a longer line the eye would lose the row on the way to the numbers.
#[test]
fn a_row_is_at_most_120_columns_long() {
    let all = running(six());
    for columns in [120, 160, 200] {
        let screen = shown(Link::Live(&all), (columns, 50), &LIVE);
        let line = (0..50).map(|y| screen.line(y));
        let line = line.into_iter().find(|line| line.contains("▼ CPU"));
        let line = line.unwrap_or_else(|| panic!("no list\n{}", screen.text()));
        let end = line.trim_end_matches(['│', ' ']).chars().count();
        assert_eq!(end, 118, "{}", screen.text());
    }
}

/// Which machine has said nothing, and why.
#[test]
fn a_list_that_is_not_there_says_why() {
    let mut off = fleet(&[desk()], &[]);
    off.devices[0].programs = devices(FOUR).devices[1].programs.clone();
    let mut both = running(fleet(&[studio(), named(desk(), "Garage"), laptop()], &[]));
    both.devices[1].programs = off.devices[0].programs.clone();
    let away = running(fleet(&[studio(), away(laptop(), "offline", 3)], &[]));
    let short = "Studio, Laptop: only one account ─ Garage: switched off";
    for (all, size, state, expected) in [
        (
            &off,
            (120, 40),
            LIVE,
            "│ Desk does not send its programs. Somebody has switched that off there.",
        ),
        (
            &alert(),
            (80, 24),
            LIVE,
            "│ No machine sends its programs yet.",
        ),
        (
            &away,
            (80, 40),
            only("Laptop"),
            "│ Laptop is offline, so it has no list.",
        ),
        (
            &away,
            (120, 40),
            LIVE,
            "╰─ On Studio only the programs of one account. ─",
        ),
        (&both, (200, 40), LIVE, short),
        (&both, (120, 40), LIVE, short),
        (&both, (80, 30), LIVE, short),
        (
            &both,
            (71, 40),
            LIVE,
            "╰─ Studio, Laptop: only one account ─",
        ),
        (
            &both,
            (120, 40),
            only("Garage"),
            "│ Garage does not send its programs.",
        ),
    ] {
        let text = text(Link::Live(all), size, &state);
        assert!(text.contains(expected), "{expected}\n{text}");
    }
}

/// Old programs would look like those of now.
#[test]
fn without_the_hub_there_is_no_program() {
    let all = running(alert());
    let state = chosen_at(1, LIVE, &all);
    for problem in [
        Problem::NotRunning,
        Problem::NoAnswer,
        Problem::OtherVersion,
    ] {
        let link = Link::Gone(problem, Some(&all));
        let text = text(link, (120, 40), &state);
        assert!(
            !text.contains("model-server") && !text.contains(" Programs "),
            "{text}"
        );
        assert_eq!(uses(link, (120, 40), &state).arrows, Arrows::Nothing);
        assert!(list(link, &state).is_none());
    }
}

/// The dark part of the bar is the rest of the machine, and it has a sign of its own without colors.
#[test]
fn the_rest_of_the_machine_is_behind_the_program() {
    let mut all = running(fleet(&[desk()], &[]));
    let mut past = Past::default();
    past.hear(Some(&all), Instant::now());
    let mut own = history(&all.devices[0], all.now_ms);
    for point in own.series[0].pieces.iter_mut().flatten() {
        *point = Point::Sample([shown::number(point_at(point)), 50.0].map(Value::Real));
    }
    past.hear_history("Desk", Ok(Some(own)));
    sends(
        &mut all.devices[0],
        "machine",
        &[("model-server", 25.0, 8.0)],
    );
    let grid = draw(Link::Live(&all), &past, at(NOW), (120, 40), &LIVE);
    let mut screen = Screen::new((120, 40), true);
    screen.read(changes(None, &grid, Colors::None).as_bytes());
    let text = screen.text();
    // 15 cells: a quarter and a half, and 19.4 of 32 GB.
    assert!(
        text.contains("│ CPU  ███▊▒▒▒▒░░░░░░░      25% of 50%"),
        "{text}"
    );
    assert!(
        text.contains("│ RAM  ███▊▒▒▒▒▒░░░░░░  8.0 of 19.4 GB"),
        "{text}"
    );
}

#[test]
fn old_programs_are_gray() {
    let all = running(fleet(&[studio(), desk(), stale(laptop())], &[]));
    let colors = [CPU, MEMORY, POWER, WHITE, CYAN, SORTED, LINK, BLUE].map(code);
    let is_gray = |cells: &[Shown]| {
        cells.iter().all(|cell| {
            (cell.text == " " || !colors.contains(&cell.ink)) && cell.ground != code(CHOSEN_ROW)
        })
    };
    // The first program of "Laptop".
    let state = chosen_at(3, LIVE, &all);
    for size in [(120, 40), (80, 24), (45, 42)] {
        let live = shown(Link::Live(&all), size, &state);
        let top = (0..size.1)
            .find(|y| live.line(*y).contains(" Programs "))
            .unwrap();
        for (y, row) in live
            .cells
            .chunks(size.0)
            .enumerate()
            .take(size.1 - 2)
            .skip(top + 2)
        {
            // Without the frame, the details and the chosen row.
            let line: String = live.line(y).chars().take(80).collect();
            let own = &row[1..size.0.min(79) - 1];
            assert_eq!(
                is_gray(own),
                line.contains("Laptop") && !line.contains('▶'),
                "{line}"
            );
        }
        let old = shown(Link::Reconnecting(&all), size, &state);
        assert!(
            is_gray(&old.cells[top * size.0..size.0 * (size.1 - 1)]),
            "{}",
            old.text()
        );
        assert_eq!(old.text().contains('▶'), size.0 == 120);
    }
}
