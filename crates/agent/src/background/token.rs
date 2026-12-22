//! The file that `agent pair` leaves for the sender.

use super::client::Failure;
use super::files::Replacement;
use std::fs;
use std::io::{self, ErrorKind};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::Path;

/// Three lines: the address of the hub, the address that this machine had when it paired, and the
/// token. Has no `Debug`, so that the token cannot get into a log.
#[derive(Clone, PartialEq)]
pub struct Pairing {
    pub hub: SocketAddrV4,
    pub own: Ipv4Addr,
    pub token: String,
}

impl Pairing {
    /// None if there is no file.
    pub fn read(file: &Path) -> Result<Option<Self>, Failure> {
        match fs::read_to_string(file) {
            Ok(text) => Self::parse(&text).map(Some).ok_or(Failure::BadTokenFile),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(_) => Err(Failure::BadTokenFile),
        }
    }

    fn parse(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        let pairing = Self {
            hub: lines.next()?.parse().ok()?,
            own: lines.next()?.parse().ok()?,
            token: lines.next()?.into(),
        };
        (is_token(&pairing.token) && lines.next().is_none()).then_some(pairing)
    }

    /// Replaces the file in one step, because the agent can read it at any time.
    pub fn write(&self, file: Replacement) -> io::Result<()> {
        let Self { hub, own, token } = self;
        file.finish(&format!("{hub}\n{own}\n{token}\n"))
    }
}

/// Whether this is what a hub gives. It goes into the head of a request, so nothing else is safe.
pub fn is_token(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|digit| digit.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::super::files::{create_folder, tests::TestHome};
    use super::*;

    #[test]
    fn the_file_has_three_lines_and_is_replaced_in_one_step() {
        let home = TestHome::new("token");
        let folder = home.files().data;
        let file = folder.join("agent.token");
        assert!(Pairing::read(&file) == Ok(None));
        create_folder(&folder).unwrap();
        for digit in ["a", "b"] {
            let pairing = Pairing {
                hub: "100.64.0.1:7433".parse().unwrap(),
                own: "100.64.0.2".parse().unwrap(),
                token: digit.repeat(64),
            };
            pairing.write(Replacement::new(&file).unwrap()).unwrap();
            let text = fs::read_to_string(&file).unwrap();
            let expected = format!("100.64.0.1:7433\n100.64.0.2\n{}\n", digit.repeat(64));
            assert!(text == expected);
            assert!(Pairing::read(&file) == Ok(Some(pairing)));
            assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn a_file_that_is_not_exactly_right_is_not_used() {
        let home = TestHome::new("bad token");
        let file = home.0.join("agent.token");
        let good = "c".repeat(64);
        for text in [
            String::new(),
            good.clone(),
            format!("127.0.0.1:7433\n127.0.0.1\n{}\n", &good[1..]),
            format!("127.0.0.1:7433\n127.0.0.1\n {}\n", &good[1..]),
            format!("127.0.0.1:7433\n127.0.0.1\n{good}\n\n"),
            format!("127.0.0.1\n127.0.0.1\n{good}\n"),
            format!("localhost:7433\n127.0.0.1\n{good}\n"),
            format!("127.0.0.1:7433\n::1\n{good}\n"),
        ] {
            fs::write(&file, &text).unwrap();
            assert!(Pairing::read(&file) == Err(Failure::BadTokenFile), "{text}");
        }
        fs::write(&file, b"\xff").unwrap();
        assert!(Pairing::read(&file) == Err(Failure::BadTokenFile));
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
        assert!(Pairing::read(&file) == Err(Failure::BadTokenFile));
    }
}
