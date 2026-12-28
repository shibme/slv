//! Opens the link in the browser of the user.

use std::process::{Command, Stdio};

fn is_set(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|value| !value.is_empty())
}

/// True if the user sits at another computer.
pub fn is_remote() -> bool {
    is_set("SSH_CONNECTION") || is_set("SSH_TTY")
}

fn quiet(program: &str) -> Command {
    let mut command = Command::new(program);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

/// Returns whether there is a browser. If not, somebody has to open the link by hand.
pub fn open(link: &str) -> bool {
    !is_remote() && open_here(link)
}

/// Every user can see the arguments of a program. So the link goes to the input of this one, and
/// the system passes it on to the browser.
#[cfg(target_os = "macos")]
fn open_here(link: &str) -> bool {
    use std::io::Write;
    let mut command = quiet("/usr/bin/osascript");
    let Ok(mut child) = command.stdin(Stdio::piped()).spawn() else {
        return false;
    };
    if let Some(mut input) = child.stdin.take() {
        let _ = input.write_all(format!("open location \"{link}\"\n").as_bytes());
    }
    child.wait().is_ok_and(|status| status.success())
}

#[cfg(target_os = "windows")]
fn open_here(link: &str) -> bool {
    let mut command = quiet("rundll32");
    let status = command.args(["url.dll,FileProtocolHandler", link]).status();
    status.is_ok_and(|status| status.success())
}

/// There is no way around the arguments here. But SLV only talks to programs of this user, and to
/// the first one that comes with the link.
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn open_here(link: &str) -> bool {
    use std::time::Duration;
    let is_in_windows = is_set("WSL_DISTRO_NAME");
    if !is_in_windows && !is_set("DISPLAY") && !is_set("WAYLAND_DISPLAY") {
        return false;
    }
    let candidates: &[&str] = match is_in_windows {
        true => &["wslview", "xdg-open"],
        false => &["xdg-open"],
    };
    candidates.iter().any(|name| {
        let Ok(mut child) = quiet(name).arg(link).spawn() else {
            return false;
        };
        // It can run for as long as the browser does. If something is wrong, it ends at once.
        std::thread::sleep(Duration::from_millis(400));
        match child.try_wait() {
            Ok(Some(status)) => status.success(),
            _ => true,
        }
    })
}
