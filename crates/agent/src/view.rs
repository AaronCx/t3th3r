//! What a terminal shows of the hub on this computer. It has the numbers and the words of the page.

mod ask;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod card;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod cells;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod colors;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod explain;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod layout;
mod line;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod machines;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod models;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod past;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod programs;
#[cfg(all(test, target_os = "macos"))]
#[allow(dead_code)]
#[path = "../tests/terminal/pty.rs"]
mod pty;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod schemes;
#[cfg(test)]
#[allow(dead_code)]
#[path = "../tests/terminal/screen.rs"]
mod screen;
mod shown;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod table;
#[cfg(target_os = "macos")]
mod terminal;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod themes;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod totals;
#[cfg(target_os = "macos")]
pub mod watch;
pub mod words;

use crate::background::HUB;
use crate::background::files::Files;
pub use line::Options;
use std::env;

/// The other commands start a program for this question. `status` can run every few seconds.
#[cfg(target_os = "macos")]
fn refuse_root() -> Result<(), &'static str> {
    // SAFETY: geteuid has no arguments and always succeeds.
    match unsafe { libc::geteuid() } {
        0 => Err("Run this command without sudo."),
        _ => Ok(()),
    }
}

/// What `status --line` prints. A hub that does not run is an answer too.
pub fn status_line(options: &Options) -> Result<String, String> {
    #[cfg(target_os = "macos")]
    refuse_root()?;
    let files = Files::of_user(HUB)?;
    let answer = ask::Hub::new(&files).devices();
    let columns = env::var("COLUMNS").ok();
    #[cfg(target_os = "macos")]
    let terminal = terminal::size(&std::io::stdout()).map(|(columns, _)| columns);
    #[cfg(not(target_os = "macos"))]
    let terminal = None;
    // See https://no-color.org.
    let has_colors = env::var_os("NO_COLOR").is_none_or(|text| text.is_empty());
    let columns = columns.as_deref();
    Ok(line::text(answer, options, columns, terminal, has_colors))
}
