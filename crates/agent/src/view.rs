//! What a terminal shows of the hub on this computer. It has the numbers and the words of the page.

mod ask;
mod cells;
mod line;
mod shown;
mod words;

use crate::background::HUB;
use crate::background::files::Files;
pub use line::Options;
use std::env;

/// What `status --line` prints. A hub that does not run is an answer too.
pub fn status_line(options: &Options) -> Result<String, String> {
    // The other commands start a program for this question. This one can run every few seconds.
    // SAFETY: geteuid has no arguments and always succeeds.
    #[cfg(target_os = "macos")]
    if unsafe { libc::geteuid() } == 0 {
        return Err("Run this command without sudo.".into());
    }
    let files = Files::of_user(HUB)?;
    let answer = ask::Hub::new(&files).devices();
    let columns = env::var("COLUMNS").ok();
    // See https://no-color.org.
    let has_colors = env::var_os("NO_COLOR").is_none_or(|text| text.is_empty());
    Ok(line::text(answer, options, columns.as_deref(), has_colors))
}
