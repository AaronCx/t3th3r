//! The lines of the hub's log. None of them holds a name, an address, a token or a code.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long a line that can repeat waits for the next time.
const PAUSE: Duration = Duration::from_secs(60);

pub struct Log {
    write: Box<dyn Fn(&str) + Send + Sync>,
    repeated: Mutex<BTreeMap<String, Repeated>>,
}

#[derive(Default)]
struct Repeated {
    /// What came since the line was written.
    count: u64,
    written: Option<Instant>,
}

impl Log {
    pub fn new(write: impl Fn(&str) + Send + Sync + 'static) -> Self {
        Self {
            write: Box::new(write),
            repeated: Mutex::default(),
        }
    }

    pub fn write(&self, line: &str) {
        (self.write)(line);
    }

    /// For what others can cause again and again. The first time is in the log at once, and then
    /// there is one line a minute at most. In the line, `{}` stands for the number.
    pub fn count(&self, line: &str, number: u64, now: Instant) {
        if number > 0 {
            let mut repeated = self.repeated.lock().unwrap();
            repeated.entry(line.to_string()).or_default().count += number;
            drop(repeated);
            self.write_counts(now);
        }
    }

    /// Writes what waited long enough.
    pub fn write_counts(&self, now: Instant) {
        for (line, Repeated { count, written }) in self.repeated.lock().unwrap().iter_mut() {
            if *count > 0 && written.is_none_or(|written| now - written >= PAUSE) {
                self.write(&line.replace("{}", &count.to_string()));
                (*count, *written) = (0, Some(now));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn a_line_that_repeats_comes_once_a_minute() {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let log = Log::new({
            let lines = lines.clone();
            move |line: &str| lines.lock().unwrap().push(line.to_string())
        });
        let new_lines = || std::mem::take(&mut *lines.lock().unwrap());
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        log.count("rejected buckets={}", 0, at(0));
        assert_eq!(new_lines(), [""; 0]);
        log.count("rejected buckets={}", 3, at(0));
        assert_eq!(new_lines(), ["rejected buckets=3"]);
        for second in 1..60 {
            log.count("rejected buckets={}", 2, at(second));
        }
        // Another line does not wait for this one.
        log.count("error Something.", 1, at(59));
        assert_eq!(new_lines(), ["error Something."]);
        log.write_counts(at(60));
        assert_eq!(new_lines(), ["rejected buckets=118"]);
        log.count("error Something.", 5, at(119));
        assert_eq!(new_lines(), ["error Something."]);
        // Nothing new, so there is no line.
        log.write_counts(at(500));
        assert_eq!(new_lines(), [""; 0]);
    }
}
