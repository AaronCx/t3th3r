//! The interface between the agent and its collectors, and what every collector needs to take a
//! sample each second without waiting: the window between two reads, the reading before this one,
//! and sources that stay open.

use super::{DeviceFacts, Gpu, Metrics, Platform, Programs, Reason};
use std::ops::RangeInclusive;
use std::time::{Duration, Instant};

/// What a collector reads in one sample. The agent adds the rest of the snapshot. Without any
/// source it stays empty, which is a valid answer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Collected {
    pub device: DeviceFacts,
    pub metrics: Metrics,
    pub gpus: Vec<Gpu>,
}

/// Time since the last start of the machine, with and without sleep.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clocks {
    pub boot_ms: u64,
    pub awake_ms: u64,
}

impl Clocks {
    /// Reads the awake clock first, so that it can never be above the other one.
    pub fn read(
        awake: impl FnOnce() -> Option<Duration>,
        boot: impl FnOnce() -> Option<Duration>,
    ) -> Option<Self> {
        let awake_ms = awake()?.as_millis().try_into().ok()?;
        let boot_ms = boot()?.as_millis().try_into().ok()?;
        Some(Self { boot_ms, awake_ms })
    }
}

/// The part of the agent that depends on the system.
pub trait Collector {
    const PLATFORM: Platform;

    /// None means that a clock failed. Then there is no snapshot, and never a zero.
    fn clocks(&self) -> Option<Clocks>;

    /// Opens what the rates need. `collect` does it too if this was not called.
    fn open(&mut self) {}

    /// Reads everything once, without waiting. A rate covers the time since the last call.
    fn collect(&mut self) -> Collected;

    /// The programs that use the most, for the snapshot of this moment. If nobody wants them, nothing is
    /// read and everything from before is forgotten. None if this collector cannot list programs.
    fn programs(&mut self, _now: Moment, _wanted: bool) -> Option<Programs> {
        None
    }
}

/// The time of one read, on all clocks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moment {
    pub unix_ms: u64,
    pub clocks: Clocks,
}

/// The time between two reads that is good enough for a rate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SampleWindow {
    pub(super) start_ms: u64,
    pub(super) end_ms: u64,
    length: Duration,
}

impl SampleWindow {
    /// How long a window can be. A source with a clock of its own uses the same limits.
    pub const LIMITS: RangeInclusive<Duration> =
        Duration::from_millis(500)..=Duration::from_secs(10);
    /// How far two clocks can be apart over one window.
    const TOLERANCE_MS: u64 = 100;

    /// None if the time between the reads is outside the limits, if the machine slept, or if
    /// somebody changed the wall clock.
    pub fn between(start: Moment, end: Moment) -> Option<Self> {
        let wall_ms = end.unix_ms.checked_sub(start.unix_ms)?;
        let boot_ms = end.clocks.boot_ms.checked_sub(start.clocks.boot_ms)?;
        let awake_ms = end.clocks.awake_ms.checked_sub(start.clocks.awake_ms)?;
        let length = Duration::from_millis(awake_ms);
        (start.unix_ms > 0
            && Self::LIMITS.contains(&length)
            && boot_ms.abs_diff(awake_ms) <= Self::TOLERANCE_MS
            && wall_ms.abs_diff(awake_ms) <= Self::TOLERANCE_MS)
            .then_some(Self {
                start_ms: start.unix_ms,
                end_ms: end.unix_ms,
                length,
            })
    }

    /// The time awake between the two reads.
    pub fn length(&self) -> Duration {
        self.length
    }

    /// Whether the clock of a source measured about the same time between the two reads.
    pub fn agrees(&self, elapsed: Duration) -> bool {
        self.length.abs_diff(elapsed) <= Duration::from_millis(Self::TOLERANCE_MS)
    }
}

/// The reading before this one. An error clears it, so that no rate covers a gap.
pub struct Previous<T>(Option<(T, Moment)>);

impl<T> Default for Previous<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T> Previous<T> {
    /// Calculates a rate from the last reading and this one. A good reading is the start of the
    /// next window, even if this pair gives no rate.
    pub fn rate<U>(
        &mut self,
        new: Result<(T, Moment), Reason>,
        of: impl FnOnce(&T, &T, SampleWindow) -> Result<U, Reason>,
    ) -> Result<(U, SampleWindow), Reason> {
        let first = self.0.take();
        let (last, end) = self.0.insert(new?);
        let (first, start) = first.ok_or(Reason::NO_WINDOW)?;
        let window = SampleWindow::between(start, *end).ok_or(Reason::NO_WINDOW)?;
        Ok((of(&first, last, window)?, window))
    }
}

/// Failed samples in a row before a source is opened again.
const PATIENCE: u32 = 3;
/// The time between two openings. It begins with the shortest pause and doubles up to the longest.
const SHORTEST_PAUSE: Duration = Duration::from_secs(60);
const LONGEST_PAUSE: Duration = Duration::from_secs(60 * 60);

/// A source that stays open, with the rule for opening it again. Whatever the reason, a source
/// that this machine does not have costs one attempt per hour in the end.
pub struct Held<T> {
    source: Result<T, Reason>,
    opened: Option<Instant>,
    failures: u32,
    /// From the last opening to the next one.
    pause: Duration,
}

impl<T> Default for Held<T> {
    fn default() -> Self {
        Self {
            source: Err(Reason::READ_FAILED),
            opened: None,
            failures: 0,
            pause: Duration::ZERO,
        }
    }
}

impl<T> Held<T> {
    /// The source, or why it is not open. Opens it first if it is time for that.
    pub fn get(
        &mut self,
        now: Instant,
        open: impl FnOnce() -> Result<T, Reason>,
    ) -> Result<&mut T, Reason> {
        let due = self.opened.is_none_or(|opened| {
            self.failures >= PATIENCE && now.duration_since(opened) >= self.pause
        });
        if due {
            // Close the old one first.
            self.source = Err(Reason::READ_FAILED);
            self.source = open();
            self.opened = Some(now);
            self.failures = 0;
            self.pause = (self.pause * 2).clamp(SHORTEST_PAUSE, LONGEST_PAUSE);
        }
        self.source.as_mut().map_err(|reason| reason.clone())
    }

    /// Says how the sample went. Call it once for every sample that needed the source, also if
    /// `get` gave an error.
    pub fn report(&mut self, now: Instant, failed: bool) {
        if failed {
            self.failures += 1;
            return;
        }
        self.failures = 0;
        let old = |opened| now.duration_since(opened) >= LONGEST_PAUSE;
        if self.opened.is_some_and(old) {
            // The next pause is the shortest one again.
            self.pause = Duration::ZERO;
        }
    }
}
