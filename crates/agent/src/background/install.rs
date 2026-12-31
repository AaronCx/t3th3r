//! `install` and `uninstall`. Every step can be repeated, also after a failure.

use super::files::{Files, create_folder};
use super::is_locked;
use super::job::{Job, Native, System, User};
use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long the old agent may take to end, and the new one to start.
const LIMIT: Duration = Duration::from_secs(30);
/// How long the new agent must hold its lock without a break.
const STEADY: Duration = Duration::from_secs(5);
/// How long Windows may need to let go of a program that has just ended.
const LET_GO: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(250);

const NOT_COPIED: &str = "Could not copy the program. Nothing was changed.";

/// Installs this program as the background job of the user who runs it.
pub fn install(role: &str) -> Result<String, String> {
    let files = Files::of_user(role)?;
    let mut steps = Steps::check(role, &files)?;
    let program = env::current_exe().map_err(|_| NOT_COPIED)?;
    steps.install(&program)
}

/// Removes the background job and its program. The data stays.
pub fn uninstall(role: &str) -> Result<String, String> {
    let files = Files::of_user(role)?;
    Steps::check(role, &files)?.uninstall()
}

struct Steps<'a, S> {
    job: Job<'a>,
    system: S,
}

impl<'a> Steps<'a, Native> {
    fn check(role: &'a str, files: &'a Files) -> Result<Self, &'static str> {
        let mut system = Native;
        let user = User::read(&mut system, cfg!(windows))?;
        let job = Job { role, files, user };
        job.check(&mut system)?;
        Ok(Self { job, system })
    }
}

impl<S: System> Steps<'_, S> {
    /// Installs a copy of `program`.
    fn install(&mut self, program: &Path) -> Result<String, String> {
        let result = self.replace_and_start(program);
        self.delete_leftovers();
        result
    }

    fn replace_and_start(&mut self, program: &Path) -> Result<String, String> {
        let installed = fs::canonicalize(&self.job.files.program).ok();
        let copy = installed.is_none() || installed != fs::canonicalize(program).ok();
        self.prepare(copy.then_some(program))
            .map_err(|_| NOT_COPIED)?;
        self.stop()?;
        if self.replace(copy).is_err() {
            self.job.resume(&mut self.system);
            return Err("Could not replace the program.".into());
        }
        if let Err(code) = self.job.start(&mut self.system) {
            let mut text = format!("The system did not accept the background job (code {code}).");
            if let User::Mac(_) = self.job.user {
                text += " Check Login Items & Extensions in System Settings.";
            }
            return Err(text);
        }
        self.confirm()
    }

    /// Writes the new files beside the old ones.
    fn prepare(&mut self, program: Option<&Path>) -> io::Result<()> {
        self.delete_leftovers();
        let files = self.job.files;
        create_folder(&files.data)?;
        let job = self.job.text().ok_or(io::ErrorKind::InvalidFilename)?;
        if let Some(folder) = files.job_file.parent() {
            // Other programs use this folder too, so it gets normal rights.
            fs::create_dir_all(folder)?;
        }
        new_file(&new(&files.job_file), 0o644)?.write_all(&job)?;
        if let Some(program) = program {
            if let Some(folder) = files.program.parent() {
                create_folder(folder)?;
            }
            // Not `fs::copy`, which also copies the rights and the mark of a download.
            let mut copy = new_file(&new(&files.program), 0o700)?;
            io::copy(&mut File::open(program)?, &mut copy)?;
        }
        Ok(())
    }

    /// Ends the old agent, or starts it again if it does not end in time.
    fn stop(&mut self) -> Result<(), String> {
        let start = self.system.now();
        if self.job.stop(&mut self.system) {
            loop {
                if self.job.has_stopped(&mut self.system)
                    && matches!(is_locked(self.job.files), Ok(false))
                {
                    return Ok(());
                }
                if self.system.now() - start >= LIMIT {
                    break;
                }
                self.system.wait(POLL);
            }
        }
        self.job.resume(&mut self.system);
        let role = self.job.role;
        Err(format!(
            "The old {role} did not stop. Close any terminal that runs it, then try again."
        ))
    }

    fn replace(&mut self, copied: bool) -> io::Result<()> {
        let files = self.job.files;
        if copied {
            let program = new(&files.program);
            fs::rename(&program, &files.program).or_else(|error| match self.job.user {
                User::Mac(_) => Err(error),
                User::Windows(_) => replace_blocked(&program, &files.program),
            })?;
        }
        fs::rename(new(&files.job_file), &files.job_file)
    }

    /// Waits until the new agent runs and stays.
    fn confirm(&mut self) -> Result<String, String> {
        let Files { log, .. } = self.job.files;
        let (role, log) = (self.job.role, log.display());
        let start = self.system.now();
        let mut held_since = None;
        loop {
            let now = self.system.now();
            if matches!(is_locked(self.job.files), Ok(true)) {
                if now - *held_since.get_or_insert(now) >= STEADY {
                    return Ok(format!(
                        "Installed. The {role} is running and starts when you sign in. Log: {log}"
                    ));
                }
            } else {
                held_since = None;
            }
            if now - start >= LIMIT {
                return Err(format!(
                    "Installed, but the {role} is not running yet. See the log: {log}"
                ));
            }
            self.system.wait(POLL);
        }
    }

    fn uninstall(&mut self) -> Result<String, String> {
        let files = self.job.files;
        self.delete_leftovers();
        let known = self.job.is_known(&mut self.system);
        if !known && !files.program.exists() && !files.job_file.exists() {
            return Ok("Nothing was installed.".into());
        }
        self.stop()?;
        // Its token has ended with the hub, and `watch` with its theme shows only this hub.
        let _ = fs::remove_file(&files.viewer);
        let _ = fs::remove_file(&files.scheme);
        if !self.job.delete(&mut self.system) {
            return Err("Could not remove the background job.".into());
        }
        let start = self.system.now();
        while fs::remove_file(&files.program).is_err()
            && files.program.exists()
            && self.system.now() - start < LET_GO
        {
            self.system.wait(POLL);
        }
        self.delete_leftovers();
        if let Some(folder) = files.program.parent() {
            // The program of another role may still be in it.
            let _ = fs::remove_dir(folder);
        }
        let data = files.data.display();
        let logs = files.log.parent().unwrap_or(&files.log).display();
        let mut text = format!("Removed. These folders remain: {data}, {logs}");
        if files.database.exists() {
            text += "\nThe history of your machines is in hub.db.";
        }
        // Windows does not delete a program that runs. This may be the one.
        for file in [&files.program, &old(&files.program)] {
            if file.exists() {
                text += &format!("\nDelete this file yourself: {}", file.display());
            }
        }
        Ok(text)
    }

    /// Deletes what only an install needs. An earlier one may have ended too early for that.
    fn delete_leftovers(&self) {
        let files = self.job.files;
        for file in [
            new(&files.program),
            old(&files.program),
            new(&files.job_file),
        ] {
            let _ = fs::remove_file(file);
        }
        // The Task Scheduler has its own copy.
        if let User::Windows(_) = self.job.user {
            let _ = fs::remove_file(&files.job_file);
        }
    }
}

/// Where the new file waits. launchd ignores this name.
fn new(file: &Path) -> PathBuf {
    file.with_extension("new")
}

/// Where a program goes that Windows does not replace.
fn old(program: &Path) -> PathBuf {
    program.with_extension("old.exe")
}

/// Windows does not replace a program that runs, but it can get another name.
fn replace_blocked(new: &Path, program: &Path) -> io::Result<()> {
    let old = old(program);
    fs::rename(program, &old)?;
    fs::rename(new, program).inspect_err(|_| {
        let _ = fs::rename(&old, program);
    })
}

/// A file that was not there before, with these rights from the start.
fn new_file(path: &Path, mode: u32) -> io::Result<File> {
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, mode);
    #[cfg(not(unix))]
    let _ = mode;
    options.write(true).create_new(true).open(path)
}

#[cfg(test)]
mod tests {
    use super::super::files::create_folder;
    use super::super::files::tests::TestHome;
    use super::super::job::tests::{answer, said};
    use super::super::job::windows_tool;
    use super::super::{AGENT, HUB};
    use super::*;
    use std::fs::{self, File};
    use std::io;
    use std::process::{Command, Output};
    use std::time::Instant;

    const COPY: &str = "Could not copy the program. Nothing was changed.";
    const STOP: &str =
        "The old agent did not stop. Close any terminal that runs it, then try again.";
    const REPLACE: &str = "Could not replace the program.";

    /// An invented system. Its agent holds the real lock file, like the real agent.
    struct Fake<'a> {
        files: &'a Files,
        now: Instant,
        /// Every command since the start, or since the test took them.
        calls: Vec<String>,
        /// Commands that fail: a part of them, and the exit code.
        fails: Vec<(&'static str, i32)>,
        /// What the system knows about the job.
        known: bool,
        disabled: bool,
        /// How long an agent runs. The system starts it again 10 s after the last start.
        lives: Duration,
        started: Instant,
        lock: Option<File>,
        /// The program that ran last.
        program: Vec<u8>,
        /// An agent in a terminal. The system cannot stop it.
        terminal: bool,
    }

    impl Fake<'_> {
        fn take_lock(&mut self) {
            create_folder(&self.files.data).unwrap();
            let lock = File::create(&self.files.lock).unwrap();
            lock.try_lock().unwrap();
            self.lock = Some(lock);
        }

        fn start(&mut self) {
            self.started = self.now;
            self.program = fs::read(&self.files.program).unwrap_or_default();
            if self.lock.is_none() {
                self.take_lock();
            }
        }

        fn stop(&mut self) {
            if !self.terminal
                && let Some(lock) = self.lock.take()
            {
                // Not only closed: a tool that another test starts can keep it open for a moment.
                lock.unlock().unwrap();
            }
        }

        fn act(&mut self, words: &[&str]) -> (i32, &'static str) {
            let file_is_there = |place: usize| Path::new(words[place]).exists();
            match words[1] {
                "print" if words[2] == "gui/501" => return (0, ""),
                "print" => return (if self.known { 0 } else { 113 }, ""),
                "bootout" if self.known => {
                    self.known = false;
                    self.stop();
                }
                "bootout" => return (3, ""),
                "bootstrap" if !self.known && file_is_there(3) => {
                    self.known = true;
                    self.start();
                }
                "bootstrap" => return (5, ""),
                "/Create" if file_is_there(5) => (self.known, self.disabled) = (true, false),
                _ if !self.known => return (1, ""),
                "/Query" => {}
                "/Change" => self.disabled = words[4] == "/DISABLE",
                "/End" => self.stop(),
                "/Run" if self.disabled => return (1, ""),
                "/Run" => self.start(),
                "/Delete" => self.known = false,
                _ => panic!("{words:?}"),
            }
            (0, "")
        }

        /// The commands since the last time, without the common beginnings.
        fn calls(&mut self) -> Vec<String> {
            std::mem::take(&mut self.calls)
        }
    }

    impl System for Fake<'_> {
        fn run(&mut self, command: &mut Command) -> io::Result<Output> {
            let line = said(command);
            let fails = self.fails.iter().find(|(part, _)| line.contains(part));
            let (code, text) = match fails {
                Some((_, code)) => (*code, ""),
                None => {
                    let words = [command.get_program()]
                        .into_iter()
                        .chain(command.get_args());
                    let words: Vec<_> = words.map(|word| word.to_str().unwrap()).collect();
                    self.act(&words)
                }
            };
            let (job, file) = (&self.files.job, self.files.job_file.to_str().unwrap());
            self.calls
                .push(line.replace(file, "FILE").replace(job, "JOB"));
            Ok(answer(code, text))
        }

        fn now(&self) -> Instant {
            self.now
        }

        fn wait(&mut self, time: Duration) {
            self.now += time;
            let since = self.now - self.started;
            if since >= self.lives {
                self.stop();
            }
            if self.known && !self.disabled && self.lock.is_none() && since.as_secs() >= 10 {
                self.start();
            }
        }
    }

    /// The same steps for both systems, on any system.
    fn users() -> [User; 2] {
        [
            User::Mac("501".into()),
            User::Windows("S-1-5-21-1001".into()),
        ]
    }

    struct Test {
        files: Files,
        /// The program that runs the install.
        new: std::path::PathBuf,
        home: TestHome,
    }

    impl Test {
        fn new(name: &str) -> Self {
            let home = TestHome::new(name);
            let new = home.0.join("new program");
            fs::write(&new, "new").unwrap();
            Self {
                files: home.files(),
                new,
                home,
            }
        }

        /// The steps on a system without a job.
        fn steps(&self, user: User) -> Steps<'_, Fake<'_>> {
            let now = Instant::now();
            Steps {
                job: Job {
                    role: AGENT,
                    files: &self.files,
                    user,
                },
                system: Fake {
                    files: &self.files,
                    now,
                    calls: Vec::new(),
                    fails: Vec::new(),
                    known: false,
                    disabled: false,
                    lives: Duration::MAX,
                    started: now,
                    lock: None,
                    program: Vec::new(),
                    terminal: false,
                },
            }
        }

        /// The steps on a system where an older program runs.
        fn installed(&self, user: User) -> Steps<'_, Fake<'_>> {
            let mut steps = self.steps(user);
            for file in [&self.files.program, &self.files.job_file] {
                create_folder(file.parent().unwrap()).unwrap();
            }
            fs::write(&self.files.program, "old").unwrap();
            if is_mac(&steps) {
                fs::write(&self.files.job_file, "old").unwrap();
            }
            steps.system.known = true;
            steps.system.start();
            steps
        }

        /// The files of an install, each with its text, and nothing beside them.
        fn assert_files(&self, mac: bool, program: &str, job: Option<&str>) {
            assert_eq!(fs::read_to_string(&self.files.program).unwrap(), program);
            let text = fs::read_to_string(&self.files.job_file).ok();
            match job {
                Some(job) if mac => assert!(text.unwrap().contains(job)),
                _ => assert_eq!(text, None),
            }
            self.assert_no_leftovers();
        }

        fn assert_no_leftovers(&self) {
            for file in [&self.files.program, &self.files.job_file] {
                for name in ["new", "old.exe"] {
                    assert!(!file.with_extension(name).exists(), "{name}");
                }
            }
        }

        fn log(&self) -> String {
            self.files.log.display().to_string()
        }

        fn success(&self) -> Result<String, String> {
            let text = "Installed. The agent is running and starts when you sign in. Log: ";
            Ok(format!("{text}{}", self.log()))
        }
    }

    fn is_mac<S>(steps: &Steps<S>) -> bool {
        matches!(steps.job.user, User::Mac(_))
    }

    /// The commands for one system, in short: one for each line.
    fn commands(lines: &[&str]) -> Vec<String> {
        let full = |line: &&str| match line.split_once(' ') {
            Some(("schtasks", rest)) => {
                let (verb, rest) = rest.split_once(' ').unwrap_or((rest, ""));
                format!("schtasks.exe {verb} /TN JOB {rest}")
                    .trim_end()
                    .into()
            }
            _ => format!("launchctl {line}"),
        };
        lines.iter().map(full).collect()
    }

    const STOP_MAC: [&str; 2] = ["bootout gui/501/JOB", "print gui/501/JOB"];
    const START_MAC: &str = "bootstrap gui/501 FILE";
    const QUERY: &str = "schtasks /Query";
    const DISABLE: &str = "schtasks /Change /DISABLE";
    const END: &str = "schtasks /End";
    const ENABLE: &str = "schtasks /Change /ENABLE";
    const CREATE: &str = "schtasks /Create /XML FILE /F";
    const RUN: &str = "schtasks /Run";

    #[test]
    fn a_first_install_starts_the_agent() {
        for user in users() {
            let test = Test::new("first");
            let mut steps = test.steps(user);
            let start = steps.system.now;
            assert_eq!(steps.install(&test.new), test.success());
            assert_eq!(steps.system.now - start, STEADY);
            let mac = is_mac(&steps);
            let expected = if mac {
                commands(&[STOP_MAC[0], STOP_MAC[1], START_MAC])
            } else {
                commands(&[QUERY, CREATE, RUN])
            };
            assert_eq!(steps.system.calls(), expected);
            assert_eq!(steps.system.program, b"new");
            test.assert_files(mac, "new", Some("<key>Label</key>"));

            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
                // The folders of the system get the rights that every new folder gets.
                let normal = mode(&test.home.0);
                let program = &test.files.program;
                assert_eq!(mode(program), 0o700);
                assert_eq!(mode(program.parent().unwrap()), 0o700);
                assert_eq!(mode(&test.files.data), 0o700);
                if mac {
                    assert_eq!(mode(&test.files.job_file), 0o644 & normal);
                    assert_eq!(mode(test.files.job_file.parent().unwrap()), normal);
                }
            }
        }
    }

    #[test]
    fn a_new_program_replaces_the_one_that_runs() {
        for user in users() {
            let test = Test::new("again");
            let mut steps = test.installed(user);
            // What an earlier try left behind does no harm.
            fs::write(test.files.program.with_extension("new"), "bad").unwrap();
            fs::write(test.files.job_file.with_extension("new"), "bad").unwrap();
            assert_eq!(steps.system.program, b"old");
            assert_eq!(steps.install(&test.new), test.success());
            let mac = is_mac(&steps);
            let expected = if mac {
                commands(&[STOP_MAC[0], STOP_MAC[1], START_MAC])
            } else {
                commands(&[QUERY, DISABLE, END, CREATE, RUN])
            };
            assert_eq!(steps.system.calls(), expected);
            assert_eq!(steps.system.program, b"new");
            test.assert_files(mac, "new", Some("<key>Label</key>"));

            // The installed program can install itself. It needs no copy, and here none is possible.
            let blocked = test.files.program.with_extension("new");
            fs::create_dir_all(blocked.join("x")).unwrap();
            let installed = test.files.program.parent().unwrap().join(".");
            let installed = installed.join(test.files.program.file_name().unwrap());
            fs::write(&installed, "itself").unwrap();
            assert_eq!(steps.install(&installed), test.success());
            assert_eq!(steps.system.calls(), expected);
            assert_eq!(steps.system.program, b"itself");
            fs::remove_dir_all(&blocked).unwrap();
            test.assert_files(mac, "itself", Some("<key>Label</key>"));
        }
    }

    #[test]
    fn without_a_copy_nothing_changes() {
        for user in users() {
            let test = Test::new("copy");
            let mut steps = test.installed(user);
            let missing = test.home.0.join("missing");
            assert_eq!(steps.install(&missing), Err(COPY.into()));
            // Something that cannot be deleted is where the new program should go.
            let blocked = test.files.program.with_extension("new");
            fs::create_dir_all(blocked.join("x")).unwrap();
            assert_eq!(steps.install(&test.new), Err(COPY.into()));
            fs::remove_dir_all(&blocked).unwrap();

            assert_eq!(steps.system.calls(), [""; 0]);
            assert!(steps.system.lock.is_some());
            test.assert_files(is_mac(&steps), "old", Some("old"));
        }
    }

    #[test]
    fn an_agent_that_does_not_stop_keeps_its_program() {
        for user in users() {
            let test = Test::new("terminal");
            let mut steps = test.installed(user);
            steps.system.terminal = true;
            let start = steps.system.now;
            assert_eq!(steps.install(&test.new), Err(STOP.into()));
            assert_eq!(steps.system.now - start, LIMIT);
            let mac = is_mac(&steps);
            let mut calls = steps.system.calls();
            // On a Mac it asks again and again whether the job has gone.
            calls.dedup();
            let expected = if mac {
                commands(&[STOP_MAC[0], STOP_MAC[1], START_MAC])
            } else {
                commands(&[QUERY, DISABLE, END, ENABLE, RUN])
            };
            assert_eq!(calls, expected);
            assert!(steps.system.known && !steps.system.disabled);
            test.assert_files(mac, "old", Some("old"));

            // The same without a job: there is nothing to start again.
            steps.system.known = false;
            let _ = fs::remove_file(&test.files.job_file);
            assert_eq!(steps.install(&test.new), Err(STOP.into()));
            assert!(!steps.system.known);
            assert!(!steps.system.calls().contains(&commands(&[START_MAC])[0]));
            test.assert_files(mac, "old", None);
        }
    }

    #[test]
    fn a_job_that_the_system_keeps_is_not_replaced() {
        for user in users() {
            let test = Test::new("kept");
            let mut steps = test.installed(user);
            let mac = is_mac(&steps);
            steps.system.fails = vec![(if mac { "bootout" } else { "/DISABLE" }, 36)];
            let start = steps.system.now;
            assert_eq!(steps.install(&test.new), Err(STOP.into()));
            let calls = steps.system.calls();
            if mac {
                assert_eq!(steps.system.now - start, LIMIT + Duration::from_secs(4));
            } else {
                // The system could start the old program again at any time.
                assert_eq!(steps.system.now, start);
                assert_eq!(calls, commands(&[QUERY, DISABLE, ENABLE, RUN]));
            }
            assert!(steps.system.lock.is_some());
            assert_eq!(steps.system.program, b"old");
            test.assert_files(mac, "old", Some("old"));
        }
    }

    #[test]
    fn a_blocked_replacement_starts_what_is_there() {
        for user in users() {
            let test = Test::new("replace");
            let mut steps = test.installed(user);
            let mac = is_mac(&steps);
            // A folder with a file in it cannot be replaced by a file.
            let block = |path: &Path| {
                let _ = fs::remove_file(path);
                fs::create_dir_all(path.join("x")).unwrap();
            };
            block(&test.files.job_file);
            assert_eq!(steps.install(&test.new), Err(REPLACE.into()));
            let expected = if mac {
                commands(&[STOP_MAC[0], STOP_MAC[1], START_MAC])
            } else {
                commands(&[QUERY, DISABLE, END, ENABLE, RUN])
            };
            assert_eq!(steps.system.calls(), expected);
            // The program is new, but its job is the old one.
            assert!(steps.system.lock.is_some());
            assert_eq!(steps.system.program, b"new");
            test.assert_no_leftovers();

            // Now the program cannot be replaced either.
            for path in [
                test.files.program.clone(),
                test.files.program.with_extension("old.exe"),
            ] {
                block(&path);
            }
            assert_eq!(steps.install(&test.new), Err(REPLACE.into()));
            assert_eq!(steps.system.calls(), expected);
            assert!(test.files.program.join("x").exists());
        }
    }

    #[test]
    fn a_program_that_windows_blocks_moves_out_of_the_way() {
        let test = Test::new("aside");
        let mut steps = test.installed(User::Windows("S-1-5-21-1001".into()));
        // Nothing can take the place of this folder, but it can get another name.
        let old = test.files.program.with_extension("old.exe");
        fs::remove_file(&test.files.program).unwrap();
        fs::create_dir_all(test.files.program.join("x")).unwrap();
        assert_eq!(steps.install(&test.new), test.success());
        assert_eq!(steps.system.program, b"new");
        assert!(old.join("x").exists());

        // If the new program cannot take its place, the old one comes back.
        fs::remove_dir_all(&old).unwrap();
        let missing = test.home.0.join("missing");
        assert!(super::replace_blocked(&missing, &test.files.program).is_err());
        test.assert_files(false, "new", None);
    }

    #[test]
    fn a_job_that_the_system_refuses_waits_for_the_next_sign_in() {
        for (user, fails, code, calls) in [
            (0, "bootstrap", 5, &[START_MAC; 5][..]),
            (1, "/Create", 1, &[CREATE, ENABLE]),
            (1, "/Run", 2, &[CREATE, RUN, ENABLE]),
        ] {
            let test = Test::new("refused");
            let user = users().into_iter().nth(user).unwrap();
            let mut steps = test.installed(user);
            let mac = is_mac(&steps);
            steps.system.fails = vec![(fails, code)];
            let start = steps.system.now;
            let mut text = format!("The system did not accept the background job (code {code}).");
            if mac {
                text += " Check Login Items & Extensions in System Settings.";
            }
            assert_eq!(steps.install(&test.new), Err(text));
            // One second between two tries.
            let waited = Duration::from_secs(if mac { 4 } else { 0 });
            assert_eq!(steps.system.now - start, waited);
            let all = steps.system.calls();
            assert_eq!(all[all.len() - calls.len()..], commands(calls));
            assert!(steps.system.lock.is_none());
            // The old task can start again. On a Mac the file is enough.
            assert_eq!(steps.system.known, !mac);
            assert!(!steps.system.disabled);
            test.assert_files(mac, "new", Some("<key>Label</key>"));
        }
    }

    #[test]
    fn an_agent_that_does_not_stay_is_a_failure() {
        for lives in [0, 1, 4] {
            for user in users() {
                let test = Test::new("ends");
                let mut steps = test.steps(user);
                steps.system.lives = Duration::from_secs(lives);
                let start = steps.system.now;
                let text = "Installed, but the agent is not running yet. See the log: ";
                let expected = Err(format!("{text}{}", test.log()));
                assert_eq!(steps.install(&test.new), expected);
                assert_eq!(steps.system.now - start, LIMIT);
                assert!(steps.system.known);
                test.assert_files(is_mac(&steps), "new", Some("<key>Label</key>"));

                // Later it runs, and the same command says so.
                steps.system.lives = Duration::MAX;
                assert_eq!(steps.install(&test.new), test.success());
            }
        }
    }

    #[test]
    fn an_uninstall_leaves_only_the_data_and_the_log() {
        for user in users() {
            let test = Test::new("remove");
            let mut steps = test.installed(user);
            let mac = is_mac(&steps);
            let hub = Files::new(HUB, &test.home.0);
            fs::write(&hub.program, "hub").unwrap();
            fs::create_dir_all(test.files.log.parent().unwrap()).unwrap();
            fs::write(&test.files.log, "a line\n").unwrap();
            fs::write(&test.files.pause, "").unwrap();
            fs::write(&test.files.no_programs, "").unwrap();
            fs::write(&test.files.no_servers, "").unwrap();
            fs::write(&test.files.ports, "8080\n").unwrap();
            let removed = format!(
                "Removed. These folders remain: {}, {}",
                test.files.data.display(),
                test.files.log.parent().unwrap().display()
            );
            assert_eq!(steps.uninstall(), Ok(removed.clone()));
            let expected = if mac {
                commands(&[STOP_MAC[1], STOP_MAC[0], STOP_MAC[1]])
            } else {
                commands(&[QUERY, QUERY, DISABLE, END, "schtasks /Delete /F"])
            };
            assert_eq!(steps.system.calls(), expected);
            assert!(!steps.system.known && steps.system.lock.is_none());
            for gone in [&test.files.program, &test.files.job_file] {
                assert!(!gone.exists());
            }
            for file in [
                &hub.program,
                &test.files.log,
                &test.files.pause,
                // The next agent sends no names either.
                &test.files.no_programs,
                &test.files.no_servers,
                &test.files.ports,
                &test.files.lock,
            ] {
                assert!(file.exists(), "{file:?}");
            }

            // The folder of the programs goes with the last one.
            fs::rename(&hub.program, &test.files.program).unwrap();
            assert_eq!(steps.uninstall(), Ok(removed));
            assert!(!test.files.program.parent().unwrap().exists());
            steps.system.calls();
            assert_eq!(steps.uninstall(), Ok("Nothing was installed.".into()));
            let asked = if mac { STOP_MAC[1] } else { QUERY };
            assert_eq!(steps.system.calls(), commands(&[asked]));
        }
    }

    #[test]
    fn an_uninstall_of_the_hub_names_its_database() {
        for user in users() {
            let mut test = Test::new("history");
            test.files = Files::new(HUB, &test.home.0);
            let mut steps = test.steps(user);
            steps.job.role = HUB;
            let text = "Installed. The hub is running and starts when you sign in. Log: ";
            let success = Ok(format!("{text}{}", test.log()));
            assert_eq!(steps.install(&test.new), success);

            let removed = |text: String| {
                let lines: Vec<_> = text.lines().skip(1).map(String::from).collect();
                assert!(
                    text.starts_with("Removed. These folders remain: "),
                    "{text}"
                );
                lines
            };
            // The hub never got as far as its database.
            assert_eq!(removed(steps.uninstall().unwrap()), [""; 0]);
            fs::write(&test.files.database, "history").unwrap();
            assert_eq!(steps.install(&test.new), success);
            fs::write(&test.files.viewer, "a token").unwrap();
            fs::write(&test.files.scheme, "dracula").unwrap();
            assert_eq!(
                removed(steps.uninstall().unwrap()),
                ["The history of your machines is in hub.db."]
            );
            assert_eq!(fs::read(&test.files.database).unwrap(), b"history");
            assert!(!test.files.viewer.exists() && !test.files.scheme.exists());
            assert_eq!(steps.uninstall(), Ok("Nothing was installed.".into()));
        }
    }

    #[test]
    fn an_uninstall_that_fails_says_what_is_left() {
        for user in users() {
            // An agent in a terminal: nothing changes.
            let test = Test::new("left");
            let mut steps = test.installed(user);
            let mac = is_mac(&steps);
            steps.system.terminal = true;
            assert_eq!(steps.uninstall(), Err(STOP.into()));
            assert!(steps.system.known && !steps.system.disabled);
            test.assert_files(mac, "old", Some("old"));
            steps.system.terminal = false;

            // The job cannot be deleted, so the program stays too.
            if mac {
                fs::remove_file(&test.files.job_file).unwrap();
                fs::create_dir(&test.files.job_file).unwrap();
            } else {
                steps.system.fails = vec![("/Delete", 1)];
            }
            let kept = "Could not remove the background job.";
            assert_eq!(steps.uninstall(), Err(kept.into()));
            assert!(test.files.program.exists());
            steps.system.fails.clear();
            let _ = fs::remove_dir(&test.files.job_file);

            // The program cannot be deleted: its path comes in a line of its own.
            fs::remove_file(&test.files.program).unwrap();
            fs::create_dir(&test.files.program).unwrap();
            let start = steps.system.now;
            let text = steps.uninstall().unwrap();
            assert!(text.starts_with("Removed. "), "{text}");
            let line = format!(
                "Delete this file yourself: {}",
                test.files.program.display()
            );
            assert_eq!(text.lines().collect::<Vec<_>>()[1..], [line]);
            assert_eq!(steps.system.now - start, Duration::from_secs(2));
        }
    }

    /// A copy of a small tool of Windows, which runs until its input ends.
    #[cfg(windows)]
    #[test]
    fn a_program_that_runs_is_replaced_and_an_uninstall_names_it() {
        let test = Test::new("busy");
        let mut steps = test.installed(User::Windows("S-1-5-21-1001".into()));
        let run = || {
            fs::copy(r"C:\Windows\System32\sort.exe", &test.files.program).unwrap();
            let mut command = Command::new(&test.files.program);
            command.stdin(std::process::Stdio::piped()).spawn().unwrap()
        };
        let mut busy = run();
        assert_eq!(steps.install(&test.new), test.success());
        assert!(busy.try_wait().unwrap().is_none());
        assert_eq!(fs::read(&test.files.program).unwrap(), b"new");
        busy.kill().unwrap();
        busy.wait().unwrap();

        let mut busy = run();
        let text = steps.uninstall().unwrap();
        let program = &test.files.program;
        let named = text.contains(&program.display().to_string());
        assert_eq!(named, program.exists(), "{text}");
        busy.kill().unwrap();
        busy.wait().unwrap();
    }

    /// The real system. It prints every command with its answer. A failed test shows that.
    struct Shown;

    impl System for Shown {
        fn run(&mut self, command: &mut Command) -> io::Result<Output> {
            let result = Native.run(command);
            // One answer lists every job of the user.
            let answer: String = format!("{result:?}").chars().take(600).collect();
            println!("{command:?}\n    {answer}");
            result
        }

        fn now(&self) -> Instant {
            Native.now()
        }

        fn wait(&mut self, time: Duration) {
            Native.wait(time);
        }
    }

    /// Leaves nothing behind, also after a failure.
    struct Cleanup<'a>(Steps<'a, Shown>);

    impl Drop for Cleanup<'_> {
        fn drop(&mut self) {
            println!("{:?}", self.0.uninstall());
        }
    }

    /// The hub beside a real agent. A part of the test below.
    #[cfg(target_os = "macos")]
    fn the_real_system_runs_a_hub_only_on_this_computer(program: &Path) {
        use std::io::Read;
        let files = Files::of_user(HUB).unwrap();
        let job = Job {
            role: HUB,
            files: &files,
            user: User::read(&mut Shown, false).unwrap(),
        };
        assert!(!job.is_known(&mut Shown), "a hub is installed already");
        assert!(!files.program.exists(), "a hub is installed already");
        assert!(!files.database.exists(), "a hub was here before");
        let mut steps = Cleanup(Steps { job, system: Shown });
        let log = || fs::read_to_string(&files.log).unwrap_or_default();
        let success = "Installed. The hub is running and starts when you sign in. Log: ";
        let success = Ok(format!("{success}{}", files.log.display()));
        assert_eq!(steps.0.install(program), success, "log:\n{}", log());

        let mut stream = std::net::TcpStream::connect("127.0.0.1:7433").unwrap();
        stream.set_read_timeout(Some(LIMIT)).unwrap();
        let request = "GET / HTTP/1.1\r\nHost: 127.0.0.1:7433\r\nConnection: close\r\n\r\n";
        stream.write_all(request.as_bytes()).unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        assert!(answer.starts_with("HTTP/1.1 200 "), "{answer}");

        // Each address where the hub listens is in a line that begins with "n". The machines of
        // GitHub have no Tailscale, so there is only one.
        let log = log();
        let started = log.lines().rfind(|line| line.contains(" started "));
        let (_, pid) = started.unwrap().rsplit_once(" pid=").unwrap();
        let mut lsof = Command::new("/usr/sbin/lsof");
        lsof.args(["-nP", "-a", "-iTCP", "-sTCP:LISTEN", "-Fn", "-p", pid]);
        let listeners = Shown.text(&mut lsof).unwrap();
        let listeners = listeners.lines().filter(|line| line.starts_with('n'));
        assert_eq!(listeners.collect::<Vec<_>>(), ["n127.0.0.1:7433"]);

        let removed = steps.0.uninstall().unwrap();
        let history = "\nThe history of your machines is in hub.db.";
        assert!(removed.ends_with(history), "{removed}");
        assert_eq!(removed.lines().count(), 2, "{removed}");
        assert!(files.database.exists());
        assert!(!files.program.exists() && !files.job_file.exists());
        assert!(!steps.0.job.is_known(&mut Shown));
        assert!(!is_locked(&files).unwrap());
    }

    /// Changes the account that runs it, so it is only for the machines that GitHub lends.
    #[test]
    #[ignore = "installs a real background job, needs CI=true and the built program"]
    fn the_real_system_installs_replaces_restarts_and_removes() {
        assert_eq!(std::env::var("CI").as_deref(), Ok("true"), "only in CI");
        let files = Files::of_user(AGENT).unwrap();
        // The tests are in a folder below the program. How deep depends on the version of Cargo.
        let tests = std::env::current_exe().unwrap();
        let name = format!("t3th3r{}", std::env::consts::EXE_SUFFIX);
        let mut programs = tests.ancestors().map(|folder| folder.join(&name));
        let program = programs.find(|program| program.is_file());
        let program = program.expect("build the program first");

        let user = User::read(&mut Shown, cfg!(windows)).unwrap();
        let job = Job {
            role: AGENT,
            files: &files,
            user,
        };
        // Windows refuses the administrator who runs this, as another test shows.
        if cfg!(target_os = "macos") {
            job.check(&mut Shown).unwrap();
        }
        assert!(!job.is_known(&mut Shown), "an agent is installed already");
        assert!(!files.program.exists(), "an agent is installed already");

        let log = || fs::read_to_string(&files.log).unwrap_or_default();
        // The process IDs of all agents that got the lock, the newest at the end.
        let agents = || -> Vec<String> {
            let log = log();
            let lines = log.lines().filter(|line| line.contains(" started "));
            lines
                .map(|line| line.rsplit_once(" pid=").unwrap().1.into())
                .collect()
        };
        let before = agents().len();
        let mut steps = Cleanup(Steps { job, system: Shown });
        let success = "Installed. The agent is running and starts when you sign in. Log: ";
        let success = Ok(format!("{success}{}", files.log.display()));

        // Twice: the second one replaces an agent that runs.
        for count in 1..=2 {
            assert_eq!(steps.0.install(&program), success, "log:\n{}", log());
            assert_eq!(agents().len(), before + count, "log:\n{}", log());
            assert!(fs::read(&files.program).unwrap() == fs::read(&program).unwrap());
            for file in [&files.program, &files.job_file] {
                assert!(!file.with_extension("new").exists());
            }
            assert_eq!(files.job_file.exists(), !cfg!(windows));
        }

        #[cfg(windows)]
        {
            let mut query = windows_tool("schtasks");
            query.args(["/Query", "/XML", "/TN", &files.job]);
            let xml = String::from_utf8_lossy(&Shown.run(&mut query).unwrap().stdout)
                .replace([' ', '\0', '\r', '\n'], "");
            println!("{xml}");
            let program = files.program.to_str().unwrap().replace('&', "&amp;");
            for (count, setting) in [
                (2, "<Interval>PT1M</Interval>"),
                (0, "<Duration>"),
                (1, "<StartBoundary>2026-01-01T00:00:00</StartBoundary>"),
                (1, "<LogonType>InteractiveToken</LogonType>"),
                (2, "<UserId>"),
                (0, "HighestAvailable"),
                (
                    1,
                    "<MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>",
                ),
                (
                    1,
                    "<DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>",
                ),
                (1, "<StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>"),
                (1, "<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>"),
                (1, "<Priority>5</Priority>"),
                (1, "<Arguments>agentrun</Arguments>"),
                (
                    1,
                    &format!("<Command>{}</Command>", program.replace(' ', "")),
                ),
            ] {
                assert_eq!(xml.matches(setting).count(), count, "{setting}");
            }
        }

        // The system starts a killed agent again.
        let killed = agents().pop().unwrap();
        let mut kill = if cfg!(windows) {
            let mut kill = windows_tool("taskkill");
            kill.args(["/F", "/PID"]);
            kill
        } else {
            let mut kill = Command::new("/bin/kill");
            kill.arg("-KILL");
            kill
        };
        assert!(Shown.run(kill.arg(&killed)).unwrap().status.success());
        let start = Instant::now();
        while agents().len() < before + 3 {
            assert!(start.elapsed().as_secs() < 75, "log:\n{}", log());
            Shown.wait(POLL);
        }
        println!("back after {} s", start.elapsed().as_secs());
        assert_ne!(agents().pop().unwrap(), killed);

        // The hub comes and goes, and at the end the same agent still runs.
        #[cfg(target_os = "macos")]
        the_real_system_runs_a_hub_only_on_this_computer(&program);
        assert!(files.program.exists() && is_locked(&files).unwrap());

        let removed = steps.0.uninstall().unwrap();
        let expected = "Removed. These folders remain: ";
        assert!(removed.starts_with(expected), "{removed}");
        assert_eq!(removed.lines().count(), 1, "{removed}");
        assert!(!files.program.parent().unwrap().exists());
        assert!(!files.job_file.exists());
        assert!(!steps.0.job.is_known(&mut Shown));
        assert!(!is_locked(&files).unwrap());
        assert_eq!(steps.0.uninstall(), Ok("Nothing was installed.".into()));
        assert_eq!(agents().len(), before + 3, "log:\n{}", log());
    }
}
