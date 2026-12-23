//! The commands of the hub, apart from its install.

use super::files::{Files, private_file};
use super::log::Log;
use super::{HUB, is_locked, own_files, start};
use crate::{NativeCollector, net::own_tailscale};
use std::convert::Infallible;
use std::io::ErrorKind;
use std::net::{Ipv4Addr, SocketAddrV4};
use t3th3r_hub::database::{self, Connection, OpenError, open_and_migrate};
use t3th3r_hub::pairing;
use t3th3r_hub::server::{self, Listen, StartError};
use t3th3r_proto::v2::{Collector, unix_ms};

/// The port of a hub that gets no other one.
const PORT: u16 = 7433;

const NOT_YET: &str = "The hub has not run yet. Start it first.";
const NOT_OPENED: &str = "Could not open the database.";
const NOT_WRITTEN: &str = "Could not write to the database.";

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
    let write = move |line: &str| log.write(line);
    server::run(db, listen, boot_ms, write).map_err(|error| match error {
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

/// Makes a code for one machine.
pub fn pair() -> Result<String, String> {
    let files = own_files(HUB)?;
    let (mut db, port) = open(&files)?;
    let code = pairing::new_code(&mut db, unix_ms()).map_err(|_| NOT_WRITTEN)?;
    let is_running = !matches!(is_locked(&files), Ok(false));
    let tailscale = own_tailscale().first().copied();
    Ok(pair_text(&code, port, tailscale, is_running))
}

fn pair_text(code: &str, port: u16, tailscale: Option<Ipv4Addr>, is_running: bool) -> String {
    let command = |address| format!("t3th3r agent pair http://{address}:{port} {code}");
    let mut lines = vec![
        format!("Code: {code} (for one machine, valid for 10 minutes)"),
        format!("On this machine:     {}", command(Ipv4Addr::LOCALHOST)),
        match tailscale {
            Some(address) => format!("On another machine:  {}", command(address)),
            None => "Tailscale was not found, so other machines cannot reach the hub.".into(),
        },
    ];
    if !is_running {
        lines.push("The hub is not running now.".into());
    }
    lines.join("\n")
}

/// Takes the token of a machine away.
pub fn revoke(name: &str) -> Result<String, String> {
    let (db, _) = open(&own_files(HUB)?)?;
    if pairing::revoke(&db, name).map_err(|_| NOT_WRITTEN)? {
        return Ok(format!("\"{name}\" can no longer send. Its history stays."));
    }
    let known = pairing::names(&db).map_err(|_| NOT_OPENED)?;
    let mut problem = "No machine has this name.".to_string();
    if !known.is_empty() {
        problem += &format!(" Known: {}", known.join(", "));
    }
    Err(problem)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_comes_with_the_command_for_each_machine() {
        let own = Some(Ipv4Addr::new(100, 64, 0, 1));
        assert_eq!(
            pair_text("WDJB-MJHT", 7433, own, true),
            "Code: WDJB-MJHT (for one machine, valid for 10 minutes)
On this machine:     t3th3r agent pair http://127.0.0.1:7433 WDJB-MJHT
On another machine:  t3th3r agent pair http://100.64.0.1:7433 WDJB-MJHT"
        );
        assert_eq!(
            pair_text("WDJB-MJHT", 7434, None, false),
            "Code: WDJB-MJHT (for one machine, valid for 10 minutes)
On this machine:     t3th3r agent pair http://127.0.0.1:7434 WDJB-MJHT
Tailscale was not found, so other machines cannot reach the hub.
The hub is not running now."
        );
    }
}
