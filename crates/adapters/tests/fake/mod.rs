//! An invented server on this computer, for the tests of the connection and of the whole program. Its thread and
//! its port end with it, also after a failure.

use std::io::{self, ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// What it does with a request. Then it closes the connection.
pub enum Answer {
    Bytes(Vec<u8>),
    /// One byte now and then.
    Slowly(Vec<u8>),
    /// Nothing, until the other side closes the connection.
    Silence,
}

pub fn answer(status: u16, body: &str) -> Answer {
    let length = body.len();
    let head = format!("HTTP/1.1 {status} Invented\r\nContent-Length: {length}\r\n\r\n");
    Answer::Bytes((head + body).into())
}

pub struct FakeServer {
    pub place: SocketAddr,
    requests: Arc<Mutex<Vec<String>>>,
    is_over: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl FakeServer {
    /// On a free port of this address. `reply` gets the whole request.
    pub fn start(address: &str, reply: impl Fn(&str) -> Answer + Send + 'static) -> Self {
        Self::at(&format!("{address}:0"), reply).unwrap()
    }

    /// At this place, if nobody else has it.
    pub fn at(place: &str, reply: impl Fn(&str) -> Answer + Send + 'static) -> io::Result<Self> {
        let listener = TcpListener::bind(place)?;
        let place = listener.local_addr()?;
        let requests = Arc::<Mutex<Vec<_>>>::default();
        let is_over = Arc::<AtomicBool>::default();
        let (got, over) = (requests.clone(), is_over.clone());
        let thread = thread::spawn(move || {
            for stream in listener.incoming() {
                if over.load(SeqCst) {
                    return;
                }
                // The other side can go away at any time.
                let Ok(mut stream) = stream else { continue };
                // Without this, the end of the test could wait here for good.
                let _ = stream.set_read_timeout(Some(Duration::from_millis(20)));
                // An answer before the end of the request could get lost on Windows.
                let request = read_request(&mut stream, &over);
                got.lock().unwrap().push(request.clone());
                match reply(&request) {
                    Answer::Bytes(bytes) => drop(stream.write_all(&bytes)),
                    Answer::Slowly(bytes) => {
                        for byte in bytes {
                            if over.load(SeqCst) || stream.write_all(&[byte]).is_err() {
                                break;
                            }
                            thread::sleep(Duration::from_millis(5));
                        }
                    }
                    Answer::Silence => while next(&mut stream, &over).is_some() {},
                }
            }
        });
        Ok(Self {
            place,
            requests,
            is_over,
            thread: Some(thread),
        })
    }

    /// One text for each connection so far.
    pub fn requests(&self) -> Vec<String> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for FakeServer {
    fn drop(&mut self) {
        self.is_over.store(true, SeqCst);
        // The thread waits for a connection.
        let _ = TcpStream::connect(self.place);
        let _ = self.thread.take().unwrap().join();
    }
}

fn read_request(stream: &mut TcpStream, over: &AtomicBool) -> String {
    let mut request = Vec::new();
    while !request.ends_with(b"\r\n\r\n")
        && let Some(byte) = next(stream, over)
    {
        request.push(byte);
    }
    String::from_utf8(request).unwrap()
}

/// The next byte. None if the other side has closed the connection, or if the test is over.
fn next(stream: &mut TcpStream, over: &AtomicBool) -> Option<u8> {
    let mut byte = [0];
    while !over.load(SeqCst) {
        match stream.read(&mut byte) {
            Ok(count) => return (count == 1).then_some(byte[0]),
            // The systems have different words for a time limit.
            Err(error) if [ErrorKind::TimedOut, ErrorKind::WouldBlock].contains(&error.kind()) => {}
            Err(_) => return None,
        }
    }
    None
}
