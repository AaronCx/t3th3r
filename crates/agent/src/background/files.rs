//! Where each role keeps its files.

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};

/// Every name contains the role, so that one role can be replaced or removed without the other.
pub struct Files {
    pub program: PathBuf,
    /// The folder of the next ten.
    pub data: PathBuf,
    pub lock: PathBuf,
    /// Only the hub has one.
    pub database: PathBuf,
    /// The agent takes no samples while this file exists.
    pub pause: PathBuf,
    /// The agent lists no programs while this file exists.
    pub no_programs: PathBuf,
    /// The agent asks no model server while this file exists.
    pub no_servers: PathBuf,
    /// The ports of model servers that somebody added.
    pub ports: PathBuf,
    /// Only a paired agent has this and the next one. This is the ID that the hub knows it by.
    pub node: PathBuf,
    /// Where the hub is, and the token for it.
    pub token: PathBuf,
    /// The same for the terminal on the computer of the hub. Only a hub has one, and it is new at each start.
    pub viewer: PathBuf,
    /// The color theme of `watch`. Only the computer of a hub has one, and only after somebody has kept one.
    pub scheme: PathBuf,
    pub log: PathBuf,
    /// The name of the job: its label on a Mac, its task on Windows.
    pub job: String,
    /// What the job is made from. On Windows it is there only during an install.
    pub job_file: PathBuf,
}

impl Files {
    /// `home` is the home folder. On Windows it is the folder that `LOCALAPPDATA` names.
    pub fn new(role: &str, home: &Path) -> Self {
        let (data, program, logs, job, job_file);
        if cfg!(windows) {
            data = home.join("T3TH3R");
            program = home.join(format!(r"Programs\T3TH3R\t3th3r-{role}.exe"));
            logs = data.join("logs");
            job = format!("T3TH3R {role}");
            job_file = data.join(format!("{role}.xml"));
        } else {
            let library = home.join("Library");
            data = library.join("Application Support/T3TH3R");
            program = data.join(format!("bin/t3th3r-{role}"));
            logs = library.join("Logs/T3TH3R");
            job = format!("t3th3r.{role}");
            job_file = library.join(format!("LaunchAgents/{job}.plist"));
        }
        Self {
            program,
            lock: data.join(format!("{role}.lock")),
            database: data.join(format!("{role}.db")),
            pause: data.join(format!("{role}.pause")),
            no_programs: data.join(format!("{role}.no-programs")),
            no_servers: data.join(format!("{role}.no-servers")),
            ports: data.join(format!("{role}.ports")),
            node: data.join(format!("{role}.node")),
            token: data.join(format!("{role}.token")),
            viewer: data.join(format!("{role}.viewer")),
            scheme: data.join(format!("{role}.scheme")),
            log: logs.join(format!("{role}.log")),
            data,
            job,
            job_file,
        }
    }

    /// The files of the user who runs this program.
    pub fn of_user(role: &str) -> Result<Self, &'static str> {
        let home = if cfg!(windows) {
            std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
        } else {
            std::env::home_dir()
        };
        home.filter(|home| home.is_absolute())
            .map(|home| Self::new(role, &home))
            .ok_or("Could not find your home folder.")
    }
}

/// Whether there is surely no such file, and also no link to a missing one. Only then names may leave this machine.
pub fn is_surely_missing(file: &Path) -> bool {
    let found = fs::symlink_metadata(file);
    found.is_err_and(|error| error.kind() == ErrorKind::NotFound)
}

/// Creates a folder that only this user can open, if it is missing. On Windows it gets the rights
/// of the user's profile.
pub fn create_folder(folder: &Path) -> io::Result<()> {
    let mut builder = DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.recursive(true).create(folder)
}

/// Opens a file that only this user can read, and creates it if it is missing.
pub fn private_file() -> OpenOptions {
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.create(true);
    options
}

/// A new file beside another one, whose place it takes in one step. So nobody ever reads half of
/// it, and only this user can read it. If it does not get that far, it goes away.
pub struct Replacement {
    file: PathBuf,
    new: PathBuf,
    open: File,
}

impl Replacement {
    /// The folder must be there. Only one process at a time may do this.
    pub fn new(file: &Path) -> io::Result<Self> {
        Self::beside(file, "new")
    }

    /// The same for a file that several programs can replace at once. The last one counts.
    #[cfg(target_os = "macos")]
    pub fn shared(file: &Path) -> io::Result<Self> {
        Self::beside(file, &format!("{}.new", std::process::id()))
    }

    fn beside(file: &Path, ending: &str) -> io::Result<Self> {
        let new = file.with_added_extension(ending);
        // A command that was killed can have left one. It could have other rights or be a link.
        match fs::remove_file(&new) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let open = private_file().write(true).create_new(true).open(&new)?;
        let file = file.into();
        Ok(Self { file, new, open })
    }

    pub fn finish(mut self, text: &str) -> io::Result<()> {
        self.open.write_all(text.as_bytes())?;
        self.open.sync_all()?;
        fs::rename(&self.new, &self.file)
    }
}

impl Drop for Replacement {
    fn drop(&mut self) {
        // After a good end it is not there any more.
        let _ = fs::remove_file(&self.new);
    }
}

#[cfg(test)]
pub mod tests {
    use super::super::{AGENT, HUB};
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    /// A folder for one test, with a name that is hard to quote. It goes away at the end.
    pub struct TestHome(pub PathBuf);

    impl TestHome {
        pub fn new(test: &str) -> Self {
            // Two tests with the same name can run at the same time.
            static HOMES: AtomicUsize = AtomicUsize::new(0);
            loop {
                let number = HOMES.fetch_add(1, SeqCst);
                let name = format!("t3th3r & {test} {} {number}", std::process::id());
                let home = std::env::temp_dir().join(name);
                match fs::create_dir(&home) {
                    Ok(()) => return Self(home),
                    // Windows cannot delete a folder with an open file, and it soon gives a new process
                    // the number of an old one. So this can be the folder of an earlier run.
                    Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                    Err(error) => panic!("{error}"),
                }
            }
        }

        pub fn files(&self) -> Files {
            Files::new(AGENT, &self.0)
        }
    }

    impl Drop for TestHome {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_replacement_is_a_new_private_file_and_nothing_stays_of_it() {
        let home = TestHome::new("replacement");
        let [file, new, other] = ["one", "one.new", "other"].map(|name| home.0.join(name));
        fs::write(&other, "other").unwrap();
        let replace = |text: &str| {
            Replacement::new(&file).unwrap().finish(text).unwrap();
            assert_eq!(fs::read_to_string(&file).unwrap(), text);
            assert!(!new.exists());
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let found = fs::symlink_metadata(&file).unwrap();
                assert!(found.is_file(), "{text}");
                assert_eq!(found.permissions().mode() & 0o777, 0o600, "{text}");
            }
        };
        replace("the first");
        // What a killed command or somebody else can have left.
        fs::write(&new, "a longer text that everybody can read").unwrap();
        replace("after a file");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&other, &new).unwrap();
            replace("after a link");
        }
        assert_eq!(fs::read_to_string(&other).unwrap(), "other");

        let before = fs::read_to_string(&file).unwrap();
        drop(Replacement::new(&file).unwrap());
        assert_eq!(fs::read_to_string(&file).unwrap(), before);
        // A file cannot take the place of a folder.
        fs::remove_file(&file).unwrap();
        fs::create_dir_all(file.join("full")).unwrap();
        assert!(Replacement::new(&file).unwrap().finish("new").is_err());
        assert!(!new.exists());
    }

    #[test]
    fn the_files_of_each_role_have_their_own_names() {
        let home = Path::new("home");
        for role in [AGENT, HUB] {
            let files = Files::new(role, home);
            let paths = [
                &files.program,
                &files.data,
                &files.lock,
                &files.database,
                &files.pause,
                &files.no_programs,
                &files.no_servers,
                &files.ports,
                &files.node,
                &files.token,
                &files.viewer,
                &files.scheme,
                &files.log,
                &files.job_file,
            ];
            let (job, expected) = if cfg!(windows) {
                (
                    "T3TH3R ROLE",
                    [
                        "Programs/T3TH3R/t3th3r-ROLE.exe",
                        "T3TH3R",
                        "T3TH3R/ROLE.lock",
                        "T3TH3R/ROLE.db",
                        "T3TH3R/ROLE.pause",
                        "T3TH3R/ROLE.no-programs",
                        "T3TH3R/ROLE.no-servers",
                        "T3TH3R/ROLE.ports",
                        "T3TH3R/ROLE.node",
                        "T3TH3R/ROLE.token",
                        "T3TH3R/ROLE.viewer",
                        "T3TH3R/ROLE.scheme",
                        "T3TH3R/logs/ROLE.log",
                        "T3TH3R/ROLE.xml",
                    ],
                )
            } else {
                (
                    "t3th3r.ROLE",
                    [
                        "Library/Application Support/T3TH3R/bin/t3th3r-ROLE",
                        "Library/Application Support/T3TH3R",
                        "Library/Application Support/T3TH3R/ROLE.lock",
                        "Library/Application Support/T3TH3R/ROLE.db",
                        "Library/Application Support/T3TH3R/ROLE.pause",
                        "Library/Application Support/T3TH3R/ROLE.no-programs",
                        "Library/Application Support/T3TH3R/ROLE.no-servers",
                        "Library/Application Support/T3TH3R/ROLE.ports",
                        "Library/Application Support/T3TH3R/ROLE.node",
                        "Library/Application Support/T3TH3R/ROLE.token",
                        "Library/Application Support/T3TH3R/ROLE.viewer",
                        "Library/Application Support/T3TH3R/ROLE.scheme",
                        "Library/Logs/T3TH3R/ROLE.log",
                        "Library/LaunchAgents/t3th3r.ROLE.plist",
                    ],
                )
            };
            assert_eq!(files.job, job.replace("ROLE", role));
            assert_eq!(
                paths.map(PathBuf::as_path),
                expected
                    .map(|path| home.join(path.replace("ROLE", role)))
                    .each_ref()
                    .map(PathBuf::as_path)
            );
        }
    }
}
