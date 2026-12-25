//! What a terminal shows of the hub on this computer. It has the numbers and the words of the page.

mod ask;
mod line;
mod shown;
mod words;

use crate::background::HUB;
use crate::background::files::Files;

/// What `status --line` prints. A hub that does not run is an answer too.
pub fn status_line() -> Result<String, String> {
    // The other commands start a program for this question. This one can run every few seconds.
    // SAFETY: geteuid has no arguments and always succeeds.
    #[cfg(target_os = "macos")]
    if unsafe { libc::geteuid() } == 0 {
        return Err("Run this command without sudo.".into());
    }
    let files = Files::of_user(HUB)?;
    Ok(line::line(ask::Hub::new(&files).devices()))
}
