//! `agent servers add` and `remove`: the ports that the agent asks for a model server beside the usual ones.

use super::files::{Files, Replacement, create_folder, is_surely_missing, private_file};
use super::{AGENT, own_files, wait_for_lock};
use crate::view::words::with_and;
use crate::{port, visit};
use std::fs::File;
use std::io::{self, ErrorKind, Read};
use std::path::Path;

/// Together with the usual ones they have to fit into a snapshot.
const MOST: usize = 8;
/// The most bytes in the file. A longer one is no list of ports.
const LIMIT: u64 = 1024;

const NOT_CHANGED: &str = "Could not change the list of ports.";

/// The added ports, for a command of this user. Without a file that it can read there are none.
pub fn added() -> Vec<u16> {
    // Nobody can add one on Linux, and the path would be the one of a Mac.
    if cfg!(not(any(target_os = "macos", target_os = "windows"))) {
        return Vec::new();
    }
    let read = |files: Files| read(&files.ports).ok().flatten();
    Files::of_user(AGENT)
        .ok()
        .and_then(read)
        .unwrap_or_default()
}

/// The ports in this file, one in each line. None if there is no file.
pub fn read(file: &Path) -> io::Result<Option<Vec<u16>>> {
    let file = match File::open(file) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        file => file?,
    };
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > LIMIT {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut ports = Vec::new();
    for port in String::from_utf8_lossy(&bytes).lines().filter_map(port) {
        if ports.len() < MOST && !ports.contains(&port) {
            ports.push(port);
        }
    }
    Ok(Some(ports))
}

pub fn add(port: u16) -> Result<String, String> {
    add_to(&own_files(AGENT)?, port)
}

pub fn remove(port: u16) -> Result<String, String> {
    let usual = visit::usual(std::env::home_dir().as_deref());
    remove_from(&own_files(AGENT)?, port, &usual)
}

fn add_to(files: &Files, port: u16) -> Result<String, String> {
    let (mut ports, _lock) = open(files).map_err(|_| NOT_CHANGED)?;
    if ports.contains(&port) {
        return Ok(format!("Port {port} is already on the list."));
    }
    if ports.len() == MOST {
        return Err(format!(
            "{MOST} ports are on the list, and no more fit.\n\
             Remove one first:\n  t3th3r agent servers remove PORT"
        ));
    }
    ports.push(port);
    write(files, &ports).map_err(|_| NOT_CHANGED)?;
    let who = if is_surely_missing(&files.no_servers) {
        let servers = visit::adapters(port, true);
        let names: Vec<_> = servers.iter().map(|one| one.name().into()).collect();
        let names = with_and(&names);
        format!("A paired agent asks it from now on,\nfor {names}.")
    } else {
        "But this agent asks no model server now,\n\
         because the file agent.no-servers is there.\n\
         It is in the data folder. See the README."
            .into()
    };
    Ok(format!(
        "Port {port} is on the list.\n{who}\n\n\
         See what answers there:\n  t3th3r agent servers {port}"
    ))
}

fn remove_from(files: &Files, port: u16, usual: &[u16]) -> Result<String, String> {
    let (mut ports, _lock) = open(files).map_err(|_| NOT_CHANGED)?;
    let place = ports.iter().position(|one| *one == port);
    let mut text = format!("Port {port} was not on the list.");
    if let Some(place) = place {
        ports.remove(place);
        write(files, &ports).map_err(|_| NOT_CHANGED)?;
        text = format!("Port {port} is no longer on the list.");
    }
    // With this file the agent asks no port at all.
    let asks = is_surely_missing(&files.no_servers);
    if asks
        && usual.contains(&port)
        && let Some(server) = visit::adapters(port, false).first()
    {
        text += &format!(
            "\nBut it is a usual port, so a paired agent\n\
             still asks it, only for {}. To stop\n\
             all questions, create the file\n\
             agent.no-servers in the data folder.",
            server.name()
        );
    } else if asks && place.is_some() {
        text += "\nA paired agent stops asking it\nin a few seconds.";
    }
    Ok(text)
}

/// The list, and a lock. While that is open, no other command changes the list.
fn open(files: &Files) -> io::Result<(Vec<u16>, File)> {
    create_folder(&files.data)?;
    let lock = files.ports.with_added_extension("lock");
    let lock = private_file().write(true).open(lock)?;
    wait_for_lock(&lock, "\"agent servers\"")?;
    Ok((read(&files.ports)?.unwrap_or_default(), lock))
}

/// Only while the lock is open.
fn write(files: &Files, ports: &[u16]) -> io::Result<()> {
    let lines = ports.iter().map(|port| format!("{port}\n"));
    Replacement::new(&files.ports)?.finish(&lines.collect::<String>())
}

#[cfg(test)]
mod tests {
    use super::super::files::tests::TestHome;
    use super::*;
    use std::fs;
    use std::thread;
    use t3th3r_proto::v2::MAX_SERVERS;

    /// The usual ports with and without LM Studio on this computer.
    const BOTH: &[u16] = &[11_434, 1_234];
    const OLLAMA: &[u16] = &[11_434];

    fn text(files: &Files) -> String {
        fs::read_to_string(&files.ports).unwrap()
    }

    /// For the texts of the commands, which also have to fit on a phone.
    #[track_caller]
    fn assert_says(said: Result<String, String>, expected: Result<&str, &str>) {
        let expected = expected.map(str::trim_start).map_err(str::trim_start);
        assert_eq!(said.as_deref().map_err(|text| &**text), expected);
        let (Ok(text) | Err(text)) = said;
        for line in text.lines() {
            assert!(line.chars().count() <= 45, "{line}");
        }
    }

    #[test]
    fn only_the_first_eight_good_lines_count() {
        let home = TestHome::new("ports");
        let file = home.0.join("agent.ports");
        assert_eq!(read(&file).unwrap(), None);
        for (text, ports) in [
            ("", &[][..]),
            ("8080\n11500\n", &[8_080, 11_500]),
            // Somebody has changed it on Windows.
            ("8080\r\n11500", &[8_080, 11_500]),
            ("11434\n", &[11_434]),
            (
                "\n0\n65536\n+1\n-1\n1.5\n 1\nlocalhost:1\n8080,1\nport\n65535\n1\n",
                &[65_535, 1],
            ),
            ("9\n8\n9\n9\n7\n", &[9, 8, 7]),
            ("9\n8\n7\n9\n6\n5\n4\n3\n2\n1\n", &[9, 8, 7, 6, 5, 4, 3, 2]),
        ] {
            fs::write(&file, text).unwrap();
            assert_eq!(read(&file).unwrap().as_deref(), Some(ports), "{text:?}");
        }
        fs::write(&file, b"8080\n\xff\n9\n").unwrap();
        assert_eq!(read(&file).unwrap(), Some(vec![8_080, 9]));
        // All of them fit into a snapshot, together with the usual ones.
        let usual = visit::ADAPTERS.iter().flat_map(|one| one.ports());
        let usual: Vec<_> = usual.copied().collect();
        let all = visit::ports(&usual, &[1, 2, 3, 4, 5, 6, 7, 8]);
        assert!(all.len() <= MAX_SERVERS);
    }

    /// Then the agent keeps the ports of before.
    #[test]
    fn a_file_that_is_no_list_is_an_error_and_stays() {
        let home = TestHome::new("no list");
        let files = home.files();
        create_folder(&files.data).unwrap();
        let long = "8080\n".repeat(205);
        fs::write(&files.ports, &long[1..]).unwrap();
        assert_eq!(read(&files.ports).unwrap(), Some(vec![80, 8_080]));
        fs::write(&files.ports, &long).unwrap();
        assert!(read(&files.ports).is_err());
        assert_says(add_to(&files, 9), Err(NOT_CHANGED));
        assert_says(remove_from(&files, 8_080, BOTH), Err(NOT_CHANGED));
        assert!(text(&files) == long);

        fs::remove_file(&files.ports).unwrap();
        fs::create_dir(&files.ports).unwrap();
        assert!(read(&files.ports).is_err());
        assert_says(add_to(&files, 9), Err(NOT_CHANGED));

        // Here nobody can create a file.
        fs::remove_dir_all(&files.data).unwrap();
        fs::write(&files.data, "").unwrap();
        // Windows says that there is no such file.
        #[cfg(unix)]
        assert!(read(&files.ports).is_err());
        assert_says(add_to(&files, 9), Err(NOT_CHANGED));
        assert_says(remove_from(&files, 9, BOTH), Err(NOT_CHANGED));
    }

    #[test]
    fn add_puts_a_port_on_the_list_and_says_who_asks_it() {
        let home = TestHome::new("add");
        let files = home.files();
        let asked = "
Port 65535 is on the list.
A paired agent asks it from now on,
for Ollama and LM Studio.

See what answers there:
  t3th3r agent servers 65535";
        assert_says(add_to(&files, 65_535), Ok(asked));
        assert_eq!(text(&files), "65535\n");
        let again = "Port 65535 is already on the list.";
        assert_says(add_to(&files, 65_535), Ok(again));

        fs::write(&files.no_servers, "").unwrap();
        let not_asked = "
Port 65534 is on the list.
But this agent asks no model server now,
because the file agent.no-servers is there.
It is in the data folder. See the README.

See what answers there:
  t3th3r agent servers 65534";
        assert_says(add_to(&files, 65_534), Ok(not_asked));
        fs::remove_file(&files.no_servers).unwrap();
        // A usual one too, because somebody can want to hear that nobody answers there.
        for port in [11_434, 1, 2, 3, 4, 5] {
            let expected = asked.replace("65535", &port.to_string());
            assert_says(add_to(&files, port), Ok(&expected));
        }
        let all = "65535\n65534\n11434\n1\n2\n3\n4\n5\n";
        assert_eq!(text(&files), all);
        // The kind that is at home there is asked first.
        fs::write(&files.ports, "").unwrap();
        let studio = asked.replace("65535", "1234");
        let studio = studio.replace("Ollama and LM Studio", "LM Studio and Ollama");
        assert_says(add_to(&files, 1_234), Ok(&studio));
        fs::write(&files.ports, all).unwrap();
        let full = "
8 ports are on the list, and no more fit.
Remove one first:
  t3th3r agent servers remove PORT";
        assert_says(add_to(&files, 6), Err(full));
        assert_says(add_to(&files, 5), Ok("Port 5 is already on the list."));
        assert_eq!(text(&files), all);
        assert_says(
            remove_from(&files, 65_534, BOTH),
            Ok(
                "Port 65534 is no longer on the list.\nA paired agent stops asking it\nin a few seconds.",
            ),
        );
        assert_says(add_to(&files, 6), Ok(&asked.replace("65535", "6")));
        assert_eq!(text(&files), "65535\n11434\n1\n2\n3\n4\n5\n6\n");
    }

    #[test]
    fn remove_takes_a_port_from_the_list_and_says_if_it_is_still_asked() {
        let home = TestHome::new("remove");
        let files = home.files();
        assert_says(
            remove_from(&files, 65_535, BOTH),
            Ok("Port 65535 was not on the list."),
        );
        assert!(!files.ports.exists());
        fs::write(&files.ports, "11434\nbroken\n65535\n65535\n").unwrap();
        let gone = "
Port 65535 is no longer on the list.
A paired agent stops asking it
in a few seconds.";
        assert_says(remove_from(&files, 65_535, BOTH), Ok(gone));
        // Without the broken line.
        assert_eq!(text(&files), "11434\n");
        assert_says(
            remove_from(&files, 65_535, BOTH),
            Ok("Port 65535 was not on the list."),
        );
        fs::write(&files.ports, "11434\n1234\n").unwrap();
        for (port, name) in [(11_434, "Ollama"), (1_234, "LM Studio")] {
            for begin in ["is no longer", "was not"] {
                let usual = format!(
                    "Port {port} {begin} on the list.
But it is a usual port, so a paired agent
still asks it, only for {name}. To stop
all questions, create the file
agent.no-servers in the data folder."
                );
                assert_says(remove_from(&files, port, BOTH), Ok(&usual));
            }
        }
        // Without LM Studio nobody asks its port by himself.
        fs::write(&files.ports, "11434\n1234\n").unwrap();
        let gone = gone.replace("65535", "1234");
        assert_says(remove_from(&files, 1_234, OLLAMA), Ok(&gone));
        let was_not = "Port 1234 was not on the list.";
        assert_says(remove_from(&files, 1_234, OLLAMA), Ok(was_not));
        let (Ok(text) | Err(text)) = remove_from(&files, 11_434, OLLAMA);
        assert!(text.contains("still asks it, only for Ollama."), "{text}");
        // Not the same as no file. That could be missing only for a moment.
        assert_eq!(read(&files.ports).unwrap(), Some(Vec::new()));

        fs::write(&files.no_servers, "").unwrap();
        fs::write(&files.ports, "11434\n1\n").unwrap();
        for (port, said) in [
            (11_434, "Port 11434 is no longer on the list."),
            (11_434, "Port 11434 was not on the list."),
            (1, "Port 1 is no longer on the list."),
        ] {
            assert_says(remove_from(&files, port, BOTH), Ok(said));
        }
    }

    #[test]
    fn a_command_that_was_killed_leaves_the_old_list() {
        let home = TestHome::new("killed");
        let files = home.files();
        add_to(&files, 1).unwrap();
        // It got as far as a part of the new file.
        fs::write(files.data.join("agent.ports.new"), "1\n2").unwrap();
        assert_eq!(read(&files.ports).unwrap(), Some(vec![1]));
        add_to(&files, 2).unwrap();
        assert_eq!(text(&files), "1\n2\n");
        let names = fs::read_dir(&files.data).unwrap();
        let mut names: Vec<_> = names.map(|entry| entry.unwrap().file_name()).collect();
        names.sort();
        assert_eq!(names, ["agent.ports", "agent.ports.lock"]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
            let lock = files.data.join("agent.ports.lock");
            let modes = [&files.data, &files.ports, &lock].map(mode);
            assert_eq!(modes, [0o700, 0o600, 0o600]);
        }
    }

    #[test]
    fn commands_at_the_same_time_lose_no_port() {
        for _ in 0..3 {
            let home = TestHome::new("at once");
            let files = home.files();
            thread::scope(|scope| {
                for port in 1..=8 {
                    let files = &files;
                    scope.spawn(move || add_to(files, port).unwrap());
                }
            });
            let mut ports = read(&files.ports).unwrap().unwrap();
            ports.sort();
            assert_eq!(ports, [1, 2, 3, 4, 5, 6, 7, 8]);
        }
    }
}
