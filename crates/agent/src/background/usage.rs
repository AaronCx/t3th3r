//! `agent usage claude-code add`: gives the days of a saved reading to the hub.

use super::client::Failure;
use super::sender::{Native, connect};
use super::token::Pairing;
use super::{AGENT, own_files};
use crate::NativeCollector;
use crate::net::own_tailscale;
use crate::usage;
use std::path::Path;
use t3th3r_hub::database::Connection;
use t3th3r_hub::history::energy::date_at;
use t3th3r_proto::v2::{UsageReport, UsageStored};

const NO_KEEP_DAYS: &str = "\
Nothing was taken. Say how many days Claude
Code keeps its sessions on this computer:
  --keep-days N
Without it nobody knows which days are whole.";
const NOT_PAIRED: &str = "\
This machine is not paired with a hub, or
the hub does not know its token any more.";
const OLD_HUB: &str = "\
This hub is too old for that. Install this
build on the computer of the hub first.";

/// `keep_days` is the number of days after which Claude Code can delete a session.
pub fn add(file: &Path, keep_days: Option<u16>) -> Result<String, String> {
    let json = usage::open(file)?;
    let keep_days = keep_days.ok_or(NO_KEEP_DAYS)?;
    let calendar = Connection::open_in_memory().map_err(|_| "Could not read the calendar.")?;
    let date_at = |unix_ms| date_at(&calendar, unix_ms).ok();
    let reading = usage::read(&json, keep_days, date_at)?;
    let stored = send(&own_files(AGENT)?.token, &reading.report)?;
    Ok(reading.text(&stored))
}

/// Gives a report to the hub with which this machine is paired.
fn send(token_file: &Path, report: &UsageReport) -> Result<UsageStored, String> {
    let failed = |failure: Failure| format!("Could not reach the hub ({failure}).");
    let pairing = Pairing::read(token_file).map_err(failed)?;
    let pairing = pairing.ok_or(NOT_PAIRED)?;
    let mut system = Native {
        clock: NativeCollector::default(),
        own_tailscale,
    };
    let mut hub = connect(&mut system, &pairing).map_err(failed)?;
    let report = serde_json::to_vec(report).expect("a report is plain JSON");
    let reply = hub.post("/v1/ingest/usage", Some(&pairing.token), &report);
    let reply = reply.map_err(failed)?;
    match reply.status {
        200 => serde_json::from_slice(&reply.body).map_err(|_| failed(Failure::BadReply)),
        401 => Err(NOT_PAIRED.into()),
        404 => Err(OLD_HUB.into()),
        status => Err(format!("The hub reported an error ({status}).")),
    }
}

#[cfg(test)]
mod tests {
    use super::super::client::tests::{Answer, FakeHub, answer};
    use super::super::files::{Replacement, create_folder, tests::TestHome};
    use super::*;
    use std::net::{Ipv4Addr, SocketAddrV4};
    use t3th3r_proto::v2::UsageSource;

    const STORED: &str = r#"{"stored":1,"known":2,"before_first":3,"rejected":4}"#;

    /// Sends a report with the pairing of this hub.
    fn send_to(hub: SocketAddrV4) -> Result<UsageStored, String> {
        let home = TestHome::new("usage");
        let files = home.files();
        create_folder(&files.data).unwrap();
        let own = Ipv4Addr::LOCALHOST;
        let token = "a".repeat(64);
        let pairing = Pairing { hub, own, token };
        pairing
            .write(Replacement::new(&files.token).unwrap())
            .unwrap();
        send(&files.token, &report())
    }

    fn report() -> UsageReport {
        UsageReport {
            version: UsageReport::VERSION,
            source: UsageSource::ClaudeCode,
            is_on: true,
            problem: None,
            total: None,
            first: None,
            days: Vec::new(),
        }
    }

    #[test]
    fn a_report_goes_once_to_the_hub_with_the_token() {
        let hub = FakeHub::start(|_| Answer::Last(answer(200, STORED)));
        let stored = UsageStored {
            stored: 1,
            known: 2,
            before_first: 3,
            rejected: 4,
        };
        assert_eq!(send_to(hub.address), Ok(stored));
        let requests = hub.requests();
        assert_eq!(requests.len(), 1);
        let head = &requests[0].head;
        assert!(
            head.starts_with("POST /v1/ingest/usage HTTP/1.1\r\n"),
            "{head}"
        );
        let token = format!("\r\nAuthorization: Bearer {}\r\n", "a".repeat(64));
        assert!(head.contains(&token), "{head}");
        assert_eq!(UsageReport::read(&requests[0].body), Ok(report()));
    }

    #[test]
    fn every_other_answer_says_what_is_wrong() {
        let not_reached = |word: &str| format!("Could not reach the hub ({word}).");
        for (status, body, expected) in [
            (200, "{}", not_reached("bad_reply")),
            (401, "{}", NOT_PAIRED.into()),
            (404, "{}", OLD_HUB.into()),
            (500, "private", "The hub reported an error (500).".into()),
        ] {
            let hub = FakeHub::start(move |_| Answer::Last(answer(status, body)));
            assert_eq!(send_to(hub.address), Err(expected), "{status}");
        }
        // The token goes only to a hub on this computer or in the network of the pairing.
        let foreign = SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 1), 7433);
        assert_eq!(send_to(foreign), Err(not_reached("bad_token_file")));
        let home = TestHome::new("not paired");
        let missing = send(&home.files().token, &report());
        assert_eq!(missing, Err(NOT_PAIRED.into()));
    }
}
