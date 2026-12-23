//! One connection. It does not wait for its caller for good.

use hyper::rt::{Read, ReadBufCursor, Write};
use hyper_util::rt::TokioIo;
use std::io::{self, IoSlice};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::task::AbortHandle;
use tokio::time::{Sleep, sleep};

/// What the rest of the hub sees of a connection.
#[derive(Default)]
pub struct Line {
    /// Whether a part of an answer still waits here, because the system does not take more.
    is_full: AtomicBool,
    task: OnceLock<AbortHandle>,
}

impl Line {
    pub fn is_full(&self) -> bool {
        self.is_full.load(Ordering::Relaxed)
    }

    pub fn set_full(&self, is_full: bool) {
        self.is_full.store(is_full, Ordering::Relaxed);
    }

    /// This task does all the work of the connection.
    pub fn set_task(&self, task: AbortHandle) {
        let _ = self.task.set(task);
    }

    /// Whether the connection still has its place.
    pub fn is_open(&self) -> bool {
        self.task.get().is_none_or(|task| !task.is_finished())
    }

    /// Ends the connection at once. What waits here is lost.
    pub fn cut(&self) {
        if let Some(task) = self.task.get() {
            task.abort();
        }
    }
}

/// The side of the network. If the caller takes nothing for as long as `patience`, writing fails, and
/// that ends the connection. It is the system that says so. It holds some hundred KB for a caller that
/// has fallen behind, and takes more only after the caller has read a good part of them. So this also
/// ends the connection of a caller that reads slowly.
pub struct Connection {
    stream: TokioIo<TcpStream>,
    line: Arc<Line>,
    patience: Duration,
    /// Runs while the caller takes nothing.
    limit: Option<Pin<Box<Sleep>>>,
}

impl Connection {
    pub fn new(stream: TcpStream, line: Arc<Line>, patience: Duration) -> Self {
        Self {
            stream: TokioIo::new(stream),
            line,
            patience,
            limit: None,
        }
    }

    fn watch(
        &mut self,
        context: &mut Context,
        written: Poll<io::Result<usize>>,
    ) -> Poll<io::Result<usize>> {
        let is_full = written.is_pending();
        self.line.set_full(is_full);
        if !is_full {
            self.limit = None;
            return written;
        }
        let start = || Box::pin(sleep(self.patience));
        let limit = self.limit.get_or_insert_with(start).as_mut();
        limit
            .poll(context)
            .map(|()| Err(io::ErrorKind::TimedOut.into()))
    }
}

impl Read for Connection {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context,
        buffer: ReadBufCursor,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(context, buffer)
    }
}

impl Write for Connection {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut Context,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        let written = Pin::new(&mut self.stream).poll_write(context, bytes);
        self.watch(context, written)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        context: &mut Context,
        pieces: &[IoSlice],
    ) -> Poll<io::Result<usize>> {
        let written = Pin::new(&mut self.stream).poll_write_vectored(context, pieces);
        self.watch(context, written)
    }

    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, context: &mut Context) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(context)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, context: &mut Context) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(context)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::poll_fn;
    use tokio::net::TcpListener;

    #[test]
    fn a_caller_that_takes_something_gets_the_whole_time_again() {
        let mut runtime = tokio::runtime::Builder::new_current_thread();
        let runtime = runtime.enable_all().build().unwrap();
        runtime.block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let stream = TcpStream::connect(listener.local_addr().unwrap());
            let line = Arc::new(Line::default());
            let hour = Duration::from_secs(3_600);
            let mut connection = Connection::new(stream.await.unwrap(), line.clone(), hour);
            let mut after = async |written: fn() -> Poll<io::Result<usize>>| {
                let is_done =
                    poll_fn(|context| Poll::Ready(connection.watch(context, written()).is_ready()));
                let is_done = is_done.await;
                let limit = connection.limit.as_ref().map(|limit| limit.deadline());
                (is_done, line.is_full(), limit)
            };
            let (is_done, is_full, first) = after(|| Poll::Pending).await;
            assert!(!is_done && is_full && first.is_some());
            // Asking again changes nothing.
            assert_eq!(after(|| Poll::Pending).await, (false, true, first));
            assert_eq!(after(|| Poll::Ready(Ok(1))).await, (true, false, None));
            let (_, _, second) = after(|| Poll::Pending).await;
            assert!(second >= first);
        });
    }
}
