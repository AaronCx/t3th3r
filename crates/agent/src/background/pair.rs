//! `agent pair`: shows a code to the hub and keeps the token that the hub gives for it.

use super::client::Connection;
use super::files::{Files, Replacement, create_folder, private_file};
use super::job::{Native, System};
use super::token::{Pairing, is_token};
use super::{AGENT, is_locked, own_files, wait_for_lock};
use crate::net::{in_tailscale_range, own_tailscale};
use crate::sampling::new_id;
use std::env;
use std::fs::{self, File};
use std::io::{self, Read, Seek, Write};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::Path;
use std::process::Command;
use t3th3r_proto::v2::{PairRequest, Paired};

/// The hub takes no longer name.
const MAX_NAME: usize = 64;

const NO_TAILSCALE: &str = "Tailscale is not connected on this machine.";
const NOT_REACHED: &str = "Could not reach the hub. Check that it runs, that Tailscale is on, \
                           and that no firewall blocks it.";
const NOT_ACCEPTED: &str =
    "The hub did not accept this code. Make a new one with \"t3th3r hub pair\".";
const NO_ANSWER: &str = "No answer from the hub. Make a new code and try again.";
const NOT_WRITTEN: &str = "Could not write to the data folder. Make a new code and try again.";
const NOT_READ: &str = "Could not read agent.node in the data folder.";

/// Reads an address as `hub pair` prints it. Agents use only the two normal addresses of a hub,
/// because on any other one nothing is encrypted.
pub fn hub_address(url: &str) -> Option<SocketAddrV4> {
    let hub: SocketAddrV4 = url.strip_prefix("http://")?.parse().ok()?;
    let is_normal = *hub.ip() == Ipv4Addr::LOCALHOST || in_tailscale_range(*hub.ip());
    is_normal.then_some(hub)
}

/// Pairs this machine with the hub.
pub fn pair(hub: SocketAddrV4, code: &str) -> Result<String, String> {
    let files = own_files(AGENT)?;
    let name = show_code(&files, hub, code, computer_name(), &own_tailscale())?;
    let mut text = format!("Paired. The hub calls this machine \"{name}\".");
    if matches!(is_locked(&files), Ok(false)) {
        text += "\nNow run: t3th3r agent install";
    }
    Ok(text)
}

/// Shows the code once, and gives the name that the machine has in the hub.
fn show_code(
    files: &Files,
    hub: SocketAddrV4,
    code: &str,
    name: String,
    tailscale: &[Ipv4Addr],
) -> Result<String, String> {
    let is_local = hub.ip().is_loopback();
    if !is_local && tailscale.is_empty() {
        return Err(NO_TAILSCALE.into());
    }
    // The token will work only from this address.
    let is_own = |own: Ipv4Addr| match is_local {
        true => own.is_loopback(),
        false => tailscale.contains(&own),
    };
    let mut connection = Connection::open(hub, is_own).map_err(|_| NOT_REACHED)?;
    // The token has its file before the code is used up. A second command waits for the ID until
    // this one has ended, so the newer token always stays.
    create_folder(&files.data).map_err(|_| NOT_WRITTEN)?;
    let (node_id, _in_use) = node_id(&files.node)?;
    let file = Replacement::new(&files.token).map_err(|_| NOT_WRITTEN)?;
    let request = PairRequest {
        code: code.into(),
        node_id,
        name,
    };
    let request = serde_json::to_vec(&request).expect("three texts are plain JSON");
    // Never a second time: the hub can have used up the code also without an answer.
    let reply = connection.post("/v1/pair", None, &request);
    let reply = reply.map_err(|_| NO_ANSWER)?;
    match reply.status {
        200 => {}
        403 => return Err(NOT_ACCEPTED.into()),
        status => {
            return Err(format!(
                "The hub reported an error ({status}). Make a new code and try again."
            ));
        }
    }
    let paired: Option<Paired> = serde_json::from_slice(&reply.body).ok();
    let paired = paired.filter(|paired| is_token(&paired.token));
    let Paired { token, name } = paired.ok_or(NO_ANSWER)?;
    let own = connection.own;
    let pairing = Pairing { hub, own, token };
    pairing.write(file).map_err(|_| NOT_WRITTEN)?;
    Ok(printable(&name))
}

/// The ID of this machine. Pairing again keeps it, so that the hub finds the old history. Nobody
/// else can use its file as long as it is open.
fn node_id(path: &Path) -> Result<(String, File), &'static str> {
    // A new ID goes into the same file, and a link could lead to any other one.
    if fs::symlink_metadata(path).is_ok_and(|found| !found.is_file()) {
        return Err(NOT_READ);
    }
    let file = private_file().read(true).write(true).open(path);
    // For a good ID this is enough.
    let file = file.or_else(|_| File::open(path));
    let mut file = file.map_err(|_| match path.exists() {
        true => NOT_READ,
        false => NOT_WRITTEN,
    })?;
    let mut bytes = Vec::new();
    let lock = wait_for_lock(&file, "\"agent pair\"");
    let read = lock.and_then(|()| file.read_to_end(&mut bytes));
    read.map_err(|_| NOT_READ)?;
    let text = String::from_utf8(bytes).unwrap_or_default();
    let id = text.trim_end();
    if id.len() == 32 && id.bytes().all(|digit| b"0123456789abcdef".contains(&digit)) {
        return Ok((id.into(), file));
    }
    // Nobody can repair a broken one. Then this is a new machine for the hub.
    let id = new_id()?;
    rewrite(&mut file, &format!("{id}\n")).map_err(|_| NOT_WRITTEN)?;
    Ok((id, file))
}

/// Only for the open file with the ID. The hub does not know the ID yet, so half of one is no harm.
fn rewrite(file: &mut File, text: &str) -> io::Result<()> {
    file.set_len(0)?;
    file.rewind()?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

/// The name of this computer in a form that the hub takes.
pub fn computer_name() -> String {
    let name = printable(&system_name().unwrap_or_default());
    match name.is_empty() {
        true if cfg!(windows) => "PC".into(),
        true => "Mac".into(),
        false => name,
    }
}

/// The name in the settings of the system.
fn system_name() -> Option<String> {
    if cfg!(windows) {
        env::var_os("COMPUTERNAME").map(|name| name.to_string_lossy().into())
    } else {
        Native.text(Command::new("/usr/sbin/scutil").args(["--get", "ComputerName"]))
    }
}

fn printable(name: &str) -> String {
    let letters = name.chars().filter(|letter| !letter.is_control());
    letters.take(MAX_NAME).collect()
}

#[cfg(test)]
mod tests {
    use super::super::client::tests::{Answer, FakeHub, answer};
    use super::super::files::tests::TestHome;
    use super::*;
    use serde_json::{Value, json};
    use std::thread;

    const CODE: &str = "WDJB-MJHT";

    /// The answer of a hub that takes the code.
    fn paired(digit: char, name: &str) -> Answer {
        let body = json!({"token": digit.to_string().repeat(64), "name": name});
        Answer::Bytes(answer(200, &body.to_string()))
    }

    fn show(files: &Files, hub: &FakeHub) -> Result<String, String> {
        show_code(files, hub.address, CODE, "Invented".into(), &[])
    }

    #[test]
    fn only_the_two_normal_addresses_of_a_hub_are_good() {
        for text in ["127.0.0.1:7433", "100.64.0.1:7433", "100.127.255.255:50000"] {
            let address = hub_address(&format!("http://{text}"));
            assert_eq!(address, Some(text.parse().unwrap()));
        }
        for url in [
            "",
            "127.0.0.1:7433",
            "https://127.0.0.1:7433",
            "http://127.0.0.1",
            "http://127.0.0.1:7433/",
            "http://localhost:7433",
            "http://invented:7433",
            "http://[::1]:7433",
            "http://127.0.0.2:7433",
            "http://0.0.0.0:7433",
            "http://192.0.2.1:7433",
            "http://100.63.255.255:7433",
            "http://100.128.0.0:7433",
        ] {
            assert_eq!(hub_address(url), None, "{url}");
        }
    }

    #[test]
    fn a_code_gives_a_token_and_the_machine_keeps_its_id() {
        let home = TestHome::new("pair");
        let files = home.files();
        let mut answers = [paired('a', "Invented"), paired('b', "Invented (2)\u{1b}")].into_iter();
        let hub = FakeHub::start(move |_| answers.next().unwrap());
        for (name, digit) in [("Invented", "a"), ("Invented (2)", "b")] {
            assert_eq!(show(&files, &hub), Ok(name.into()));
            let text = fs::read_to_string(&files.token).unwrap();
            let expected = format!("{}\n127.0.0.1\n{}\n", hub.address, digit.repeat(64));
            assert!(text == expected);
        }
        let id = fs::read_to_string(&files.node).unwrap();
        let id = id.strip_suffix('\n').unwrap();
        assert!(id.len() == 32 && id.bytes().all(|digit| b"0123456789abcdef".contains(&digit)));
        let requests = hub.requests();
        assert_eq!(requests.len(), 2);
        for request in requests {
            assert!(request.head.starts_with("POST /v1/pair HTTP/1.1\r\n"));
            assert!(!request.head.contains("Authorization"));
            let body: Value = serde_json::from_slice(&request.body).unwrap();
            let expected = json!({"code": CODE, "node_id": id, "name": "Invented"});
            assert_eq!(body, expected);
        }
        assert_eq!(fs::read_dir(&files.data).unwrap().count(), 2);
        #[cfg(unix)]
        for file in [&files.node, &files.token] {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn two_commands_at_the_same_time_use_one_id_and_keep_the_newer_token() {
        for _ in 0..20 {
            let home = TestHome::new("two commands");
            let files = home.files();
            let mut digits = ['a', 'b'].into_iter();
            let hub = FakeHub::start(move |_| paired(digits.next().unwrap(), "Invented"));
            thread::scope(|scope| {
                for _ in 0..2 {
                    scope.spawn(|| assert_eq!(show(&files, &hub), Ok("Invented".into())));
                }
            });
            let ids = hub.requests().into_iter().map(|request| {
                let body: Value = serde_json::from_slice(&request.body).unwrap();
                format!("{}\n", body["node_id"].as_str().unwrap())
            });
            // The hub would take another ID for another machine.
            let id = fs::read_to_string(&files.node).unwrap();
            assert_eq!(ids.collect::<Vec<_>>(), [id.clone(), id]);
            // The first token stops working when the hub gives the second one.
            let text = fs::read_to_string(&files.token).unwrap();
            assert!(text.ends_with(&format!("\n{}\n", "b".repeat(64))));
            assert_eq!(fs::read_dir(&files.data).unwrap().count(), 2);
        }
    }

    #[test]
    fn a_broken_id_gives_a_new_one_and_one_that_cannot_be_read_is_an_error() {
        let home = TestHome::new("node");
        let file = home.0.join("agent.node");
        let good = "0123456789abcdef".repeat(2);
        for text in ["", "\n", &good[1..], &good.to_uppercase(), &good.repeat(2)] {
            fs::write(&file, text).unwrap();
            let id = node_id(&file).unwrap().0;
            assert_eq!(id.len(), 32, "{text}");
            assert_ne!(id, good);
            assert_eq!(node_id(&file).unwrap().0, id);
        }
        fs::write(&file, b"\xff").unwrap();
        assert_eq!(node_id(&file).unwrap().0.len(), 32);
        for text in [good.clone(), format!("{good}\n"), format!("{good}\r\n")] {
            fs::write(&file, text).unwrap();
            assert_eq!(node_id(&file).unwrap().0, good);
        }
        // A new ID here would hide the history that belongs to the old one.
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
        assert_eq!(node_id(&file).err(), Some(NOT_READ));
    }

    #[test]
    fn a_file_that_can_only_be_read_is_enough_for_a_good_id() {
        let home = TestHome::new("only read");
        let file = home.0.join("agent.node");
        let good = "0123456789abcdef".repeat(2);
        for (text, expected) in [(&*good, Ok(good.clone())), ("broken", Err(NOT_WRITTEN))] {
            fs::write(&file, text).unwrap();
            let usual = fs::metadata(&file).unwrap().permissions();
            let mut only_read = usual.clone();
            only_read.set_readonly(true);
            fs::set_permissions(&file, only_read).unwrap();
            assert_eq!(node_id(&file).map(|(id, _)| id), expected);
            assert_eq!(fs::read_to_string(&file).unwrap(), text);
            fs::set_permissions(&file, usual).unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_id_is_never_written_through_a_link() {
        let home = TestHome::new("link");
        let [file, other] = ["agent.node", "other"].map(|name| home.0.join(name));
        std::os::unix::fs::symlink(&other, &file).unwrap();
        assert_eq!(node_id(&file).err(), Some(NOT_READ));
        assert!(!other.exists());
        fs::write(&other, "other").unwrap();
        assert_eq!(node_id(&file).err(), Some(NOT_READ));
        assert_eq!(fs::read_to_string(&other).unwrap(), "other");
    }

    #[test]
    fn a_hub_that_gives_no_token_changes_nothing_and_is_asked_once() {
        let home = TestHome::new("no token");
        let files = home.files();
        let hub = FakeHub::start(|_| paired('a', "Invented"));
        show(&files, &hub).unwrap();
        let before = fs::read_to_string(&files.token).unwrap();

        let error = |status| {
            format!("The hub reported an error ({status}). Make a new code and try again.")
        };
        let short = r#"{"token":"abc","name":"Invented"}"#;
        for (reply, problem) in [
            (
                answer(403, r#"{"error":"wrong_code"}"#),
                NOT_ACCEPTED.into(),
            ),
            (answer(400, r#"{"error":"bad_request"}"#), error(400)),
            (answer(500, ""), error(500)),
            // No answer, half of one, and those of another program on this port.
            (Vec::new(), NO_ANSWER.into()),
            (b"HTTP/1.1 200 X\r\ncontent-le".into(), NO_ANSWER.into()),
            (b"SSH-2.0-invented\r\n".into(), NO_ANSWER.into()),
            (answer(200, "{}"), NO_ANSWER.into()),
            (answer(200, short), NO_ANSWER.into()),
        ] {
            let hub = FakeHub::start(move |_| Answer::Last(reply.clone()));
            assert_eq!(show(&files, &hub), Err(problem));
            assert_eq!(hub.requests().len(), 1);
            assert!(fs::read_to_string(&files.token).unwrap() == before);
            assert_eq!(fs::read_dir(&files.data).unwrap().count(), 2);
        }
    }

    #[test]
    fn without_a_good_connection_the_code_is_not_sent() {
        let home = TestHome::new("connection");
        let files = home.files();
        // This address is in the Tailscale network, so nobody may even try it.
        let far = "100.64.0.1:7433".parse().unwrap();
        let shown = show_code(&files, far, CODE, "Invented".into(), &[]);
        assert_eq!(shown, Err(NO_TAILSCALE.into()));

        // Nobody uses this port.
        let nobody = "127.0.0.1:1".parse().unwrap();
        let shown = show_code(&files, nobody, CODE, "Invented".into(), &[]);
        assert_eq!(shown, Err(NOT_REACHED.into()));
        assert_eq!(fs::read_dir(&home.0).unwrap().count(), 0);

        // The new token has no place here.
        let hub = FakeHub::start(|_| paired('a', "Invented"));
        fs::create_dir_all(files.data.join("agent.token.new")).unwrap();
        assert_eq!(show(&files, &hub), Err(NOT_WRITTEN.into()));
        assert_eq!(hub.requests().len(), 0);
        fs::remove_dir_all(&files.data).unwrap();

        // A folder that cannot keep anything.
        fs::write(&files.data, "").unwrap();
        assert_eq!(show(&files, &hub), Err(NOT_WRITTEN.into()));
        assert_eq!(hub.requests().len(), 0);
    }

    #[test]
    fn a_name_has_at_most_64_letters_and_nothing_that_moves_a_cursor() {
        assert_eq!(printable("An invented Mac\n"), "An invented Mac");
        assert_eq!(printable("A\u{1b}[2J \u{9b}\t\"PC\"\r\n"), "A[2J \"PC\"");
        assert_eq!(printable(&"ü".repeat(65)), "ü".repeat(64));
        assert_eq!(printable("\r\n"), "");
        // Never show the real name, also not in a message.
        assert!(system_name().is_some_and(|name| !printable(&name).is_empty()));
        assert!(computer_name() == printable(&system_name().unwrap()));
    }
}
