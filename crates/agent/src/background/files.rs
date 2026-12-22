//! Where each role keeps its files.

use std::fs::{DirBuilder, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

/// Every name contains the role, so that one role can be replaced or removed without the other.
pub struct Files {
    pub program: PathBuf,
    /// The folder of the next three.
    pub data: PathBuf,
    pub lock: PathBuf,
    /// Only the hub has one.
    pub database: PathBuf,
    /// The agent takes no samples while this file exists.
    pub pause: PathBuf,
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

#[cfg(test)]
pub mod tests {
    use super::super::{AGENT, HUB};
    use super::*;

    /// A folder for one test, with a name that is hard to quote. It goes away at the end.
    pub struct TestHome(pub PathBuf);

    impl TestHome {
        pub fn new(test: &str) -> Self {
            let name = format!("t3th3r & {test} {}", std::process::id());
            let home = Self(std::env::temp_dir().join(name));
            std::fs::create_dir_all(&home.0).unwrap();
            home
        }

        pub fn files(&self) -> Files {
            Files::new(AGENT, &self.0)
        }
    }

    impl Drop for TestHome {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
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
