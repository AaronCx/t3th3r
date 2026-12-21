//! A vendor DLL may block or write to standard streams. Keep its calls in a
//! separate one-shot process. Only a bounded, validated result leaves here.
use std::io::Read;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use t3th3r_proto::nvidia::{Reading, Readings, Reason};

#[cfg(all(windows, target_arch = "x86_64"))]
mod process;
#[cfg(all(windows, target_arch = "x86_64"))]
pub(super) use process::{once, worker};

const MAX_REPLY: u64 = 512;

fn receive(
    input: impl Read + Send + 'static,
    limit: u64,
    started: Instant,
    budget: Duration,
) -> Result<Vec<u8>, Reason> {
    // Don't wait for unbounded data or for EOF on a pipe kept open elsewhere.
    let (send, receive) = mpsc::channel();
    std::thread::Builder::new()
        .spawn(move || {
            let mut bytes = Vec::new();
            if input.take(limit + 1).read_to_end(&mut bytes).is_ok() && bytes.len() as u64 <= limit
            {
                let _ = send.send(bytes);
            }
        })
        .map_err(|_| Reason::WorkerError)?;
    receive
        .recv_timeout(budget.saturating_sub(started.elapsed()))
        .map_err(|e| match e {
            mpsc::RecvTimeoutError::Timeout => Reason::Timeout,
            mpsc::RecvTimeoutError::Disconnected => Reason::WorkerError,
        })
}

fn decode(bytes: &[u8], start: u64, end: u64, elapsed: Duration) -> Result<Readings, Reason> {
    let readings: Readings = serde_json::from_slice(bytes).map_err(|_| Reason::WorkerError)?;
    // Require the exact worker encoding. Reject extra logs, alternate forms,
    // duplicate keys, unexpected fields and trailing whitespace.
    if !readings.consistent_scope()
        || serde_json::to_vec(&readings).map_err(|_| Reason::WorkerError)? != bytes
    {
        return Err(Reason::WorkerError);
    }
    if end < start || elapsed.as_millis().abs_diff((end - start).into()) > 100 {
        return Err(Reason::Timing);
    }
    let mut earliest = start;
    for reading in [readings.temperature, readings.power] {
        if let Reading::Measured {
            observed_at_unix_ms,
            ..
        } = reading
        {
            if !(earliest..=end).contains(&observed_at_unix_ms) {
                return Err(Reason::Timing);
            }
            earliest = observed_at_unix_ms;
        }
    }
    Ok(readings)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(t: u64, p: u64) -> Vec<u8> {
        let measured = |observed_at_unix_ms| Reading::Measured {
            raw: 42,
            observed_at_unix_ms,
        };
        serde_json::to_vec(&Readings {
            temperature: measured(t),
            power: measured(p),
        })
        .unwrap()
    }

    #[test]
    fn accept_only_consistent_canonical_reply() {
        let parse = |bytes: &[u8]| decode(bytes, 10, 20, Duration::from_millis(10));
        let valid = sample(10, 20);
        assert!(parse(&valid).is_ok());
        for bad in [
            [valid.as_slice(), b"\n"].concat(),
            [b"diagnostic".as_slice(), &valid].concat(),
            [valid.as_slice(), &valid].concat(),
            br#"{"unexpected":true}"#.to_vec(),
            serde_json::to_vec(&Readings {
                temperature: Reading::Unavailable(Reason::TrustRejected),
                power: Reading::Measured {
                    raw: 12,
                    observed_at_unix_ms: 15,
                },
            })
            .unwrap(),
        ] {
            assert_eq!(parse(&bad), Err(Reason::WorkerError));
        }
        for (t, p) in [(9, 20), (12, 11), (12, 21)] {
            assert_eq!(parse(&sample(t, p)), Err(Reason::Timing));
        }
        assert_eq!(
            decode(&valid, 10, 20, Duration::from_secs(1)),
            Err(Reason::Timing)
        );
        assert_eq!(decode(&valid, 10, 9, Duration::ZERO), Err(Reason::Timing));
    }

    #[test]
    fn pipe_read_rejects_excess_data_and_expires_without_eof() {
        let input = std::io::repeat(0);
        assert_eq!(
            receive(input, MAX_REPLY, Instant::now(), Duration::from_secs(1)),
            Err(Reason::WorkerError)
        );
        struct Open(mpsc::Receiver<()>);
        impl Read for Open {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                let _ = self.0.recv_timeout(Duration::from_secs(2));
                Ok(0)
            }
        }
        let (end, input) = mpsc::channel();
        assert_eq!(
            receive(
                Open(input),
                MAX_REPLY,
                Instant::now(),
                Duration::from_millis(10)
            ),
            Err(Reason::Timeout)
        );
        drop(end);
    }
}
