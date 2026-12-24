//! The processes of all accounts, from the only call that has them without administrator rights. Microsoft
//! marks some of its fields as reserved and says that it can change with a new version of Windows. So at every
//! pass the process of the agent must be in the list as documented calls describe it.
//!
//! Windows gives only the name of a file, without its path. No error here says anything about a process.

use std::ops::RangeInclusive;
use std::time::Duration;
use t3th3r_proto::v2::Process;

/// The size of SYSTEM_PROCESS_INFORMATION on 64-bit Windows.
const PROCESS_BYTES: usize = 256;
/// The size of SYSTEM_THREAD_INFORMATION. One for each thread follows the process.
const THREAD_BYTES: usize = 80;

// Where its fields begin. The Windows CI SDK check verifies those that Microsoft describes.
const DISTANCE: usize = 0;
const THREADS: usize = 4;
// These four are in `Reserved1`.
const PRIVATE_WORKING_SET: usize = 8;
const START: usize = 32;
const USER_TIME: usize = 40;
const KERNEL_TIME: usize = 48;
const NAME_BYTES: usize = 56;
const NAME: usize = 64;
const NUMBER: usize = 80;
const WORKING_SET: usize = 144;

/// The process of the agent, as `GetProcessTimes` describes it. All times here are in units of 100 ns.
struct Own {
    number: u32,
    start: u64,
    /// Right before and right after the list was written.
    cpu_time: RangeInclusive<u64>,
}

/// The processes in a list that Windows wrote to this address. None if the list is broken or if the process of
/// the agent does not fit.
fn processes(list: &[u8], address: usize, own: &Own) -> Option<Vec<Process>> {
    let mut processes = Vec::new();
    let mut has_own = false;
    let mut at = 0;
    loop {
        let rest = list.get(at..)?;
        let fields: &[u8; PROCESS_BYTES] = rest.first_chunk()?;
        let short = |field: usize| u16::from_le_bytes(*fields[field..].first_chunk().unwrap());
        let int = |field: usize| u32::from_le_bytes(*fields[field..].first_chunk().unwrap());
        let long = |field: usize| u64::from_le_bytes(*fields[field..].first_chunk().unwrap());

        // The last process has no distance to the next one. Nothing else says where one ends, because Windows
        // puts bytes between the threads and the name that it does not describe.
        let distance = int(DISTANCE) as usize;
        let is_last = distance == 0;
        let whole = if is_last { rest } else { rest.get(..distance)? };
        let threads = int(THREADS) as usize * THREAD_BYTES;
        if whole.len() < PROCESS_BYTES + threads || !distance.is_multiple_of(8) {
            return None;
        }
        let name_bytes = short(NAME_BYTES).into();
        let mut name = None;
        if name_bytes > 0 {
            // A pointer, but it is only compared and never followed.
            let start = usize::try_from(long(NAME))
                .ok()?
                .checked_sub(address + at)?;
            let (text, behind) = whole.get(start..)?.split_at_checked(name_bytes)?;
            // Only a few bytes can follow a name. Room for a process means that the distance hides one.
            if !(start | name_bytes).is_multiple_of(2) || behind.len() >= PROCESS_BYTES {
                return None;
            }
            name = Some(file_name(text));
        }

        let number = u32::try_from(long(NUMBER)).ok()?;
        let cpu_time = long(USER_TIME).checked_add(long(KERNEL_TIME))?;
        let memory_bytes = long(PRIVATE_WORKING_SET);
        if number == own.number {
            let fits = long(START) == own.start
                && own.cpu_time.contains(&cpu_time)
                && (1..=long(WORKING_SET)).contains(&memory_bytes);
            if !fits {
                return None;
            }
            has_own = true;
        }
        // Number 0 is the time without work. The other one holds compressed memory of all programs, and Task
        // Manager hides it too.
        if number != 0 && name.as_deref() != Some("Memory Compression") {
            processes.push(Process {
                number,
                // By the wall clock. If somebody sets it back, a new process has no CPU usage in its first list.
                start: long(START),
                name: name.map(|name| short_name(&name).into()),
                cpu_time: Duration::from_micros(cpu_time / 10),
                memory_bytes,
            });
        }
        // A wrong 0 at a process without a name cannot be seen. Only number 0 has none, and the own process
        // comes after it.
        if is_last {
            return has_own.then_some(processes);
        }
        at += distance;
    }
}

/// Windows allows names that are not valid UTF-16. Only the wrong letters are replaced.
fn file_name(text: &[u8]) -> String {
    let (units, _) = text.as_chunks();
    let letters = char::decode_utf16(units.iter().map(|unit| u16::from_le_bytes(*unit)));
    letters
        .map(|letter| letter.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

/// The name of the file without `.exe`.
fn short_name(file: &str) -> &str {
    let end = file.len().saturating_sub(4);
    match file.get(end..) {
        Some(last) if end > 0 && last.eq_ignore_ascii_case(".exe") => &file[..end],
        _ => file,
    }
}

const MAX_BYTES: usize = 8 << 20;

/// Lets Windows write the list, and gives its size in bytes. `write` gives the status and the size that the
/// list has or needs. A buffer that is too small gets larger, and it stays so for the next pass.
fn fill(buffer: &mut Vec<u64>, write: impl Fn(&mut [u64]) -> (i32, usize)) -> Option<usize> {
    // STATUS_INFO_LENGTH_MISMATCH
    const TOO_SMALL: i32 = 0xc000_0004_u32 as i32;
    // The list can grow until the next call.
    const ROOM: usize = 64 << 10;
    let mut answer = write(buffer);
    for _ in 0..3 {
        let (TOO_SMALL, needed) = answer else { break };
        if needed > MAX_BYTES - ROOM {
            return None;
        }
        *buffer = vec![0; (needed + ROOM).div_ceil(size_of::<u64>())];
        answer = write(buffer);
    }
    let (status, size) = answer;
    (status == 0 && size <= size_of_val(&buffer[..])).then_some(size)
}

#[cfg(windows)]
pub(super) use native::MachinePrograms;

#[cfg(windows)]
mod native {
    use super::{Own, fill, processes};
    use crate::library::Library;
    use crate::native::logical_cpus;
    use std::ffi::c_void;
    use std::mem::transmute;
    use std::ptr::NonNull;
    use std::time::Instant;
    use t3th3r_proto::v2::{Moment, Pass, ProgramList, Programs, Scope, Source};

    const SYSTEM_PROCESS_INFORMATION: i32 = 5;

    type QuerySystemInformation = unsafe extern "system" fn(i32, *mut c_void, u32, *mut u32) -> i32;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        // A FILETIME is a number of 64 bits with its low half first.
        fn GetProcessTimes(
            process: *mut c_void,
            start: *mut u64,
            end: *mut u64,
            kernel: *mut u64,
            user: *mut u64,
        ) -> i32;
    }

    pub(crate) struct MachinePrograms {
        list: ProgramList,
        /// The list of the last pass, as Windows wrote it. It has the names of all processes.
        buffer: Vec<u64>,
    }

    impl Default for MachinePrograms {
        fn default() -> Self {
            Self {
                list: ProgramList::new(Source::WINDOWS_PROCESS_LIST, Scope::MACHINE),
                buffer: Vec::new(),
            }
        }
    }

    impl MachinePrograms {
        pub(crate) fn sample(&mut self, now: Moment, wanted: bool) -> Programs {
            if !wanted {
                self.buffer = Vec::new();
            }
            self.list.sample(now, wanted, || read(&mut self.buffer))
        }
    }

    /// Reads all processes once. None if anything could be missing or wrong.
    fn read(buffer: &mut Vec<u64>) -> Option<Pass> {
        let begin = Instant::now();
        // Microsoft asks for this, because the call can be missing one day.
        let library = Library::from_system32("ntdll.dll")?;
        let query = library.symbol(c"NtQuerySystemInformation")?;
        // SAFETY: The type matches the documented prototype, and the library stays open until the end.
        let query = unsafe { transmute::<NonNull<c_void>, QuerySystemInformation>(query) };
        // SAFETY: This handle always means the calling process. Nobody has to close it.
        let own_times = || times(unsafe { GetCurrentProcess() });
        let (start, before) = own_times()?;
        let size = fill(buffer, |buffer| {
            let mut size = 0;
            // SAFETY: The buffer is live, writable and aligned to 8 bytes, and its size is below 4 GB. The size
            // is live too. Windows keeps neither.
            let status = unsafe {
                query(
                    SYSTEM_PROCESS_INFORMATION,
                    buffer.as_mut_ptr().cast(),
                    size_of_val(buffer) as u32,
                    &mut size,
                )
            };
            (status, size as usize)
        })?;
        let (_, after) = own_times()?;
        // SAFETY: The size is not above that of the buffer, and every byte of it had a value from the start.
        let list = unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), size) };
        let own = Own {
            number: std::process::id(),
            start,
            cpu_time: before..=after,
        };
        let processes = processes(list, list.as_ptr().addr(), &own)?;
        Some(Pass {
            processes,
            took: begin.elapsed(),
            logical_cpus: logical_cpus()?,
        })
    }

    /// The start of a process and its CPU time until now, in units of 100 ns.
    fn times(process: *mut c_void) -> Option<(u64, u64)> {
        let (mut start, mut end, mut kernel, mut user) = (0, 0, 0, 0);
        // SAFETY: The caller has an open handle, and the four outputs are live.
        let read =
            unsafe { GetProcessTimes(process, &mut start, &mut end, &mut kernel, &mut user) };
        (read != 0).then_some((start, kernel + user))
    }

    /// They need a real Windows and start programs, so only the Windows CI runs them, one by one.
    #[cfg(test)]
    mod tests {
        use super::*;
        use std::ffi::OsString;
        use std::fs;
        use std::hint::black_box;
        use std::io::{BufRead, BufReader, Read};
        use std::os::windows::ffi::OsStringExt;
        use std::os::windows::io::AsRawHandle;
        use std::path::{Path, PathBuf};
        use std::process::{Command, Stdio};
        use std::time::Duration;
        use t3th3r_proto::v2::{Clocks, Process};

        const CHILD: &str = "programs::native::tests::child";
        const TASK: &str = "T3TH3R_TEST_CHILD";
        const BLOCK_BYTES: u64 = 200 << 20;

        /// PROCESS_MEMORY_COUNTERS_EX2
        #[repr(C)]
        #[derive(Default)]
        struct MemoryCounters {
            size: u32,
            page_faults: u32,
            others: [usize; 9],
            private_working_set: usize,
            shared_commit: u64,
        }

        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn K32GetProcessMemoryInfo(
                process: *mut c_void,
                counters: *mut MemoryCounters,
                size: u32,
            ) -> i32;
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

        /// No test by itself. The other tests start this program again with only this one and a task. It stays
        /// until its input ends.
        #[test]
        fn child() {
            let Ok(task) = std::env::var(TASK) else {
                return;
            };
            let mut block = Vec::new();
            // SAFETY: This handle always means the calling process.
            let used = || times(unsafe { GetCurrentProcess() }).unwrap().1;
            match task.as_str() {
                "busy" => {
                    // 300 ms.
                    while used() < 3_000_000 {
                        black_box((0..100_000_u64).fold(0, |sum, number| sum ^ black_box(number)));
                    }
                }
                "fill" => block.resize(BLOCK_BYTES as usize, 1_u8),
                _ => {}
            }
            println!("\nready");
            let _ = std::io::stdin().read(&mut [0]);
            black_box(&block);
        }

        /// It ends with the test, also after a failure.
        struct Child(std::process::Child);

        impl Child {
            fn start(program: &Path, task: &str) -> Self {
                let mut command = Command::new(program);
                command.args(["--exact", CHILD, "--nocapture", "invented-argument"]);
                let mut child = Self::spawn(command.env(TASK, task).stdout(Stdio::piped()));
                // The output ends if the child does, so this cannot wait for good.
                let out = BufReader::new(child.0.stdout.as_mut().unwrap());
                assert!(out.lines().any(|line| line.unwrap() == "ready"));
                child
            }

            /// It waits for the end of its input, so it stays.
            fn spawn(command: &mut Command) -> Self {
                Self(command.stdin(Stdio::piped()).spawn().unwrap())
            }

            fn handle(&self) -> *mut c_void {
                self.0.as_raw_handle()
            }

            /// What Microsoft describes as `PrivateWorkingSetSize`. An older Windows does not know it.
            fn private_working_set(&self) -> Option<u64> {
                let mut counters = MemoryCounters {
                    size: size_of::<MemoryCounters>() as u32,
                    ..MemoryCounters::default()
                };
                let size = counters.size;
                // SAFETY: The handle is open, and the structure is writable for the size given.
                let read = unsafe { K32GetProcessMemoryInfo(self.handle(), &mut counters, size) };
                assert!(read != 0);
                Some(counters.private_working_set as u64).filter(|bytes| *bytes > 0)
            }
        }

        impl Drop for Child {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }

        fn all() -> Vec<Process> {
            read(&mut Vec::new()).unwrap().processes
        }

        /// Only these children.
        fn only<const N: usize>(children: [&Child; N]) -> [Process; N] {
            let mut all = all();
            children.map(|child| {
                let number = child.0.id();
                let place = all.iter().position(|one| one.number == number);
                all.swap_remove(place.unwrap())
            })
        }

        /// The programs by CPU usage in a window of 1 s, by the clock of the test.
        fn list(first: Vec<Process>, last: Vec<Process>) -> Vec<(String, f64, u64)> {
            let at = |ms| Moment {
                unix_ms: 1_700_000_000_000 + ms,
                clocks: Clocks {
                    boot_ms: ms,
                    awake_ms: ms,
                },
            };
            let pass = |processes| {
                Some(Pass {
                    processes,
                    took: Duration::ZERO,
                    logical_cpus: logical_cpus().unwrap(),
                })
            };
            let mut list = ProgramList::new(Source::WINDOWS_PROCESS_LIST, Scope::MACHINE);
            list.sample(at(0), true, || pass(first));
            match list.sample(at(1_000), true, || pass(last)) {
                Programs::Measured { by_cpu, .. } => by_cpu
                    .into_iter()
                    .map(|one| (one.name, one.cpu_percent, one.memory_bytes))
                    .collect(),
                Programs::Unavailable { reason, .. } => panic!("{reason}"),
            }
        }

        /// Each pass compares the own process with the documented calls. If one of them does not fit, there is
        /// no pass.
        #[test]
        #[ignore = "starts programs"]
        fn every_pass_is_good_while_programs_start_and_end() {
            let program = std::env::current_exe().unwrap();
            let starts = {
                let program = program.clone();
                std::thread::spawn(move || {
                    for _ in 0..50 {
                        // Without a task it ends at once.
                        let child = Command::new(&program).args(["--exact", CHILD]).output();
                        assert!(child.unwrap().status.success());
                    }
                })
            };
            let (mut buffer, mut passes) = (Vec::new(), 0);
            while !starts.is_finished() {
                assert!(read(&mut buffer).is_some(), "after {passes} good passes");
                passes += 1;
            }
            starts.join().unwrap();
            assert!(passes > 50, "{passes}");

            // A process that has ended is no longer in the list, also if somebody still has its handle.
            let mut child = Child::start(&program, "");
            let number = child.0.id();
            assert!(all().iter().any(|one| one.number == number));
            child.0.kill().unwrap();
            child.0.wait().unwrap();
            assert!(all().iter().all(|one| one.number != number));
        }

        #[test]
        #[ignore = "starts programs"]
        fn a_process_has_the_name_of_its_file_and_never_that_of_a_folder() {
            let folder = Folder::new("invented-folder");
            let named = folder.program("invented-client/Example f\u{fc}r A.b.EXE");
            let named = Child::start(&named, "");
            // Windows takes half of a letter in the name of a file, but a test program does not start with it.
            let half: Vec<u16> = "Half ".encode_utf16().chain([0xd83d]).collect();
            let mut half = OsString::from_wide(&half);
            half.push(" letter.exe");
            let half = folder.0.join(half);
            let windows = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
            fs::copy(windows.join("System32/sort.exe"), &half).unwrap();
            let half = Child::spawn(Command::new(half).stdout(Stdio::null()));
            let names = only([&named, &half]).map(|one| one.name.unwrap());
            assert!(names[0] == "Example f\u{fc}r A.b");
            assert!(names[1] == "Half \u{fffd} letter");

            // The folders and the arguments have a word that is in no name.
            let all = all();
            let has = |name: &str| all.iter().any(|one| one.name.as_deref() == Some(name));
            assert!(has("System") && !has("Memory Compression"));
            assert!(all.iter().all(|one| one.number > 0));
            let mut names = all.iter().filter_map(|one| one.name.as_deref());
            let private = |name: &str| name.contains("invented") || name.contains(['\\', '/']);
            assert!(!names.clone().any(private));
            // Other accounts are in it too.
            let service = names.position(|name| name == "svchost");
            assert!(service.is_some());
            let sizes = all
                .iter()
                .filter(|one| one.name.as_deref() == Some("svchost"));
            assert!(sizes.map(|one| one.memory_bytes).sum::<u64>() > 0);
        }

        #[test]
        #[ignore = "starts programs"]
        fn a_busy_thread_has_the_cpu_usage_that_another_call_measures() {
            let folder = Folder::new("busy");
            let program = folder.program("example-tool.exe");
            let first = all();
            let child = Child::start(&program, "busy");
            let (start, before) = times(child.handle()).unwrap();
            let last = only([&child]);
            let (_, after) = times(child.handle()).unwrap();
            assert!(last[0].start == start && before >= 3_000_000);
            let used = last[0].cpu_time;
            let [before, after] = [before, after].map(|time| Duration::from_micros(time / 10));
            assert!((before..=after).contains(&used));

            // All of its time counts, because it is newer than the first pass.
            let programs = list(first, last.into());
            assert!(programs.len() == 1 && programs[0].0 == "example-tool");
            let expected = 100.0 * used.as_secs_f64() / f64::from(logical_cpus().unwrap());
            assert!((programs[0].1 - expected).abs() <= 0.01);
        }

        #[test]
        #[ignore = "starts programs"]
        fn processes_with_one_name_are_one_program_with_all_their_memory() {
            let folder = Folder::new("memory");
            let programs = ["a/example-tool.exe", "b/Example-Tool.EXE"];
            let [small, large] = programs.map(|path| folder.program(path));
            let children = [Child::start(&small, ""), Child::start(&large, "fill")];
            let now = || only(children.each_ref());
            let documented = || children.each_ref().map(Child::private_working_set);
            let (first, before, last, after) = (now(), documented(), now(), documented());
            let bytes = last.each_ref().map(|one| one.memory_bytes);
            for ((bytes, before), after) in bytes.into_iter().zip(before).zip(after) {
                let Some((before, after)) = before.zip(after) else {
                    // Windows Server 2022.
                    let version = crate::device::facts().os_version.unwrap().value;
                    let build: u32 = version.rsplit('.').next().unwrap().parse().unwrap();
                    assert!(build < 26_100);
                    println!("Windows build {build} has no PrivateWorkingSetSize");
                    continue;
                };
                assert!((before.min(after)..=before.max(after)).contains(&bytes));
            }
            let [small, large] = bytes;
            let tenth = BLOCK_BYTES / 10;
            assert!((small + BLOCK_BYTES - tenth..small + BLOCK_BYTES + tenth).contains(&large));

            let programs = list(first.into(), last.into());
            assert!(programs.len() == 1 && programs[0].0 == "Example-Tool");
            assert_eq!(programs[0].2, small + large);
        }

        /// Only against gross errors. What a pass costs on a PC is another question.
        #[test]
        #[ignore = "measures time"]
        fn a_pass_takes_less_than_10_ms() {
            let mut buffer = Vec::new();
            let mut passes = [(); 200].map(|()| {
                let around = Instant::now();
                let pass = read(&mut buffer).unwrap();
                assert!(pass.took <= around.elapsed());
                (pass.took, pass.processes.len())
            });
            passes.sort();
            let (median, processes) = passes[100];
            let each = median.as_secs_f64() * 1e6 / processes as f64;
            println!("a pass takes {median:?} for {processes} processes, {each:.2} us for each");
            assert!(median <= Duration::from_millis(10));
        }

        #[test]
        #[ignore = "looks at all processes"]
        fn a_list_that_nobody_wants_leaves_no_name_behind() {
            let now = Moment {
                unix_ms: 1_700_000_000_000,
                clocks: Clocks {
                    boot_ms: 1_000,
                    awake_ms: 1_000,
                },
            };
            let mut programs = MachinePrograms::default();
            programs.sample(now, true);
            assert!(!programs.buffer.is_empty());
            programs.sample(now, false);
            assert_eq!(programs.buffer.capacity(), 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::time::Duration;

    /// Where Windows wrote the invented lists. Nothing is ever read there.
    const ADDRESS: usize = 0x1_7000_0040;

    /// One process of an invented list. Its times are in units of 100 ns.
    #[derive(Clone)]
    struct Line {
        number: u64,
        name: Vec<u16>,
        threads: usize,
        start: u64,
        user: u64,
        kernel: u64,
        private: u64,
        working_set: u64,
    }

    fn line(number: u64, name: &str) -> Line {
        Line {
            number,
            name: name.encode_utf16().collect(),
            threads: 2,
            start: 5_000 + number,
            user: 300,
            kernel: 200,
            private: 4_096,
            working_set: 8_192,
        }
    }

    const OWN: u64 = 4_240;

    fn own() -> Own {
        Own {
            number: OWN as u32,
            start: 5_000 + OWN,
            cpu_time: 500..=510,
        }
    }

    fn put(list: &mut [u8], at: usize, bytes: &[u8]) {
        list[at..at + bytes.len()].copy_from_slice(bytes);
    }

    /// A list as Windows writes it, and where each process begins in it. The places are numbers here, so that
    /// a wrong constant cannot be right in both.
    fn list(lines: &[Line]) -> (Vec<u8>, Vec<usize>) {
        let (mut list, mut places) = (Vec::new(), Vec::new());
        for (index, line) in lines.iter().enumerate() {
            let at = list.len();
            // Windows puts bytes between the threads and the name that nobody describes.
            let name_at = at + 256 + line.threads * 80 + 368;
            let name: Vec<u8> = line
                .name
                .iter()
                .flat_map(|unit| unit.to_le_bytes())
                .collect();
            // A zero ends the name, but its length does not count it.
            let zero = if name.is_empty() { 0 } else { 2 };
            let is_last = index + 1 == lines.len();
            let end = name_at + name.len() + zero;
            let end = if is_last {
                end
            } else {
                end.next_multiple_of(8)
            };
            // What Windows leaves as it was.
            list.resize(end, 0xa5);
            let distance = if is_last { 0 } else { (end - at) as u32 };
            put(&mut list, at, &distance.to_le_bytes());
            put(&mut list, at + 4, &(line.threads as u32).to_le_bytes());
            put(&mut list, at + 56, &(name.len() as u16).to_le_bytes());
            let pointer = if name.is_empty() {
                0
            } else {
                ADDRESS + name_at
            };
            for (place, value) in [
                (8, line.private),
                (32, line.start),
                (40, line.user),
                (48, line.kernel),
                (64, pointer as u64),
                (80, line.number),
                (144, line.working_set),
            ] {
                put(&mut list, at + place, &value.to_le_bytes());
            }
            put(&mut list, name_at, &name);
            places.push(at);
        }
        (list, places)
    }

    fn example() -> Vec<Line> {
        vec![
            line(0, ""),
            line(4, "System"),
            line(88, "example-service.exe"),
            line(OWN, "example-own.exe"),
            line(5_000, "example-last.exe"),
        ]
    }

    fn read(lines: &[Line]) -> Option<Vec<Process>> {
        processes(&list(lines).0, ADDRESS, &own())
    }

    #[test]
    fn a_list_has_the_processes_of_all_accounts() {
        let mut lines = example();
        lines[1].threads = 100;
        lines[2] = Line {
            threads: 0,
            start: u64::MAX,
            user: 12_345_678,
            kernel: 1,
            private: 200 << 20,
            working_set: 300 << 20,
            ..lines[2].clone()
        };
        let read = read(&lines).unwrap();
        let names: Vec<_> = read.iter().map(|one| one.name.as_deref()).collect();
        let expected = ["System", "example-service", "example-own", "example-last"];
        assert!(names == expected.map(Some));
        assert!(
            read.iter()
                .map(|one| one.number)
                .eq([4, 88, OWN as u32, 5_000])
        );
        let service = &read[1];
        assert_eq!(service.start, u64::MAX);
        assert_eq!(service.cpu_time, Duration::from_micros(1_234_567));
        assert_eq!(service.memory_bytes, 200 << 20);
        assert_eq!(read[0].cpu_time, Duration::from_micros(50));
    }

    #[test]
    fn a_process_is_left_out_only_if_it_is_no_program() {
        let mut lines = example();
        lines.insert(1, line(92, "Memory Compression"));
        lines.insert(2, line(96, "Memory Compression.exe"));
        lines.insert(3, line(100, "memory compression"));
        lines.insert(4, line(104, "Registry"));
        // The last name in the list is missing. This is no reason to doubt the list.
        lines.push(line(6_000, ""));
        let read = read(&lines).unwrap();
        let read: Vec<_> = read.iter().map(|one| one.number).collect();
        assert_eq!(read, [96, 100, 104, 4, 88, OWN as u32, 5_000, 6_000]);
    }

    #[test]
    fn a_name_that_is_not_valid_costs_only_its_wrong_letters() {
        let mut lines = example();
        // Half of a letter, in the middle and at the end.
        lines[1].name.insert(3, 0xd83d);
        lines[2].name.push(0xd83d);
        lines[3] = line(OWN, "Beispiel f\u{fc}r \u{1f680}.EXE");
        lines[4].name.clear();
        let read = read(&lines).unwrap();
        let names: Vec<_> = read.iter().map(|one| one.name.as_deref()).collect();
        assert!(names[0] == Some("Sys\u{fffd}tem"));
        assert!(names[1] == Some("example-service.exe\u{fffd}"));
        assert!(names[2] == Some("Beispiel f\u{fc}r \u{1f680}"));
        assert!(names[3].is_none());
    }

    #[test]
    fn a_name_loses_only_its_last_exe() {
        for (file, name) in [
            ("example.exe", "example"),
            ("EXAMPLE.EXE", "EXAMPLE"),
            ("example.tool.v2.Exe", "example.tool.v2"),
            ("example.exe.exe", "example.exe"),
            ("example.exe123", "example.exe123"),
            ("example.com", "example.com"),
            ("exe", "exe"),
            // Otherwise the program would have no name and would be missing.
            (".exe", ".exe"),
            ("", ""),
            // The last four bytes begin inside of a letter.
            ("\u{fc}exe", "\u{fc}exe"),
            ("\u{1f680}.exe", "\u{1f680}"),
        ] {
            assert_eq!(short_name(file), name);
        }
    }

    #[test]
    fn a_list_that_was_cut_anywhere_is_broken() {
        for last in ["example-last.exe", ""] {
            let mut lines = example();
            lines[4] = line(5_000, last);
            let (list, places) = list(&lines);
            assert!(processes(&list, ADDRESS, &own()).is_some());
            // The zero behind the last name is no part of it. Without a name only the threads count.
            let end = match last {
                "" => places[4] + 256 + 2 * 80,
                _ => list.len() - 2,
            };
            for size in 0..end {
                assert!(
                    processes(&list[..size], ADDRESS, &own()).is_none(),
                    "{size}"
                );
            }
        }
    }

    #[test]
    fn a_name_can_have_a_few_bytes_behind_it_but_not_a_whole_process() {
        let (good, _) = list(&example());
        let is_good_with = |behind: usize| {
            let mut list = good.clone();
            // The zero behind the last name is there already.
            list.resize(good.len() - 2 + behind, 0);
            processes(&list, ADDRESS, &own()).is_some()
        };
        assert!(is_good_with(0) && is_good_with(255));
        assert!(!is_good_with(256));
    }

    #[test]
    fn a_wrong_distance_name_or_number_breaks_the_list() {
        let (good, places) = list(&example());
        let (second, last) = (places[1], places[4]);
        let name = (ADDRESS + second + 256 + 2 * 80 + 368) as u64;
        let end = (ADDRESS + good.len()) as u64;
        let distance = (places[2] - second) as u32;
        let long = u64::to_le_bytes;
        let int = u32::to_le_bytes;
        let short = u16::to_le_bytes;
        let broken: &[(&str, usize, &[u8])] = &[
            ("a 0 too early", places[3], &int(0)),
            (
                "over the next one",
                second,
                &int((places[3] - second) as u32),
            ),
            ("backwards", second, &int(0_u32.wrapping_sub(256))),
            ("into itself", second, &int(248)),
            ("into its threads", second, &int(256 + 80)),
            ("not aligned", second, &int(distance + 4)),
            (
                "a little too far",
                second,
                &int((last - second) as u32 + 800),
            ),
            (
                "too far",
                second,
                &int((good.len() - second) as u32 / 8 * 8),
            ),
            ("much too far", second, &int(u32::MAX - 7)),
            ("too many threads", second, &int(u32::MAX)),
            ("too many threads at the end", last + 4, &int(u32::MAX)),
            (
                "a name before the list",
                second + 64,
                &long(ADDRESS as u64 - 2),
            ),
            ("a name at 0", second + 64, &long(0)),
            (
                "a name at the last address",
                second + 64,
                &long(u64::MAX - 1),
            ),
            ("a name behind the list", second + 64, &long(end)),
            ("a name over the end", last + 64, &long(end - 2)),
            ("a name that is too long", last + 56, &short(100)),
            ("an odd length", second + 56, &short(11)),
            ("a name that is not aligned", second + 64, &long(name + 1)),
            ("a number that is too large", second + 80, &long(1 << 32)),
            ("a CPU time that is too large", second + 40, &long(u64::MAX)),
        ];
        for (what, at, bytes) in broken {
            let mut list = good.clone();
            put(&mut list, *at, bytes);
            assert!(processes(&list, ADDRESS, &own()).is_none(), "{what}");
        }
        // The same places with the right values.
        let mut list = good.clone();
        put(&mut list, second, &int(distance));
        put(&mut list, second + 64, &long(name));
        assert!(list == good && processes(&list, ADDRESS, &own()).is_some());

        // The last process a few bytes later, and everything else fits.
        let is_good_with = |more: usize| {
            let mut list = good.clone();
            list.splice(last..last, vec![0; more]);
            let distance = last + more - places[3];
            put(&mut list, places[3], &int(distance as u32));
            let name = ADDRESS + last + more + 256 + 2 * 80 + 368;
            put(&mut list, last + more + 64, &long(name as u64));
            processes(&list, ADDRESS, &own()).is_some()
        };
        assert!(is_good_with(0) && is_good_with(8));
        assert!(!is_good_with(4));
    }

    #[test]
    fn the_own_process_must_fit_what_another_call_says() {
        let with = |change: fn(&mut Line)| {
            let mut lines = example();
            change(&mut lines[3]);
            read(&lines).is_some()
        };
        assert!(with(|_| {}));
        assert!(!with(|own| own.number += 4));
        assert!(!with(|own| own.start += 1));
        assert!(!with(|own| own.start -= 1));
        // 500 to 510.
        assert!(with(|own| own.user += 10));
        assert!(!with(|own| own.user += 11));
        assert!(!with(|own| own.kernel -= 1));
        assert!(!with(|own| own.private = 0));
        assert!(with(|own| own.private = own.working_set));
        assert!(!with(|own| own.private = own.working_set + 1));
        // Nobody can check the others.
        let mut lines = example();
        lines[2].private = lines[2].working_set + 1;
        assert!(read(&lines).is_some());
    }

    /// Any answer is fine, but no panic.
    #[test]
    fn no_wrong_number_stops_the_reader() {
        let (good, places) = list(&example());
        let size = good.len() as u64;
        let near = ADDRESS as u64;
        for at in places
            .iter()
            .flat_map(|at| (0..256).step_by(2).map(move |place| at + place))
        {
            for value in [
                0,
                1,
                8,
                255,
                256,
                size - 1,
                size,
                near - 1,
                near,
                near + size - 1,
                near + size,
                u64::from(u32::MAX) - 7,
                u64::from(u32::MAX),
                1 << 63,
                u64::MAX - 1,
                u64::MAX,
            ] {
                let mut list = good.clone();
                put(&mut list, at, &value.to_le_bytes());
                processes(&list, ADDRESS, &own());
            }
        }
    }

    #[test]
    fn the_buffer_grows_at_most_three_times_and_never_beyond_its_limit() {
        const TOO_SMALL: i32 = 0xc000_0004_u32 as i32;
        // An invented Windows with a list of so many bytes at each call, and the sizes that it was offered.
        let read = |buffer: &mut Vec<u64>, lists: &[usize]| {
            let asked = RefCell::new(Vec::new());
            let size = fill(buffer, |buffer| {
                let list = lists[asked.borrow().len()];
                asked.borrow_mut().push(size_of_val(buffer));
                let fits = list <= size_of_val(buffer);
                (if fits { 0 } else { TOO_SMALL }, list)
            });
            (size, asked.into_inner())
        };
        const ROOM: usize = 64 << 10;
        let mut buffer = Vec::new();
        let first = 100_000 + ROOM;
        assert_eq!(
            read(&mut buffer, &[100_000, first]),
            (Some(first), vec![0, first])
        );
        // It stays for the next pass, also if the list is shorter then.
        assert_eq!(read(&mut buffer, &[300]), (Some(300), vec![first]));
        assert_eq!(size_of_val(&buffer[..]), first);
        // Half a number at the end.
        let odd = first + 4;
        let second = odd + 4 + ROOM;
        assert_eq!(read(&mut buffer, &[odd, 1]), (Some(1), vec![first, second]));

        let mut buffer = Vec::new();
        let grows = [8, 200_000, 400_000, 600_000];
        let sizes = vec![0, 8 + ROOM, 200_000 + ROOM, 400_000 + ROOM];
        assert_eq!(read(&mut buffer, &grows), (None, sizes));
        let largest = MAX_BYTES - ROOM;
        assert_eq!(read(&mut Vec::new(), &[largest, 9]).0, Some(9));
        for size in [largest + 1, MAX_BYTES, u32::MAX as usize] {
            let mut buffer = vec![0; 7];
            assert_eq!(read(&mut buffer, &[size]), (None, vec![56]));
            assert_eq!(buffer.len(), 7);
        }

        // Another error, and more than there was room for.
        for answer in [(-1, 8), (1, 8), (0, 57), (TOO_SMALL + 1, 8)] {
            assert_eq!(fill(&mut vec![0; 7], |_| answer), None, "{answer:?}");
        }
        assert_eq!(fill(&mut vec![0; 7], |_| (0, 56)), Some(56));
    }
}
