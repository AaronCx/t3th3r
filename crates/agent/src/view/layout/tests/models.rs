//! The model servers and their models, beside everything else.

use super::*;
use crate::view::models::{draw_edge, draw_short};

const CASES: &str = include_str!("../../../../../proto/tests/fixtures/shown.json");
const COLUMNS: [usize; 9] = [38, 45, 47, 76, 83, 101, 102, 108, 120];
const ROWS: [usize; 5] = [13, 24, 31, 42, 49];

/// A server with so many models.
fn up(count: usize) -> Json {
    let names: Vec<_> = (0..count)
        .map(|one| format!("example-chat-{one:02}:8b"))
        .collect();
    let names: Vec<_> = names.iter().map(|name| &**name).collect();
    server("ollama", 11_434, "up", Some(4), &names)
}

fn silent_port(port: u16, state: &str) -> Json {
    server("unknown", port, state, None, &[])
}

/// Port 8080 needs somebody too.
fn beside(count: usize) -> Vec<Json> {
    vec![up(count), silent_port(8_080, "no_answer")]
}

/// "Studio" with these servers, and so many other machines.
fn with(list: &[Json], others: usize) -> Devices {
    let others = (0..others).map(|index| named(desk(), &format!("Rack {index}")));
    let all: Vec<_> = [serving(studio(), list)]
        .into_iter()
        .chain(others)
        .collect();
    fleet(&all, &[])
}

fn sizes() -> impl Iterator<Item = (usize, usize)> {
    COLUMNS
        .into_iter()
        .flat_map(|columns| ROWS.map(|rows| (columns, rows)))
}

fn has_models(all: &Devices, size: (usize, usize)) -> bool {
    let plan = plan(size, &shown::fleet(all).machines);
    plan.has_models || plan.form == Form::Full
}

/// The lower edge of the first frame.
fn edge(all: &Devices, past: &Past, size: (usize, usize)) -> String {
    let lines = lines(&mut draw(Link::Live(all), past, at(NOW), size, &LIVE));
    let mut edges = lines.into_iter().filter(|line| line.starts_with('╰'));
    edges.next().unwrap()
}

/// `put` stops at a text that has no room or covers another one. Each second size, because it takes long.
#[test]
fn each_case_has_its_place_in_each_window() {
    let cases: Vec<Json> = serde_json::from_str(CASES).unwrap();
    for case in cases.iter().filter(|case| case["rule"] == "servers") {
        let mut one = studio();
        one["servers"] = case["in"]["servers"].clone();
        for is_hidden in [false, true] {
            let state = State { is_hidden, ..LIVE };
            for all in [
                fleet(&[one.clone()], &[]),
                fleet(
                    &[one.clone(), stale(named(one.clone(), "Rack")), desk()],
                    &[],
                ),
            ] {
                for size in sizes().step_by(2).filter(|size| has_models(&all, *size)) {
                    let text = text(Link::Live(&all), size, &state);
                    assert!(!is_hidden || !text.contains("xample-"), "{text}");
                }
            }
        }
    }
}

#[test]
fn a_server_that_needs_somebody_is_on_the_screen() {
    let bad = |state: &str, age| server("ollama", 65_535, state, age, &[]);
    let old = |state: &str| server("ollama", 11_434, state, Some(20), &["example-chat:8b"]);
    for (name, list) in [
        ("port 8080", vec![up(1), silent_port(8_080, "no_answer")]),
        ("port 65535", vec![up(9), silent_port(65_535, "bad_answer")]),
        ("port 65535", vec![up(0), silent_port(65_535, "bad_answer")]),
        ("port 8080", vec![silent_port(8_080, "no_answer")]),
        ("port 65535", vec![up(1), bad("no_answer", Some(300))]),
        ("port 65535", vec![up(0), bad("no_answer", Some(300))]),
        ("Ollama", vec![bad("no_answer", None)]),
        ("Ollama", vec![old("bad_answer")]),
        // The word beside the dash is about the first one, and it says nothing about the second one.
        (
            "port 8080",
            vec![old("no_answer"), silent_port(8_080, "no_answer")],
        ),
        ("no answer", vec![old("no_answer")]),
    ] {
        // The only machine can have a problem too.
        for (others, problem) in [(0, None), (0, Some("wrong_clock")), (2, None)] {
            let mut all = with(&list, others);
            all.devices[0].problems = problem.into_iter().map(Into::into).collect();
            for size in sizes().filter(|size| has_models(&all, *size)) {
                let text = text(Link::Live(&all), size, &LIVE);
                let text = text.split("─ Programs").next().unwrap();
                let says = text.contains("no answer") || text.contains("no usable");
                assert!(text.contains(name) && says, "{size:?}\n{text}");
            }
        }
    }
}

/// Its caption can leave for a gap, and both for a server that needs somebody. No name moves them.
#[cfg(target_os = "macos")]
#[test]
fn the_lower_edge_has_what_matters_most() {
    let wrong = ["port 8080 no answer"; 2];
    let lists = [
        (["no model loaded"; 2], vec![up(0)]),
        (["example", "1 model "], vec![up(1)]),
        (["example", "3 models "], vec![up(3)]),
        (["example", "32+ models "], vec![up(32)]),
        (wrong, vec![up(1), silent_port(8_080, "no_answer")]),
    ];
    for columns in 76..=150 {
        for (names, list) in &lists {
            let all = with(list, 2);
            let gap = past_with(&all, |history| {
                let is_in = |point: &Point| (45.0..51.0).contains(&shown::number(point_at(point)));
                for series in &mut history.series {
                    let all = series.pieces.concat();
                    let parts = all.split(is_in).filter(|part| !part.is_empty());
                    series.pieces = parts.map(<[Point]>::to_vec).collect();
                }
                let from_ms = history.from_ms + 45_000;
                history.breaks = vec![Break {
                    kind: "missing".into(),
                    from_ms,
                    to_ms: from_ms + 6_000,
                    ms: 6_000,
                }];
            });
            let has = |past: &Past| {
                let edge = edge(&all, past, (columns, 31));
                let is_there = names.iter().any(|name| edge.contains(name));
                assert!(is_there, "{columns}: {edge}");
                let captions = ["─ last 5 minutes ", "─ Gap at 14:09: no data for 6 s. "];
                captions.map(|caption| edge.contains(caption))
            };
            assert_eq!(
                has(&past_of(&all)),
                [columns >= 102, false],
                "{columns} {names:?}"
            );
            let expected = match columns {
                ..102 => [false, false],
                105..=109 | 113..=142 if *names != wrong || columns >= 122 => [false, true],
                143.. => [true, true],
                _ => [true, false],
            };
            assert_eq!(has(&gap), expected, "{columns} {names:?}");
            // This one warns, so only a server that needs somebody keeps its room.
            let mut refused = past_of(&all);
            refused.hear_history(&all.devices[0].id, Ok(None));
            let edge = edge(&all, &refused, (columns, 31));
            assert_eq!(
                edge.contains("─ no graph "),
                *names != wrong || columns >= 92,
                "{edge}"
            );
        }
    }
}

/// One column decides each time. `end` is the first place that a caption has.
#[test]
fn the_lower_edge_says_as_much_as_fits() {
    let wide = server("ollama", 11_434, "up", Some(4), &["example-chat:最新"]);
    for (list, end, expected) in [
        (vec![up(1)], 34, "— tok/s"),
        (vec![up(1)], 35, "— tok/s not reported"),
        (vec![wide], 56, "example-ch…:最新"),
        (vec![up(2)], 59, "2 models"),
        (vec![up(2)], 60, "example-cha…, 1 more"),
        (beside(1), 67, "port 8080 no answer"),
        (beside(1), 68, "1 model, port 8080 no answer"),
        (beside(0), 41, "port 8080: no answer"),
        (beside(0), 42, "no model loaded, port 8080: no answer"),
    ] {
        let mut grid = Grid::new((80, 1), TILE);
        draw_edge(
            &mut grid,
            0,
            &shown::fleet(&with(&list, 0)).machines[0],
            end,
        );
        let line = lines(&mut grid).concat();
        let text = line.trim_end().rsplit("  ").next().unwrap();
        assert_eq!(text.trim(), expected, "{end}: {line}");
    }
}

/// "no data since 14:12" begins right behind "tok/s" there. With 79 columns the word has room too.
#[cfg(target_os = "macos")]
#[test]
fn an_old_graph_covers_no_word_of_the_lower_edge() {
    let mut all = with(&[up(1)], 2);
    // It sends no value any more that a graph has.
    let one = &mut all.devices[0];
    one.metrics.remove("cpu_usage");
    one.power = None;
    one.gpus[0].metrics.clear();
    let past = past_with(&all, |history| {
        for series in &mut history.series {
            series.pieces.truncate(1);
            series.pieces[0].truncate(200);
        }
    });
    for columns in 76..=82 {
        let edge = edge(&all, &past, (columns, 31));
        assert!(edge.contains("─ no data since 14:12 ─"), "{edge}");
        assert_eq!(edge.contains(" not reported ─"), columns >= 79, "{edge}");
    }
}

/// The name of the machine gets shorter first, and never so that it is that of another one.
#[test]
fn the_edge_of_a_phone_says_which_server_and_machine_is_meant() {
    let bad = |port: u16| server("ollama", port, "bad_answer", None, &[]);
    let two = vec![up(1), bad(65_535)];
    let all = fleet(
        &[
            serving(named(studio(), "Workstation-Office-1"), &[up(1)]),
            serving(named(studio(), "Workstation-Office-2"), &two),
            laptop(),
        ],
        &[],
    );
    for (columns, expected) in [
        (59, "…tation-Office-2: Ollama, port 65535 no usable answer"),
        (58, "…tation-Office-2: port 65535 no usable answer"),
        (51, "…tation-Office-2: port 65535 no usable answer"),
        (50, "…-Office-2: port 65535 no usable answer"),
        (45, "…-Office-2: port 65535 no usable answer"),
        (44, "…-Office-2: port 65535 no usable answ…"),
    ] {
        let edge = edge(&all, &past_of(&all), (columns, 32));
        assert!(edge.starts_with(&format!("╰─ {expected} ─")), "{edge}");
    }
    // With 10 letters these two would have the same name, so the text gets shorter instead.
    let alike = ["Desktop-PC-1.example.box", "Desktop-PC-2.example.box"];
    let all = fleet(
        &[
            serving(named(studio(), alike[0]), &[up(1)]),
            serving(named(studio(), alike[1]), &[up(1), bad(8080)]),
            laptop(),
        ],
        &[],
    );
    let line = edge(&all, &past_of(&all), (47, 32));
    assert!(
        line.starts_with("╰─ Desktop-PC-2.ex…: port 8080 no usable an… ─"),
        "{line}"
    );
    // In a frame of its own, beside another machine and alone.
    for (others, rows) in [(1, 42), (0, 24)] {
        let all = with(&two, others);
        for (columns, expected) in [
            (41, "╰─ Ollama, port 65535 no usable answer ─╯"),
            (40, "╰─ port 65535 no usable answer ────────╯"),
        ] {
            assert_eq!(edge(&all, &past_of(&all), (columns, rows)), expected);
        }
    }
}

/// The edge of a low window has both only if they fit. In a higher one the server has a line of its own.
#[test]
fn a_problem_of_the_only_machine_gives_way_to_its_server() {
    let clock = " Clock wrong by over a minute. ";
    for (list, size, expected) in [
        (vec![up(1)], (45, 24), [false, true]),
        (beside(1), (56, 24), [true, false]),
        (beside(1), (57, 24), [true, true]),
        (beside(1), (57, 32), [false, true]),
        (beside(1), (108, 31), [false, true]),
    ] {
        let mut all = with(&list, 0);
        all.devices[0].problems = vec!["wrong_clock".into()];
        let edge = edge(&all, &past_of(&all), size);
        let has = [" port 8080 no answer ", clock].map(|text| edge.contains(text));
        assert_eq!(has, expected, "{edge}");
    }
}

/// Only a server that is wrong says so much.
#[test]
fn a_huge_context_covers_no_name() {
    let name = "example-chat-with-a-very-long-name-for-each-window:8b";
    let mut one = server("ollama", 11_434, "up", Some(4), &[name]);
    one["models"][0]["context"] = json!((1_u64 << 53) - 1);
    let all = with(&[one], 0);
    for size in [(108, 31), (83, 49), (47, 32)] {
        let text = text(Link::Live(&all), size, &LIVE);
        assert!(text.contains("…-window:8b up to 9007199255M"), "{text}");
    }
}

#[test]
fn nothing_else_moves_when_a_model_comes() {
    const WORDS: [&str; 7] = [
        "last 5 minutes",
        "tok/s",
        "not reported",
        "Ollama reports no live speed",
        "CPU ",
        "Heat",
        "Cost",
    ];
    for machines in 1..=4 {
        for size in sizes() {
            let places = |count: usize| {
                let all: Vec<_> = (0..machines)
                    .map(|index| named(serving(studio(), &[up(count)]), &format!("Rack {index}")))
                    .collect();
                let text = text(Link::Live(&fleet(&all, &[])), size, &LIVE);
                let lines = text.lines().skip(head_rows(size.0));
                let place = |line: &str, word| Some(width(&line[..line.find(word)?]));
                let places = lines.map(|line| WORDS.map(|word| place(line, word)));
                places.collect::<Vec<_>>()
            };
            let one = places(1);
            for count in [2, 10, 32] {
                assert_eq!(places(count), one, "{machines} in {size:?}, {count} models");
            }
        }
    }
}

/// The heights where a part gets one more line or another place. The lines are counted from the edge of the frame.
#[test]
fn the_only_machine_has_its_models_and_graphs_where_they_were_drawn() {
    let all = fleet(&[desk()], &[]);
    for (size, rows, decode, graphs, has_gap) in [
        ((80, 27), 15, Some((45, 1)), [7, 13], true),
        ((80, 28), 16, Some((45, 1)), [8, 14], true),
        ((80, 37), 19, Some((45, 1)), [9, 17], true),
        ((80, 38), 20, Some((2, 15)), [6, 18], true),
        // One line for all models.
        ((45, 27), 14, None, [10, 12], false),
        ((45, 28), 15, Some((2, 7)), [11, 13], false),
        ((45, 29), 16, Some((2, 7)), [12, 14], true),
        ((45, 30), 17, Some((2, 7)), [13, 15], true),
    ] {
        let plan = plan(size, &shown::fleet(&all).machines);
        assert_eq!((plan.form, plan.rows), (Form::Full, rows));
        let screen = shown(Link::Live(&all), size, &LIVE);
        let top = head_rows(size.0) + plan.sums;
        let own = (0..size.1).find_map(|y| {
            let line = screen.line(y);
            Some((width(&line[..line.find("Decode")?]), y - top))
        });
        let last = ["CPU", "Power"].map(|name| place_of_graph(&screen, name).0 - top);
        let text = screen.text();
        assert_eq!((own, last), (decode, graphs), "{size:?}\n{text}");
        // It has a line of its own.
        assert_eq!(text.contains("│ Gap"), has_gap, "{size:?}\n{text}");
    }
}

/// With a server that needs somebody the list has a line less.
#[test]
fn the_list_says_how_many_models_it_leaves_out() {
    for (count, is_wrong, shown, more) in [
        (3, false, 3, ""),
        (4, false, 2, " 2 more "),
        (32, false, 2, " 30 more "),
        (2, true, 2, ""),
        (3, true, 1, " 2 more "),
        (32, true, 1, " 31 more "),
    ] {
        let wrong = is_wrong.then(|| silent_port(8_080, "no_answer"));
        let list: Vec<_> = [up(count)].into_iter().chain(wrong).collect();
        for size in [(108, 31), (83, 49), (47, 32)] {
            let text = text(Link::Live(&with(&list, 0)), size, &LIVE);
            let text = text.split("─ Programs").next().unwrap();
            assert_eq!(text.matches("example-chat-").count(), shown, "{text}");
            assert_eq!(text.contains(" more "), !more.is_empty(), "{text}");
            assert!(text.contains(more), "{text}");
        }
    }
}

/// The two other machines have an Ollama.
#[test]
fn a_phone_says_once_who_reports_no_speed() {
    let lm_studio = || server("lm_studio", 1_234, "up", Some(4), &["example-chat-8b"]);
    let both = "─ Ollama and LM Studio report no live speed ─";
    for (list, columns, expected) in [
        (vec![up(1)], 47, "─ Ollama reports no live speed ─"),
        (vec![lm_studio()], 47, both),
        (vec![lm_studio(), up(1)], 47, both),
        // It has no room there.
        (vec![lm_studio()], 46, ""),
    ] {
        let all = with(&list, 2);
        let text = text(Link::Live(&all), (columns, 32), &LIVE);
        let count = usize::from(!expected.is_empty());
        assert_eq!(text.matches("live speed").count(), count, "{text}");
        assert!(text.contains(expected), "{text}");
    }
}

/// "not reported" gives way to a name that would not be whole. Both do not depend on how many models there are.
#[test]
fn one_more_model_cuts_no_name_on_a_phone() {
    for letters in 8..=26 {
        let start = "m".repeat(letters - 1);
        let line = |count: usize, x: usize, columns: usize| {
            let names: Vec<_> = (0..count).map(|_| format!("{start}1")).collect();
            let names: Vec<_> = names.iter().map(|name| &**name).collect();
            let all = with(&[server("ollama", 11_434, "up", Some(4), &names)], 0);
            let mut grid = Grid::new((columns, 1), TILE);
            draw_short(&mut grid, x, 0, &shown::fleet(&all).machines[0]);
            lines(&mut grid).concat()
        };
        // In a frame with others, and in one of its own.
        for (x, longest) in [(4, 13), (2, 15)] {
            for columns in 38..76 {
                let [one, many] = [1, 32].map(|count| line(count, x, columns));
                let has_word = letters + 47 <= longest + columns;
                for line in [&one, &many] {
                    assert_eq!(line.contains(" not reported "), has_word, "{line}");
                    assert!(!has_word || line.contains(&format!(" {start}1 ")), "{line}");
                }
                assert!(many.ends_with(" +31  "), "{many}");
            }
        }
    }
}

#[test]
fn no_higher_window_loses_the_models() {
    for machines in 1..=6 {
        let all = with(&[up(1)], machines - 1);
        for columns in COLUMNS {
            // A single machine has them in its other form at 12 rows.
            let has: Vec<_> = (13..=70)
                .map(|rows| has_models(&all, (columns, rows)))
                .collect();
            assert!(has.is_sorted(), "{machines} in {columns}");
        }
    }
}

#[test]
fn what_is_old_is_gray() {
    let bad = server(
        "ollama",
        11_434,
        "bad_answer",
        Some(20),
        &["example-chat:8b"],
    );
    let gone = server("ollama", 11_434, "bad_answer", None, &[]);
    for size in [(108, 31), (83, 49), (47, 32), (80, 24), (45, 42)] {
        for server in [&bad, &gone] {
            let one = serving(studio(), std::slice::from_ref(server));
            for (one, color) in [(stale(one.clone()), QUIET), (one, WHITE)] {
                for others in [vec![], vec![desk(), laptop()]] {
                    let all: Vec<_> = [one.clone()].into_iter().chain(others).collect();
                    let screen = shown(Link::Live(&fleet(&all, &[])), size, &LIVE);
                    let ink = ink_of(&screen, "no usable answer");
                    assert_eq!(ink, code(color), "{size:?}\n{}", screen.text());
                }
            }
        }
    }
    // Each name has its own server.
    let old = server("ollama", 11_434, "loading", Some(20), &["example-old"]);
    let new = server("ollama", 8_080, "up", Some(4), &["example-new"]);
    for (size, others) in [((108, 31), 0), ((108, 31), 2), ((83, 49), 2)] {
        let all = with(&[old.clone(), new.clone()], others);
        let screen = shown(Link::Live(&all), size, &LIVE);
        assert_eq!(ink_of(&screen, "example-old"), code(QUIET));
        assert_eq!(ink_of(&screen, "example-new"), code(WHITE));
    }
    // Only the number has room, and one old name is enough.
    for (list, color) in [
        (vec![old, new.clone()], QUIET),
        (vec![new.clone(), new], WHITE),
    ] {
        let mut grid = Grid::new((60, 1), TILE);
        draw_edge(&mut grid, 0, &shown::fleet(&with(&list, 0)).machines[0], 55);
        let mut screen = Screen::new((60, 1), true);
        screen.read(changes(None, &grid, Colors::All).as_bytes());
        assert_eq!(ink_of(&screen, "2 models"), code(color));
    }
}

/// If somebody has updated only one of the two.
#[test]
fn an_old_hub_and_an_old_agent_say_so() {
    let mut one = studio();
    one["servers"] = json!(null);
    let agent = fleet(&[one.clone(), desk()], &[]);
    let mut hub = agent.clone();
    hub.totals.servers = None;
    for (size, models) in [
        ((108, 31), " to show models"),
        ((83, 49), " to show models"),
        ((47, 32), " to show models"),
        ((80, 24), " to show models"),
        // Only this one is too narrow for what the update is good for.
        ((38, 24), "  "),
    ] {
        for (all, who) in [(&agent, "agent"), (&hub, "hub")] {
            let text = text(Link::Live(all), size, &LIVE);
            let expected = format!("{who} needs an update{models}");
            assert!(text.contains(&expected), "{text}");
        }
    }
}
