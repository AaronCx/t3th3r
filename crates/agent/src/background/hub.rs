//! The commands of the hub, apart from its install.

use super::files::{Files, Replacement, private_file};
use super::log::Log;
use super::token::Pairing;
use super::{HUB, is_locked, own_files, start};
use crate::view::words::count;
use crate::{NativeCollector, net::own_tailscale};
use std::convert::Infallible;
use std::fs;
use std::io::{self, ErrorKind};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::Path;
use t3th3r_hub::database::{self, Connection, OpenError, open_and_migrate};
use t3th3r_hub::history::energy::Day;
use t3th3r_hub::pairing::{self, Role};
use t3th3r_hub::price;
use t3th3r_hub::server::{self, Listen, StartError};
use t3th3r_hub::usage;
use t3th3r_proto::v2::{Collector, UsageSource, unix_ms};

/// The port of a hub that gets no other one.
const PORT: u16 = 7433;

const NOT_YET: &str = "The hub has not run yet. Start it first.";
const NOT_OPENED: &str = "Could not open the database.";
const NOT_WRITTEN: &str = "Could not write to the database.";
const NOT_RUNNING: &str = "The hub is not running now.";
const ONE_ADDRESS: &str = "A browser counts for one of the two addresses only. \
                           Use the one that you want to keep.";
const IN_DOLLARS: &str =
    "Give the price in dollars, from 0.01 to 2, for example 0.20 for 20 cents.";

/// Runs the hub until the process ends. It comes back only with a problem. Without an address it
/// listens on 127.0.0.1 and in the Tailscale network.
pub fn run(listen: Vec<SocketAddrV4>) -> Result<Infallible, String> {
    let (files, _lock, log) = start(HUB)?;
    let result = serve(&files, listen, log.clone());
    if let Err(problem) = &result {
        // Nobody sees the output of an installed hub.
        log.write(&format!("error {problem}"));
    }
    result
}

fn serve(files: &Files, listen: Vec<SocketAddrV4>, log: Log) -> Result<Infallible, String> {
    // SQLite would create the file with normal rights. It must be closed before SQLite opens it,
    // because closing it later would also take away the locks of SQLite.
    let file = private_file().write(true).open(&files.database);
    drop(file.map_err(|_| NOT_OPENED)?);
    let db = open_and_migrate(&files.database).map_err(|error| match error {
        OpenError::OtherVersion => "The database belongs to a newer version.",
        _ => NOT_OPENED,
    })?;
    let listen = if listen.is_empty() {
        Listen::Standard {
            port: PORT,
            tailscale: Box::new(own_tailscale),
        }
    } else {
        Listen::Only(listen)
    };
    // The collector only gives the time. Nobody opens it.
    let clocks = || NativeCollector::default().clocks();
    let boot_ms = move || clocks().expect("the system has clocks").boot_ms;
    let of_hub = log.clone();
    let write = move |line: &str| of_hub.write(line);
    let viewer = |hub, token: &str| {
        if leave_token(&files.viewer, hub, token).is_err() {
            log.write("error Could not write hub.viewer.");
        }
    };
    server::run(db, listen, boot_ms, write, viewer).map_err(|error| match error {
        StartError::Listen(address, error) => {
            let port = address.port();
            // The log must not hold an address, so the text has only the port.
            match error.kind() {
                ErrorKind::AddrInUse => format!("Port {port} is in use."),
                _ => format!("Could not listen on port {port}. Check the address."),
            }
        }
        StartError::Database(_) => NOT_WRITTEN.into(),
        StartError::Network(_) => "Could not use the network.".into(),
    })
}

/// Writes the file with which the terminal of this account finds the hub. After an error there is none, because
/// an old one has a token that no longer counts.
fn leave_token(file: &Path, mut hub: SocketAddrV4, token: &str) -> io::Result<()> {
    if hub.ip().is_unspecified() {
        // Nobody can connect to all addresses.
        hub.set_ip(Ipv4Addr::LOCALHOST);
    }
    let pairing = Pairing {
        hub,
        // A connection to an own address also comes from there.
        own: *hub.ip(),
        token: token.into(),
    };
    let left = Replacement::new(file).and_then(|new| pairing.write(new));
    if left.is_err() {
        let _ = fs::remove_file(file);
    }
    left
}

/// Opens the database for a command beside the hub, and gives the port of the hub.
fn open(files: &Files) -> Result<(Connection, u16), &'static str> {
    let db = database::open(&files.database).map_err(|error| match error {
        OpenError::NotYet => NOT_YET,
        OpenError::OtherVersion => "The hub has another version. Install it again first.",
        _ => NOT_OPENED,
    })?;
    let port = database::port(&db).map_err(|_| NOT_OPENED)?;
    Ok((db, port.ok_or(NOT_YET)?))
}

/// Makes a code for one machine. One that may sleep makes no alert when it is silent.
pub fn pair(may_sleep: bool) -> Result<String, String> {
    show_code(
        |db, now| pairing::new_code(db, may_sleep, now),
        |code, port, tailscale, is_running| pair_text(code, may_sleep, port, tailscale, is_running),
    )
}

/// Makes a code for one browser, which gets this name if it is free.
pub fn pair_viewer(name: &str) -> Result<String, String> {
    if !pairing::is_name(name) {
        return Err("Use a name with 1 to 64 printable characters.".into());
    }
    show_code(
        |db, now| pairing::new_viewer_code(db, name, now),
        viewer_text,
    )
}

fn show_code<E>(
    new_code: impl FnOnce(&mut Connection, u64) -> Result<String, E>,
    text: impl FnOnce(&str, u16, Option<Ipv4Addr>, bool) -> String,
) -> Result<String, String> {
    let files = own_files(HUB)?;
    let (mut db, port) = open(&files)?;
    let code = new_code(&mut db, unix_ms()).map_err(|_| NOT_WRITTEN)?;
    let is_running = !matches!(is_locked(&files), Ok(false));
    let tailscale = own_tailscale().first().copied();
    Ok(text(&code, port, tailscale, is_running))
}

fn pair_text(
    code: &str,
    may_sleep: bool,
    port: u16,
    tailscale: Option<Ipv4Addr>,
    is_running: bool,
) -> String {
    let kind = if may_sleep { " that may sleep" } else { "" };
    let command = |address| format!("t3th3r agent pair http://{address}:{port} {code}");
    let mut lines = vec![
        format!("Code: {code} (for one machine{kind}, valid for 10 minutes)"),
        format!("On this machine:     {}", command(Ipv4Addr::LOCALHOST)),
        match tailscale {
            Some(address) => format!("On another machine:  {}", command(address)),
            None => "Tailscale was not found, so other machines cannot reach the hub.".into(),
        },
    ];
    if !is_running {
        lines.push(NOT_RUNNING.into());
    }
    lines.join("\n")
}

/// The code is behind the #, so that it is in no request line and no preview of the link uses it up.
fn viewer_text(code: &str, port: u16, tailscale: Option<Ipv4Addr>, is_running: bool) -> String {
    let letters = code.replace('-', "");
    let link = |address| format!("http://{address}:{port}/#{letters}");
    let mut lines = vec![
        format!("Code: {code} (for one browser, valid for 10 minutes)"),
        format!("On this computer:   {}", link(Ipv4Addr::LOCALHOST)),
    ];
    if let Some(address) = tailscale {
        lines.push(format!("On another device:  {}", link(address)));
        lines.push(ONE_ADDRESS.into());
    } else {
        lines.push("Tailscale was not found, so other devices cannot reach the hub.".into());
    }
    if !is_running {
        lines.push(NOT_RUNNING.into());
    }
    lines.join("\n")
}

/// Takes the token of a machine or a browser away.
pub fn revoke(name: &str) -> Result<String, String> {
    let (db, _) = open(&own_files(HUB)?)?;
    match pairing::revoke(&db, name).map_err(|_| NOT_WRITTEN)? {
        Some(Role::Machine) => {
            return Ok(format!("\"{name}\" can no longer send. Its history stays."));
        }
        Some(Role::Viewer) => return Ok(format!("\"{name}\" can no longer read.")),
        None => {}
    }
    let mut problem = "No machine and no browser has this name.".to_string();
    for (kind, role) in [("Machines", Role::Machine), ("Browsers", Role::Viewer)] {
        let known = pairing::names(&db, role).map_err(|_| NOT_OPENED)?;
        if !known.is_empty() {
            problem += &format!("\n{kind}: {}", known.join(", "));
        }
    }
    Err(problem)
}

/// Prints all prices of electricity.
pub fn prices() -> Result<String, String> {
    let (db, _) = open(&own_files(HUB)?)?;
    let today = Day::of(&db, unix_ms()).map_err(|_| NOT_OPENED)?;
    let current = price::on(&db, today).map_err(|_| NOT_OPENED)?;
    let prices = price::all(&db).map_err(|_| NOT_OPENED)?;
    Ok(price_text(&prices, current.as_ref().map(|one| &*one.from)))
}

/// Sets the price from this date on, or from today on. The date can also be in the past or the future.
pub fn set_price(dollars: &str, from: Option<&str>) -> Result<String, String> {
    if price::cents(dollars).is_none() {
        return Err(IN_DOLLARS.into());
    }
    let (db, _) = open(&own_files(HUB)?)?;
    let today = Day::of(&db, unix_ms()).map_err(|_| NOT_OPENED)?;
    if !price::set(&db, dollars, from, today).map_err(|_| NOT_WRITTEN)? {
        return Err("Give the date like 2026-01-31.".into());
    }
    // The whole list, so that somebody sees a typing mistake at once.
    Ok(prices()? + "\nThe hub uses it within a minute. Every paired browser can read it.")
}

/// Deletes the days of a source, or only those of one machine.
pub fn forget_usage(source: UsageSource, machine: Option<&str>) -> Result<String, String> {
    let (mut db, _) = open(&own_files(HUB)?)?;
    let days = usage::forget(&mut db, source, machine, unix_ms()).map_err(|_| NOT_WRITTEN)?;
    let Some(days) = days else {
        let mut problem = "No machine has this name.".to_string();
        let known = pairing::names(&db, Role::Machine).map_err(|_| NOT_OPENED)?;
        if !known.is_empty() {
            problem += &format!("\nMachines: {}", known.join(", "));
        }
        return Err(problem);
    };
    let days = count(days as f64, "day");
    Ok(match (source, machine) {
        (UsageSource::Codex, _) => format!(
            "The hub has forgotten {days} of Codex.\nIts next answer fills them again, also from another account."
        ),
        (UsageSource::ClaudeCode, machine) => {
            let whose = machine.map_or("all machines".into(), |name| format!("\"{name}\""));
            format!(
                "The hub has forgotten {days} of Claude Code from {whose}.\n\
                 What a machine still has comes back with its next report."
            )
        }
    })
}

/// `current` is the date of the price that counts today.
fn price_text(prices: &[(String, Option<f64>)], current: Option<&str>) -> String {
    if prices.is_empty() {
        return "No price yet. Set one with: t3th3r hub price 0.20".into();
    }
    let line = |(from, cents): &(String, Option<f64>)| {
        let price = match cents {
            Some(1.0) => "1 cent per kWh".into(),
            Some(cents) => format!("{cents} cents per kWh"),
            None => "no price that the hub can read".into(),
        };
        let today = if current == Some(from) {
            " (counts today)"
        } else {
            ""
        };
        format!("From {from}: {price}{today}")
    };
    let mut lines: Vec<_> = prices.iter().map(line).collect();
    if current.is_none() {
        lines.push("No price counts today.".into());
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::super::files::tests::TestHome;
    use super::*;

    #[test]
    fn the_terminal_finds_the_hub_in_a_file() {
        let home = TestHome::new("viewer");
        let file = home.0.join("hub.viewer");
        let token = "a".repeat(64);
        for (hub, own, port) in [
            ("127.0.0.1:7433", "127.0.0.1", 7433),
            ("100.64.0.1:7434", "100.64.0.1", 7434),
            // Nobody can connect to this one.
            ("0.0.0.0:7435", "127.0.0.1", 7435),
        ] {
            leave_token(&file, hub.parse().unwrap(), &token).unwrap();
            let text = fs::read_to_string(&file).unwrap();
            assert!(text == format!("{own}:{port}\n{own}\n{token}\n"), "{hub}");
        }
        // The new one has no place here, and the old one would not work.
        fs::create_dir(home.0.join("hub.viewer.new")).unwrap();
        assert!(leave_token(&file, "127.0.0.1:7433".parse().unwrap(), &token).is_err());
        assert!(!file.exists());
    }

    #[test]
    fn a_code_comes_with_the_command_for_each_machine() {
        let own = Some(Ipv4Addr::new(100, 64, 0, 1));
        assert_eq!(
            pair_text("WDJB-MJHT", false, 7433, own, true),
            "Code: WDJB-MJHT (for one machine, valid for 10 minutes)
On this machine:     t3th3r agent pair http://127.0.0.1:7433 WDJB-MJHT
On another machine:  t3th3r agent pair http://100.64.0.1:7433 WDJB-MJHT"
        );
        assert_eq!(
            pair_text("WDJB-MJHT", true, 7434, None, false),
            "Code: WDJB-MJHT (for one machine that may sleep, valid for 10 minutes)
On this machine:     t3th3r agent pair http://127.0.0.1:7434 WDJB-MJHT
Tailscale was not found, so other machines cannot reach the hub.
The hub is not running now."
        );
    }

    #[test]
    fn a_code_for_a_browser_comes_as_a_link() {
        let own = Some(Ipv4Addr::new(100, 64, 0, 1));
        assert_eq!(
            viewer_text("WDJB-MJHT", 7433, own, true),
            "Code: WDJB-MJHT (for one browser, valid for 10 minutes)
On this computer:   http://127.0.0.1:7433/#WDJBMJHT
On another device:  http://100.64.0.1:7433/#WDJBMJHT
A browser counts for one of the two addresses only. Use the one that you want to keep."
        );
        assert_eq!(
            viewer_text("WDJB-MJHT", 7434, None, false),
            "Code: WDJB-MJHT (for one browser, valid for 10 minutes)
On this computer:   http://127.0.0.1:7434/#WDJBMJHT
Tailscale was not found, so other devices cannot reach the hub.
The hub is not running now."
        );
    }

    #[test]
    fn the_list_says_which_price_counts_today() {
        let list = |prices: &[(&str, Option<f64>)], today| {
            let prices: Vec<_> = prices
                .iter()
                .map(|(from, cents)| (from.to_string(), *cents))
                .collect();
            price_text(&prices, today)
        };
        let none = "No price yet. Set one with: t3th3r hub price 0.20";
        assert_eq!(list(&[], None), none);
        let (old, new) = (("2026-01-01", Some(20.0)), ("2027-01-01", Some(12.345)));
        assert_eq!(
            list(&[old, new], Some("2026-01-01")),
            "From 2026-01-01: 20 cents per kWh (counts today)
From 2027-01-01: 12.345 cents per kWh"
        );
        assert_eq!(
            list(&[("2026-06-01", None), ("2027-01-01", Some(1.0))], None),
            "From 2026-06-01: no price that the hub can read
From 2027-01-01: 1 cent per kWh
No price counts today."
        );
    }
}
