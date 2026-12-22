//! The background job of one role: a LaunchAgent on a Mac, a scheduled task on Windows.

use super::files::Files;
use std::env;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const NO_ID: &str = "Could not read your user ID.";

/// The tools and the clock of the system. Tests use invented ones.
pub trait System {
    /// Runs a tool without any input.
    fn run(&mut self, command: &mut Command) -> io::Result<Output>;
    fn now(&self) -> Instant;
    fn wait(&mut self, time: Duration);

    /// The exit code, or -1 if the tool did not start or did not end by itself.
    fn code(&mut self, command: &mut Command) -> i32 {
        let output = self.run(command).ok();
        output.and_then(|output| output.status.code()).unwrap_or(-1)
    }

    /// What the tool says if it succeeds.
    fn text(&mut self, command: &mut Command) -> Option<String> {
        let output = self.run(command).ok()?;
        let text = String::from_utf8_lossy(&output.stdout);
        output.status.success().then(|| text.into_owned())
    }
}

pub struct Native;

impl System for Native {
    fn run(&mut self, command: &mut Command) -> io::Result<Output> {
        command.stdin(Stdio::null()).output()
    }

    fn now(&self) -> Instant {
        Instant::now()
    }

    fn wait(&mut self, time: Duration) {
        thread::sleep(time);
    }
}

fn launchctl(verb: &str) -> Command {
    let mut command = Command::new("/bin/launchctl");
    command.arg(verb);
    command
}

/// A tool of Windows, by its full path.
pub fn windows_tool(name: &str) -> Command {
    let windows = env::var_os("SystemRoot").unwrap_or_else(|| OsString::from(r"C:\Windows"));
    let folder = PathBuf::from(windows).join("System32");
    Command::new(folder.join(format!("{name}.exe")))
}

/// Who owns the job. This also says for which system it is.
pub enum User {
    /// The user ID.
    Mac(String),
    /// The security ID.
    Windows(String),
}

impl User {
    /// The user who runs this program. That must not be root.
    pub fn read(system: &mut impl System, windows: bool) -> Result<Self, &'static str> {
        let user = if windows {
            let mut whoami = windows_tool("whoami");
            let text = system.text(whoami.args(["/user", "/fo", "csv", "/nh"]));
            // "computer\name","S-1-5-21-..."
            let text = text.unwrap_or_default();
            let id = text.trim_end().trim_end_matches('"');
            let id = id.rsplit('"').next().unwrap_or_default();
            let numbers = id.strip_prefix("S-1-").unwrap_or_default();
            let is_id = numbers.split('-').all(is_number);
            is_id.then(|| Self::Windows(id.into()))
        } else {
            let text = system.text(Command::new("/usr/bin/id").arg("-u"));
            let text = text.unwrap_or_default();
            let id = text.trim_end();
            if id == "0" {
                return Err("Run this command without sudo.");
            }
            is_number(id).then(|| Self::Mac(id.into()))
        };
        user.ok_or(NO_ID)
    }
}

fn is_number(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

pub struct Job<'a> {
    pub role: &'a str,
    pub files: &'a Files,
    pub user: User,
}

impl Job<'_> {
    /// Whether this user can have a background job.
    pub fn check(&self, system: &mut impl System) -> Result<(), &'static str> {
        match &self.user {
            User::Mac(id) => match system.code(launchctl("print").arg(format!("gui/{id}"))) {
                0 => Ok(()),
                _ => Err("Sign in on this Mac first, then run this command again."),
            },
            User::Windows(_) => {
                let mut whoami = windows_tool("whoami");
                let groups = system.text(whoami.args(["/groups", "/fo", "csv", "/nh"]));
                // The level of a normal terminal. An administrator has a higher one.
                if groups.ok_or(NO_ID)?.contains("\"S-1-16-8192\"") {
                    Ok(())
                } else {
                    Err("Run this command in a normal terminal, not as administrator.")
                }
            }
        }
    }

    /// The contents of the job file, or nothing if the path of the program is not valid text.
    pub fn text(&self) -> Option<Vec<u8>> {
        let program = self.files.program.to_str()?;
        let program = program
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let (role, job) = (self.role, &self.files.job);
        Some(match &self.user {
            User::Mac(_) => format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>Label</key><string>{job}</string>
  <key>ProgramArguments</key><array>
    <string>{program}</string>
    <string>{role}</string><string>run</string>
  </array>
  <key>KeepAlive</key><true/>
  <key>ProcessType</key><string>Interactive</string>
  <key>LegacyTimers</key><true/>
</dict></plist>
"#
            )
            .into_bytes(),
            // The trigger without an end starts an agent that ended, within one minute.
            User::Windows(id) => format!(
                r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Description>{job}</Description></RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Repetition><Interval>PT1M</Interval></Repetition>
      <UserId>{id}</UserId>
    </LogonTrigger>
    <TimeTrigger>
      <StartBoundary>2026-01-01T00:00:00</StartBoundary>
      <Repetition><Interval>PT1M</Interval></Repetition>
    </TimeTrigger>
  </Triggers>
  <Principals><Principal id="Author">
    <UserId>{id}</UserId>
    <LogonType>InteractiveToken</LogonType>
    <RunLevel>LeastPrivilege</RunLevel>
  </Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>5</Priority>
  </Settings>
  <Actions Context="Author"><Exec>
    <Command>{program}</Command>
    <Arguments>{role} run</Arguments>
  </Exec></Actions>
</Task>
"#
            )
            // Task Scheduler wants UTF-16 with a byte-order mark.
            .encode_utf16()
            .fold(vec![0xFF, 0xFE], |mut bytes, unit| {
                bytes.extend(unit.to_le_bytes());
                bytes
            }),
        })
    }

    fn launchd_target(&self, id: &str) -> String {
        format!("gui/{id}/{}", self.files.job)
    }

    fn schtasks(&self, verb: &str) -> Command {
        let mut command = windows_tool("schtasks");
        command.args([verb, "/TN", &self.files.job]);
        command
    }

    /// Whether the system has this job now.
    pub fn is_known(&self, system: &mut impl System) -> bool {
        let mut command = match &self.user {
            User::Mac(id) => {
                let mut print = launchctl("print");
                print.arg(self.launchd_target(id));
                print
            }
            User::Windows(_) => self.schtasks("/Query"),
        };
        system.code(&mut command) == 0
    }

    /// Asks the system to end the agent and not to start it again. False if it refuses.
    pub fn stop(&self, system: &mut impl System) -> bool {
        match &self.user {
            // This also takes the job away. Whether it worked shows in `has_stopped`.
            User::Mac(id) => {
                system.code(launchctl("bootout").arg(self.launchd_target(id)));
            }
            User::Windows(_) if self.is_known(system) => {
                // Otherwise the minute trigger could start the old program again.
                if system.code(self.schtasks("/Change").arg("/DISABLE")) != 0 {
                    return false;
                }
                system.code(&mut self.schtasks("/End"));
            }
            User::Windows(_) => {}
        }
        true
    }

    /// Whether nothing can start the agent again. launchd may need a moment for that.
    pub fn has_stopped(&self, system: &mut impl System) -> bool {
        matches!(self.user, User::Windows(_)) || !self.is_known(system)
    }

    /// Starts the job that is in the job file. An error is the exit code of the tool.
    pub fn start(&self, system: &mut impl System) -> Result<(), i32> {
        let file = &self.files.job_file;
        match &self.user {
            User::Mac(id) => {
                let mut bootstrap = launchctl("bootstrap");
                bootstrap.arg(format!("gui/{id}")).arg(file);
                let mut tries = 1;
                loop {
                    match system.code(&mut bootstrap) {
                        0 => return Ok(()),
                        code if tries == 5 => return Err(code),
                        // Just after the end of the old job launchd may refuse for a moment.
                        _ => system.wait(Duration::from_secs(1)),
                    }
                    tries += 1;
                }
            }
            User::Windows(_) => {
                let mut create = self.schtasks("/Create");
                create.arg("/XML").arg(file).arg("/F");
                for mut command in [create, self.schtasks("/Run")] {
                    let code = system.code(&mut command);
                    if code != 0 {
                        // The old task, if it is still there, was switched off.
                        system.code(self.schtasks("/Change").arg("/ENABLE"));
                        return Err(code);
                    }
                }
                Ok(())
            }
        }
    }

    /// Starts the job again that was there before `stop`, if there was one.
    pub fn resume(&self, system: &mut impl System) {
        match &self.user {
            User::Mac(_) if self.files.job_file.exists() => {
                let _ = self.start(system);
            }
            User::Mac(_) => {}
            User::Windows(_) => {
                system.code(self.schtasks("/Change").arg("/ENABLE"));
                system.code(&mut self.schtasks("/Run"));
            }
        }
    }

    /// Deletes a job that has stopped. True if there is none any more.
    pub fn delete(&self, system: &mut impl System) -> bool {
        match &self.user {
            User::Mac(_) => {
                let _ = fs::remove_file(&self.files.job_file);
                !self.files.job_file.exists()
            }
            User::Windows(_) => {
                system.code(self.schtasks("/Delete").arg("/F")) == 0 || !self.is_known(system)
            }
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::super::AGENT;
    use super::*;
    use std::collections::VecDeque;

    /// Gives each command the next answer.
    struct Answers(VecDeque<(&'static str, i32, &'static str)>);

    impl System for Answers {
        fn run(&mut self, command: &mut Command) -> io::Result<Output> {
            let (expected, code, text) = self.0.pop_front().expect("one more command");
            assert_eq!(said(command), expected);
            Ok(answer(code, text))
        }

        fn now(&self) -> Instant {
            unreachable!()
        }

        fn wait(&mut self, _: Duration) {
            unreachable!()
        }
    }

    /// The tool without its folder, and what it gets. The folder must be one of the system's.
    pub fn said(command: &Command) -> String {
        let program = command.get_program().to_str().unwrap().replace('\\', "/");
        let (folder, tool) = program.rsplit_once('/').unwrap();
        match tool.strip_suffix(".exe") {
            Some(_) => assert!(
                folder.to_lowercase().ends_with(":/windows/system32"),
                "{folder}"
            ),
            None => assert!(["/bin", "/usr/bin"].contains(&folder), "{folder}"),
        }
        let words = command.get_args().map(|word| word.to_str().unwrap());
        let words: Vec<_> = [tool].into_iter().chain(words).collect();
        words.join(" ")
    }

    pub fn answer(code: i32, text: &str) -> Output {
        #[cfg(unix)]
        let status = std::os::unix::process::ExitStatusExt::from_raw(code << 8);
        #[cfg(windows)]
        let status = std::os::windows::process::ExitStatusExt::from_raw(code as u32);
        Output {
            status,
            stdout: text.into(),
            stderr: Vec::new(),
        }
    }

    /// The first step: who runs this, and may that user have a background job?
    fn check(
        windows: bool,
        answers: &[(&'static str, i32, &'static str)],
    ) -> Result<String, &'static str> {
        let files = &Files::new(AGENT, "home".as_ref());
        let mut system = Answers(answers.iter().copied().collect());
        let user = User::read(&mut system, windows);
        let result = user.and_then(|user| {
            let job = Job {
                role: AGENT,
                files,
                user,
            };
            job.check(&mut system)?;
            match job.user {
                User::Mac(id) if !windows => Ok(id),
                User::Windows(id) if windows => Ok(id),
                _ => Err("the wrong system"),
            }
        });
        assert!(system.0.is_empty(), "{:?}", system.0);
        result
    }

    #[test]
    fn a_mac_needs_a_normal_user_who_is_signed_in() {
        let id = "id -u";
        assert_eq!(
            check(
                false,
                &[(id, 0, "501\n"), ("launchctl print gui/501", 0, "")]
            ),
            Ok("501".into())
        );
        assert_eq!(
            check(
                false,
                &[(id, 0, "501\n"), ("launchctl print gui/501", 113, "")]
            ),
            Err("Sign in on this Mac first, then run this command again.")
        );
        // `agent run` asks only this.
        let mut root = Answers([(id, 0, "0\n")].into());
        assert_eq!(
            User::read(&mut root, false).err(),
            Some("Run this command without sudo.")
        );
        for (code, text) in [(1, "501\n"), (0, ""), (0, "\n"), (0, "501 502"), (0, "-2")] {
            assert_eq!(
                check(false, &[(id, code, text)]),
                Err("Could not read your user ID."),
                "{text}"
            );
        }
    }

    #[test]
    fn windows_needs_a_terminal_at_the_normal_level() {
        let user = "whoami.exe /user /fo csv /nh";
        let groups = "whoami.exe /groups /fo csv /nh";
        let sid = "S-1-5-21-1000000001-1000000002-1000000003-1001";
        let me = "\"pc & co\\a user\",\"S-1-5-21-1000000001-1000000002-1000000003-1001\"\r\n";
        let normal = "\"Everyone\",\"Well-known group\",\"S-1-1-0\",\"Enabled group\"\r\n\
                      \"Mandatory Label\\Medium Mandatory Level\",\"Label\",\"S-1-16-8192\",\"\"\r\n";
        assert_eq!(
            check(true, &[(user, 0, me), (groups, 0, normal)]),
            Ok(sid.into())
        );
        let elevated = "Run this command in a normal terminal, not as administrator.";
        for level in [
            "S-1-16-12288",
            "S-1-16-16384",
            "S-1-16-4096",
            "S-1-16-81920",
        ] {
            let text = normal.replace("S-1-16-8192", level).leak();
            assert_eq!(
                check(true, &[(user, 0, me), (groups, 0, text)]),
                Err(elevated),
                "{level}"
            );
        }
        assert_eq!(
            check(true, &[(user, 0, me), (groups, 1, normal)]),
            Err("Could not read your user ID.")
        );
        for (code, text) in [
            (1, me),
            (0, ""),
            (0, "\"a user\",\"\""),
            (0, "\"a user\",\"S-1-\""),
            (0, "\"a user\",\"S-1-5<21\""),
        ] {
            assert_eq!(
                check(true, &[(user, code, text)]),
                Err("Could not read your user ID."),
                "{text}"
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn launchd_reads_every_key_of_the_job() {
        use super::super::files::tests::TestHome;
        use serde_json::{Value, json};
        let home = TestHome::new("plist <x>");
        let files = home.files();
        let job = Job {
            role: AGENT,
            files: &files,
            user: User::Mac("501".into()),
        };
        let file = home.0.join("job.plist");
        std::fs::write(&file, job.text().unwrap()).unwrap();
        let plutil = |options: &[&str]| {
            let mut command = Command::new("/usr/bin/plutil");
            command.args(options).arg(&file).output().unwrap()
        };
        assert!(plutil(&["-lint"]).status.success());
        let read = plutil(&["-convert", "json", "-o", "-"]).stdout;
        assert_eq!(
            serde_json::from_slice::<Value>(&read).unwrap(),
            json!({
                "Label": "t3th3r.agent",
                "ProgramArguments": [files.program, "agent", "run"],
                "KeepAlive": true,
                "ProcessType": "Interactive",
                "LegacyTimers": true,
            })
        );
    }

    #[test]
    fn the_job_names_the_program_and_the_role() {
        let files = Files::new("hub", std::path::Path::new("a home & <more>"));
        let mut job = Job {
            role: "hub",
            files: &files,
            user: User::Mac("501".into()),
        };
        let program = files.program.to_str().unwrap();
        assert!(program.contains(" & "));
        let program = program
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");

        let text = String::from_utf8(job.text().unwrap()).unwrap();
        for part in [
            &format!("<key>Label</key><string>{}</string>", files.job),
            &format!("<string>{program}</string>"),
            "<string>hub</string><string>run</string>",
        ] {
            assert!(text.contains(part), "{part}");
        }

        // Task Scheduler gets UTF-16 with a byte-order mark.
        job.user = User::Windows("S-1-5-21-1001".into());
        let bytes = job.text().unwrap();
        let units: Vec<_> = bytes
            .chunks(2)
            .map(|pair| u16::from_le_bytes(pair.try_into().unwrap()))
            .collect();
        assert_eq!(units[0], 0xFEFF);
        let text = String::from_utf16(&units[1..]).unwrap();
        assert!(text.starts_with("<?xml version=\"1.0\" encoding=\"UTF-16\"?>"));
        assert_eq!(text.matches("<UserId>S-1-5-21-1001</UserId>").count(), 2);
        assert_eq!(text.matches("<Interval>PT1M</Interval>").count(), 2);
        for part in [
            &format!("<Description>{}</Description>", files.job),
            &format!("<Command>{program}</Command>"),
            "<Arguments>hub run</Arguments>",
        ] {
            assert!(text.contains(part), "{part}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_path_that_is_not_text_gives_no_job() {
        use std::os::unix::ffi::OsStrExt;
        let files = Files::new(
            AGENT,
            std::path::Path::new(std::ffi::OsStr::from_bytes(b"/\xff")),
        );
        for user in [User::Mac("501".into()), User::Windows("S-1-5".into())] {
            let job = Job {
                role: AGENT,
                files: &files,
                user,
            };
            assert!(job.text().is_none());
        }
    }
}
