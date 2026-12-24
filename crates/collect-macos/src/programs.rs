//! The processes of the account that runs the agent. Without administrator rights macOS gives nothing about
//! the others. All calls are in `libproc.h`. That header says that it has private interfaces, which can
//! change in future releases.
//!
//! The path of a process only gives its short name and is not kept. Arguments are never read. No error here
//! says anything about a process.

use crate::native::{logical_cpus, timebase};
use std::collections::HashMap;
use std::ffi::c_void;
use std::io;
use std::mem::{MaybeUninit, size_of, size_of_val};
use std::ptr;
use std::time::Instant;
use t3th3r_proto::v2::{Moment, Pass, Process, ProgramList, Programs, Scope, Source};

/// Only the processes of one user. This is from `sys/proc_info.h`, because the crate libc does not have it.
const PROC_UID_ONLY: u32 = 4;

/// The short name of each process, by its number and its start, with the `ri_uuid` of its program. A tool
/// that updates itself deletes its old file, and then the system does not know the path any more.
type Names = HashMap<(libc::pid_t, u64), ([u8; 16], String)>;

pub(crate) struct AccountPrograms {
    list: ProgramList,
    names: Names,
}

impl Default for AccountPrograms {
    fn default() -> Self {
        Self {
            list: ProgramList::new(Source::MACOS_LIBPROC, Scope::ACCOUNT),
            names: Names::new(),
        }
    }
}

impl AccountPrograms {
    pub fn sample(&mut self, now: Moment, wanted: bool) -> Programs {
        if !wanted {
            self.names.clear();
        }
        self.list.sample(now, wanted, || read(&mut self.names))
    }
}

/// Reads all processes of this account once. None if anything could be missing.
fn read(names: &mut Names) -> Option<Pass> {
    let begin = Instant::now();
    let processes = processes(numbers(room()?)?, names)?;
    Some(Pass {
        processes,
        took: begin.elapsed(),
        logical_cpus: logical_cpus()?,
    })
}

/// The processes with these numbers, which must have the own one with them. None if anything else than the
/// end of a process stands in the way.
fn processes(numbers: Vec<libc::pid_t>, names: &mut Names) -> Option<Vec<Process>> {
    let clock = timebase()?;
    let mut usages = Vec::with_capacity(numbers.len());
    for number in numbers {
        match usage(number) {
            // One that has ended stays in the list until its parent asks for its exit code.
            Ok(usage) if usage.ri_proc_exit_abstime == 0 => usages.push((number, usage)),
            Ok(_) | Err(libc::ESRCH) => {}
            Err(_) => return None,
        }
    }
    let mut kept = Names::with_capacity(usages.len());
    let mut processes = Vec::with_capacity(usages.len());
    for (number, usage) in usages {
        let start = usage.ri_proc_start_abstime;
        let known = names.remove(&(number, start));
        let name = kept_name(known, usage.ri_uuid).or_else(|| name(number));
        if let Some(name) = &name {
            kept.insert((number, start), (usage.ri_uuid, name.clone()));
        }
        // Both are ticks of the Mach clock.
        let ticks = usage.ri_user_time.checked_add(usage.ri_system_time)?;
        processes.push(Process {
            number: number.try_into().ok()?,
            start,
            name,
            cpu_time: clock.duration(ticks)?,
            memory_bytes: usage.ri_phys_footprint,
        });
    }
    // The names of processes that have ended go away here.
    *names = kept;
    let own = std::process::id();
    processes
        .iter()
        .any(|one| one.number == own)
        .then_some(processes)
}

/// The name from the pass before, if the process surely runs the same program. `exec` changes the program, but
/// not the number and the start. Without a UUID, which is then all zeros, nobody can tell. Two copies of one
/// file have the same UUID, so after an `exec` from one to the other the old name stays.
fn kept_name(known: Option<([u8; 16], String)>, program: [u8; 16]) -> Option<String> {
    let known = known.filter(|(before, _)| *before == program && program != [0; 16]);
    known.map(|(_, name)| name)
}

/// How many numbers to make room for: as many as the system asks for, and a few that can start until then.
fn room() -> Option<usize> {
    // SAFETY: Without a buffer the call writes nothing and gives the size in bytes that it needs.
    let bytes = unsafe { libc::proc_listpids(PROC_UID_ONLY, user(), ptr::null_mut(), 0) };
    // An error is 0.
    let bytes = usize::try_from(bytes).ok().filter(|bytes| *bytes > 0)?;
    Some(bytes / size_of::<libc::pid_t>() + 64)
}

fn user() -> libc::uid_t {
    // SAFETY: This call has no arguments and always works.
    unsafe { libc::geteuid() }
}

/// The numbers of all processes of this account.
fn numbers(room: usize) -> Option<Vec<libc::pid_t>> {
    whole(room, |numbers| {
        // A smaller size than the real one is safe.
        let bytes = size_of_val(numbers).try_into().unwrap_or(i32::MAX);
        // SAFETY: The buffer is live and has at least so many bytes. Every bit pattern is a number.
        unsafe { libc::proc_listpids(PROC_UID_ONLY, user(), numbers.as_mut_ptr().cast(), bytes) }
    })
}

/// The whole list from `fill`, which gives the size of what it wrote in bytes. If there is not enough room,
/// macOS cuts the list and says nothing. So a full buffer counts as cut, and the next one is twice as large.
fn whole(room: usize, fill: impl Fn(&mut [libc::pid_t]) -> i32) -> Option<Vec<libc::pid_t>> {
    for room in [room, room * 2, room * 4, room * 8] {
        let mut numbers = vec![0; room];
        let bytes = usize::try_from(fill(&mut numbers)).ok()?;
        let count = bytes / size_of::<libc::pid_t>();
        // An error is 0.
        if !(1..=room).contains(&count) || !bytes.is_multiple_of(size_of::<libc::pid_t>()) {
            return None;
        }
        if count < room {
            numbers.truncate(count);
            return Some(numbers);
        }
    }
    None
}

/// The error is the one of the system.
fn usage(number: libc::pid_t) -> Result<libc::rusage_info_v0, i32> {
    let mut usage = MaybeUninit::<libc::rusage_info_v0>::zeroed();
    // SAFETY: This version of the call writes exactly this structure, into live storage.
    let result =
        unsafe { libc::proc_pid_rusage(number, libc::RUSAGE_INFO_V0, usage.as_mut_ptr().cast()) };
    if result != 0 {
        return Err(io::Error::last_os_error().raw_os_error().unwrap_or(0));
    }
    // SAFETY: The structure has only whole numbers, so zeros are valid too.
    Ok(unsafe { usage.assume_init() })
}

fn name(number: libc::pid_t) -> Option<String> {
    match text(number, libc::proc_pidpath) {
        Some(path) => Some(short_name(&path).into()),
        // The file of the program is gone.
        None => text(number, libc::proc_name),
    }
}

type TextCall = unsafe extern "C" fn(libc::c_int, *mut c_void, u32) -> libc::c_int;

/// What `proc_pidpath` or `proc_name` says about a process.
fn text(number: libc::pid_t, call: TextCall) -> Option<String> {
    let mut text = [0_u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: Both calls write at most so many bytes, into live storage.
    let length = unsafe { call(number, text.as_mut_ptr().cast(), text.len() as u32) };
    // Without the zero at the end. An error is 0.
    let text = text.get(..usize::try_from(length).ok()?)?;
    (!text.is_empty()).then(|| String::from_utf8_lossy(text).into_owned())
}

/// The app that the program is a part of, or the name of its file. Some installers call the file only by its
/// version. In the three places where they put it, the folder of the tool has the name. Elsewhere the name
/// of a folder could be private.
fn short_name(path: &str) -> &str {
    let (folders, file) = path.rsplit_once('/').unwrap_or(("", path));
    let folders: Vec<&str> = folders.split('/').collect();
    let mut apps = folders
        .iter()
        .filter_map(|folder| folder.strip_suffix(".app"));
    // The first one is the outermost.
    if let Some(app) = apps.find(|app| !app.is_empty()) {
        return app;
    }
    match folders[..] {
        [.., "share" | "lib" | "opt", tool, "versions"] if !file.contains(char::is_alphabetic) => {
            tool
        }
        _ => file,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::hint::black_box;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::time::Duration;
    use t3th3r_proto::api::Program;
    use t3th3r_proto::v2::Clocks;

    #[test]
    fn a_name_comes_from_the_app_the_tool_or_the_file() {
        for (path, name) in [
            (
                "/Applications/Example Browser.app/Contents/Frameworks/Example Framework.framework/\
                 Helpers/Example Helper.app/Contents/MacOS/Example Helper",
                "Example Browser",
            ),
            ("/Users/NAME/Applications/A.b.app/Contents/MacOS/x", "A.b"),
            // Only a folder is an app.
            ("/Users/NAME/example.app", "example.app"),
            ("/Users/NAME/.app/tool", "tool"),
            ("/Users/NAME/Example.apps/tool", "tool"),
            (
                "/Users/NAME/.local/share/example-tool/versions/1.2.3",
                "example-tool",
            ),
            ("/usr/local/lib/example-tool/versions/1.2.3", "example-tool"),
            ("/opt/example-tool/versions/20", "example-tool"),
            // The file has a name of its own.
            ("/opt/example-tool/versions/1.2.3-beta", "1.2.3-beta"),
            ("/opt/example-tool/versions/node", "node"),
            // The folder can be anything.
            ("/Users/NAME/SecretClient/versions/2.0", "2.0"),
            ("/Users/NAME/versions/1.2", "1.2"),
            ("/opt/SecretClient/2.0", "2.0"),
            ("/opt/SecretClient/versions/more/2.0", "2.0"),
            ("/opt/versions/2.0", "2.0"),
            ("versions/2.0", "2.0"),
            ("/usr/bin/python3.14", "python3.14"),
            ("/opt/SecretClient/versions/\u{4f8b}", "\u{4f8b}"),
            ("example", "example"),
        ] {
            assert_eq!(short_name(path), name);
        }
    }

    #[test]
    fn only_the_same_program_keeps_its_name() {
        let kept = |before, now| kept_name(Some(([before; 16], "example-tool".into())), [now; 16]);
        assert!(kept(1, 1).as_deref() == Some("example-tool"));
        assert!(kept(1, 2).is_none());
        // Two programs without a UUID can be different ones.
        assert!(kept(0, 0).is_none());
        assert!(kept_name(None, [1; 16]).is_none());
    }

    /// macOS cuts a list that is too long for the buffer, and calls that a success.
    #[test]
    fn a_list_of_processes_is_whole_or_missing() {
        // An invented system with so many processes, and the sizes that it was asked for.
        let read = |room, count: usize| {
            let asked = std::cell::RefCell::new(Vec::new());
            let numbers = whole(room, |numbers| {
                asked.borrow_mut().push(numbers.len());
                let count = count.min(numbers.len());
                for (number, value) in numbers[..count].iter_mut().zip(1..) {
                    *number = value;
                }
                count as i32 * 4
            });
            let whole: Vec<_> = (1..=count as i32).collect();
            assert!(numbers.as_ref().is_none_or(|numbers| *numbers == whole));
            (numbers.is_some(), asked.into_inner())
        };
        assert_eq!(read(100, 99), (true, vec![100]));
        assert_eq!(read(100, 100), (true, vec![100, 200]));
        assert_eq!(read(100, 799), (true, vec![100, 200, 400, 800]));
        assert_eq!(read(100, 800), (false, vec![100, 200, 400, 800]));
        // An error, half a number, and more than there was room for.
        for bytes in [0, -1, i32::MIN, 6, 804, i32::MAX - 3] {
            assert_eq!(whole(100, |_| bytes), None, "{bytes}");
        }
        assert_eq!(whole(0, |_| 0), None);

        // This Mac. A process that is there before and after is there in between too.
        let all = || numbers(room().unwrap()).unwrap();
        for room in [1, 100] {
            let before = all();
            let some = numbers(room);
            let after = all();
            let stayed = before.iter().filter(|number| after.contains(number));
            assert!(stayed.clone().count() > 0);
            if let Some(some) = some {
                assert_eq!(stayed.filter(|number| !some.contains(number)).count(), 0);
            }
        }
    }

    /// The folder of one test. It goes away at the end, also after a failure.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let name = format!("t3th3r {name} {}", std::process::id());
            Self(std::env::temp_dir().join(name))
        }

        /// A copy of this test program.
        fn program(&self, path: &str) -> PathBuf {
            let program = self.0.join(path);
            fs::create_dir_all(program.parent().unwrap()).unwrap();
            fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
            program
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const TASK: &str = "T3TH3R_TEST_CHILD";
    const BLOCK_BYTES: u64 = 200 << 20;

    fn own_cpu_time() -> Duration {
        let mut usage = MaybeUninit::<libc::rusage>::zeroed();
        // SAFETY: The call writes one structure, for which zeros are valid too.
        let usage = unsafe {
            assert_eq!(libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()), 0);
            usage.assume_init()
        };
        let time = |time: libc::timeval| {
            Duration::from_secs(time.tv_sec as u64) + Duration::from_micros(time.tv_usec as u64)
        };
        time(usage.ru_utime) + time(usage.ru_stime)
    }

    /// Reads a file as a part of the memory, as programs do with a model. The parent has made it.
    fn read_mapped_file() {
        use std::os::fd::AsRawFd;
        let file = std::env::current_exe().unwrap().with_extension("model");
        let file = fs::File::open(file).unwrap();
        let bytes = file.metadata().unwrap().len() as usize;
        let (kind, file) = (libc::MAP_SHARED, file.as_raw_fd());
        // SAFETY: The system picks a free place. The file keeps its length, and nobody writes to it.
        let all = unsafe {
            let start = libc::mmap(ptr::null_mut(), bytes, libc::PROT_READ, kind, file, 0);
            assert!(start != libc::MAP_FAILED);
            std::slice::from_raw_parts(start.cast::<u8>(), bytes)
        };
        assert!(bytes > 0 && all.iter().step_by(4_096).all(|byte| *byte == 0));
    }

    /// No test by itself. The other tests start this program again with only this one and a task. It then
    /// says how much CPU time it has used, and stays until its input ends.
    #[test]
    fn child() {
        let Ok(task) = std::env::var(TASK) else {
            return;
        };
        let mut block = Vec::new();
        match task.as_str() {
            "busy" => {
                while own_cpu_time() < Duration::from_millis(300) {
                    black_box((0..100_000_u64).fold(0, |sum, number| sum ^ black_box(number)));
                }
            }
            "fill" => block.resize(BLOCK_BYTES as usize, 1_u8),
            "map" => read_mapped_file(),
            _ => {}
        }
        let mut out = io::stdout().lock();
        write!(out, "\nused {}\n", own_cpu_time().as_micros()).unwrap();
        out.flush().unwrap();
        let _ = io::stdin().read(&mut [0]);
        black_box(&block);
    }

    /// It ends with the test, also after a failure.
    struct Child {
        process: std::process::Child,
        /// The CPU time that it said, when its work was done.
        used: Duration,
    }

    impl Child {
        fn start(program: &Path, task: &str) -> Self {
            let words = ["--exact", "programs::tests::child", "--nocapture"];
            let mut command = Command::new(program);
            command.args(words).arg("invented-argument").env(TASK, task);
            Self::with(&mut command)
        }

        fn with(command: &mut Command) -> Self {
            command.stdin(Stdio::piped()).stdout(Stdio::piped());
            let mut child = Self {
                process: command.spawn().unwrap(),
                used: Duration::ZERO,
            };
            child.wait_for_its_work();
            child
        }

        fn wait_for_its_work(&mut self) {
            // The output ends if the child does, so this cannot wait for good.
            let out = BufReader::new(self.process.stdout.as_mut().unwrap());
            let mut lines = out.lines().map(Result::unwrap);
            let used = lines.find_map(|line| Some(line.strip_prefix("used ")?.parse().unwrap()));
            self.used = Duration::from_micros(used.expect("the child ended too early"));
        }

        fn number(&self) -> u32 {
            self.process.id()
        }

        /// Lets it end, but does not ask for its exit code.
        fn end(&mut self) {
            drop(self.process.stdin.take());
            let mut info = MaybeUninit::<libc::siginfo_t>::zeroed();
            let flags = libc::WEXITED | libc::WNOWAIT;
            // SAFETY: The call writes one structure. The child is ours, and nobody has collected it yet.
            let result =
                unsafe { libc::waitid(libc::P_PID, self.number(), info.as_mut_ptr(), flags) };
            assert_eq!(result, 0);
        }
    }

    impl Drop for Child {
        fn drop(&mut self) {
            let _ = self.process.kill();
            let _ = self.process.wait();
        }
    }

    /// All processes of this account. One that changes its user in this moment costs the pass.
    fn all(names: &mut Names) -> Vec<Process> {
        let start = Instant::now();
        loop {
            if let Some(pass) = read(names) {
                return pass.processes;
            }
            assert!(start.elapsed() < Duration::from_secs(10));
        }
    }

    /// Only these children.
    fn only<const N: usize>(names: &mut Names, children: [&Child; N]) -> Vec<Process> {
        let own = std::process::id();
        let numbers = children.map(Child::number).into_iter().chain([own]);
        let numbers = numbers.map(|number| number as libc::pid_t).collect();
        let mut processes = processes(numbers, names).unwrap();
        processes.retain(|one| one.number != own);
        processes
    }

    fn name_of(names: &mut Names, child: &Child) -> String {
        only(names, [child]).remove(0).name.unwrap()
    }

    fn at(ms: u64) -> Moment {
        let clocks = Clocks {
            boot_ms: ms,
            awake_ms: ms,
        };
        Moment {
            unix_ms: 1_700_000_000_000 + ms,
            clocks,
        }
    }

    /// The programs by CPU usage in a window of 1 s, by the clock of the test.
    fn list(first: Vec<Process>, last: Vec<Process>) -> Vec<Program> {
        let pass = |processes| {
            Some(Pass {
                processes,
                took: Duration::ZERO,
                logical_cpus: logical_cpus().unwrap(),
            })
        };
        let mut list = ProgramList::new(Source::MACOS_LIBPROC, Scope::ACCOUNT);
        list.sample(at(0), true, || pass(first));
        match list.sample(at(1_000), true, || pass(last)) {
            Programs::Measured { by_cpu, .. } => by_cpu,
            Programs::Unavailable { reason, .. } => panic!("{reason}"),
        }
    }

    #[test]
    fn a_process_has_the_name_of_its_program_and_never_that_of_a_folder() {
        let folder = Folder::new("invented-folder");
        let app =
            "Example Outer.app/Contents/Helpers/Example Inner.app/Contents/MacOS/Example Tool";
        let tool = folder.program("share/example-tool/versions/1.2.3");
        let app = Child::start(&folder.program(app), "");
        let other = Child::start(&folder.program("invented-client/versions/2.0"), "");
        let mut names = Names::new();
        assert!(name_of(&mut names, &app) == "Example Outer");
        assert!(name_of(&mut names, &other) == "2.0");

        // A tool that deletes its old file keeps its name, but only if the agent has seen it before.
        let child = Child::start(&tool, "");
        assert!(name_of(&mut names, &child) == "example-tool");
        fs::remove_file(&tool).unwrap();
        assert!(name_of(&mut names, &child) == "example-tool");
        assert!(name_of(&mut Names::new(), &child) == "1.2.3");

        // The folders and the arguments have a word that is in no name.
        let all = all(&mut names);
        assert!(all.iter().any(|one| one.number == app.number()));
        let mut all = all.iter().filter_map(|one| one.name.as_deref());
        assert!(!all.any(|name| name.contains("invented")));
    }

    #[test]
    fn a_process_that_becomes_another_program_gets_its_name() {
        let folder = Folder::new("exec");
        let program = folder.program("example-tool");
        let script =
            "echo used 0; read line; exec \"$0\" --exact programs::tests::child --nocapture";
        let mut shell = Command::new("/bin/sh");
        shell.arg("-c").arg(script).arg(&program).env(TASK, "");
        let mut child = Child::with(&mut shell);

        let mut names = Names::new();
        let shell = only(&mut names, [&child]).remove(0);
        let input = child.process.stdin.as_mut().unwrap();
        input.write_all(b"\n").unwrap();
        child.wait_for_its_work();
        let tool = only(&mut names, [&child]).remove(0);
        assert!(tool.start == shell.start);
        assert!(shell.name.unwrap().ends_with("sh") && tool.name.unwrap() == "example-tool");
    }

    /// The kernel gives the CPU time in ticks here, and in microseconds to the child itself.
    #[test]
    fn a_busy_thread_has_the_cpu_usage_that_it_measures_itself() {
        let folder = Folder::new("busy");
        let program = folder.program("example-tool");
        let mut names = Names::new();
        let first = all(&mut names);
        let child = Child::start(&program, "busy");
        let last = only(&mut names, [&child]);
        let used = last[0].cpu_time;
        // After its last word it only waits.
        assert!((child.used..child.used + Duration::from_millis(15)).contains(&used));

        // All of its time counts, because it is newer than the first pass.
        let programs = list(first, last);
        assert_eq!(programs.len(), 1);
        let expected = 100.0 * used.as_secs_f64() / f64::from(logical_cpus().unwrap());
        assert!((programs[0].cpu_percent - expected).abs() <= 0.01);
    }

    #[test]
    fn processes_with_one_name_are_one_program_with_all_their_memory() {
        let folder = Folder::new("memory");
        let program = folder.program("example-tool");
        // It has only holes, so it takes no room on the disk.
        let model = fs::File::create(program.with_extension("model")).unwrap();
        model.set_len(BLOCK_BYTES).unwrap();
        let children = ["", "fill", "map"].map(|task| Child::start(&program, task));
        let mut names = Names::new();
        let mut now = || only(&mut names, children.each_ref());
        let (first, last) = (now(), now());
        let [small, large, mapped] = [0, 1, 2].map(|child| last[child].memory_bytes);
        let tenth = BLOCK_BYTES / 10;
        assert!((small + BLOCK_BYTES - tenth..small + BLOCK_BYTES + tenth).contains(&large));
        // A mapped file fills the RAM, but it does not count.
        assert!(mapped < small + tenth);
        let programs = list(first, last);
        assert_eq!(programs.len(), 1);
        assert!(programs[0].name == "example-tool");
        assert!(programs[0].memory_bytes == small + large + mapped);
    }

    /// The system keeps it until its parent asks for its exit code.
    #[test]
    fn a_process_that_has_ended_is_left_out() {
        let folder = Folder::new("ended");
        let mut child = Child::start(&folder.program("example-tool"), "");
        let mut names = Names::new();
        assert_eq!(only(&mut names, [&child]).len(), 1);
        assert_eq!(names.len(), 2);
        child.end();
        let number = child.number() as libc::pid_t;
        assert!(usage(number).is_ok());
        assert_eq!(only(&mut names, [&child]).len(), 0);
        assert_eq!(names.len(), 1);
        // Its parent asks, and then the number belongs to nobody.
        child.process.wait().unwrap();
        assert!(usage(number).err() == Some(libc::ESRCH));
        assert_eq!(only(&mut names, [&child]).len(), 0);
    }

    #[test]
    fn a_pass_knows_how_long_it_took_and_the_number_of_processors() {
        // SAFETY: This call only reads a number of the system.
        let online = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) };
        let start = Instant::now();
        loop {
            let begin = Instant::now();
            let pass = read(&mut Names::new());
            let around = begin.elapsed();
            if let Some(pass) = pass {
                assert!(i64::from(pass.logical_cpus) == online);
                assert!(pass.took <= around);
                // Almost all of the time is in it, if no other program came in between.
                if pass.took * 2 > around {
                    return;
                }
            }
            assert!(start.elapsed() < Duration::from_secs(10));
        }
    }

    #[test]
    fn a_pass_with_a_hole_has_failed() {
        let own = std::process::id() as libc::pid_t;
        let read = |numbers: &[libc::pid_t]| processes(numbers.into(), &mut Names::new());
        assert!(read(&[own]).unwrap().len() == 1);
        assert!(read(&[]).is_none());
        let child = Child::start(&std::env::current_exe().unwrap(), "");
        let other = child.number() as libc::pid_t;
        assert!(read(&[own, other]).unwrap().len() == 2);
        // Without the own process others can be missing too.
        assert!(read(&[other]).is_none());
        // This one belongs to root, and only root can read it.
        if user() != 0 {
            assert!(usage(1).err() == Some(libc::EPERM));
            assert!(read(&[own, 1]).is_none());
        }
    }

    #[test]
    fn a_list_that_nobody_wants_leaves_no_name_behind() {
        let mut programs = AccountPrograms::default();
        assert!(!all(&mut programs.names).is_empty() && !programs.names.is_empty());
        programs.sample(at(1_000), false);
        assert!(programs.names.is_empty());
    }
}
