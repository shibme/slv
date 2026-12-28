//! Which program is behind a connection on this computer, and whose it is.
//!
//! Every user of a computer can connect to a port of another one, and some systems show the
//! arguments of all programs to everybody, so also the link that opens the browser. The system
//! itself knows whose a connection is.

use std::net::SocketAddr;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
pub enum Owner {
    Me,
    Somebody,
    /// Not every system says so.
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Peer {
    pub owner: Owner,
    pub process: Option<u32>,
    pub program: Option<String>,
}

impl Peer {
    pub const UNKNOWN: Self = Self {
        owner: Owner::Unknown,
        process: None,
        program: None,
    };
}

/// The other end of a connection between two ports of this computer. This can take a moment.
pub fn find(client: SocketAddr, server: SocketAddr) -> Peer {
    system::find(client, server).unwrap_or(Peer::UNKNOWN)
}

/// The name that people know a program by. The part of a browser that connects has another one.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn name_of(path: &str) -> String {
    if let Some(end) = path.find(".app/") {
        return file_name(&path[..end]).to_string();
    }
    match file_name(path) {
        "com.apple.WebKit.Networking" => "Safari (WebKit)".to_string(),
        name => name.to_string(),
    }
}

fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

#[cfg(target_os = "macos")]
mod system {
    use super::*;
    use std::process::Command;

    fn list(arguments: &[&str]) -> Option<String> {
        let output = Command::new("/usr/sbin/lsof").args(arguments).output();
        Some(String::from_utf8_lossy(&output.ok()?.stdout).into_owned())
    }

    pub fn find(client: SocketAddr, server: SocketAddr) -> Option<Peer> {
        let port = format!("-iTCP:{}", client.port());
        let connections = list(&["-nP", &port, "-sTCP:ESTABLISHED", "-Fpn"])?;
        let (owner, process) = read(&connections, client, server);
        // The first of the files that a program runs from is the program itself.
        let program = process.and_then(|process| {
            let files = list(&["-nP", "-a", "-p", &process.to_string(), "-dtxt", "-Fn"])?;
            Some(name_of(
                files.lines().find_map(|line| line.strip_prefix('n'))?,
            ))
        });
        Some(Peer {
            owner,
            process,
            program,
        })
    }

    /// The list only has the connections of this user. If it has this end and not the other one,
    /// that belongs to somebody else.
    fn read(list: &str, client: SocketAddr, server: SocketAddr) -> (Owner, Option<u32>) {
        let mut process = None;
        let mut knows_this_end = false;
        for line in list.lines() {
            if let Some(number) = line.strip_prefix('p') {
                process = number.parse().ok();
            } else if line == format!("n{client}->{server}") {
                return (Owner::Me, process);
            } else if line == format!("n{server}->{client}") {
                knows_this_end = true;
            }
        }
        match knows_this_end {
            true => (Owner::Somebody, None),
            false => (Owner::Unknown, None),
        }
    }

    #[test]
    fn a_connection_that_is_missing_in_the_list_belongs_to_somebody_else() {
        let [client, server] = ["127.0.0.1:49404", "127.0.0.1:47474"].map(|a| a.parse().unwrap());
        let own_end = "p90\nf12\nn127.0.0.1:47474->127.0.0.1:49404\n";
        let other_end = "p812\nf23\nn127.0.0.1:49404->127.0.0.1:47474\n";
        let read = |list: &str| read(list, client, server);
        assert_eq!(
            read(&format!("{own_end}{other_end}")),
            (Owner::Me, Some(812))
        );
        assert_eq!(
            read(&format!("{other_end}{own_end}")),
            (Owner::Me, Some(812))
        );
        assert_eq!(read(own_end), (Owner::Somebody, None));
        assert_eq!(
            read("p1\nf1\nn127.0.0.1:49404->127.0.0.1:5\n"),
            (Owner::Unknown, None)
        );
        assert_eq!(read(""), (Owner::Unknown, None));
    }
}

#[cfg(target_os = "linux")]
mod system {
    use super::*;
    use std::fs;
    use std::os::unix::fs::MetadataExt;

    const ESTABLISHED: &str = "01";

    pub fn find(client: SocketAddr, server: SocketAddr) -> Option<Peer> {
        let list = fs::read_to_string("/proc/net/tcp").ok()?;
        let (user, socket) = read(&list, client, server)?;
        let me = fs::metadata("/proc/self").ok()?.uid();
        // Root can read the memory of SLV as well. On Windows, it connects the browser with the
        // Linux that runs in there.
        let owner = match user == me || user == 0 {
            true => Owner::Me,
            false => Owner::Somebody,
        };
        let process = process_with(socket);
        let program = process.and_then(|process| {
            let path = fs::read_link(format!("/proc/{process}/exe")).ok()?;
            Some(file_name(&path.to_string_lossy()).to_string())
        });
        Some(Peer {
            owner,
            process,
            program,
        })
    }

    /// The user, and the number of the socket.
    fn read(list: &str, client: SocketAddr, server: SocketAddr) -> Option<(u32, u64)> {
        let [client, server] = [client, server].map(|address| {
            let SocketAddr::V4(address) = address else {
                return String::new();
            };
            let ip = u32::from_ne_bytes(address.ip().octets());
            format!("{ip:08X}:{:04X}", address.port())
        });
        list.lines().find_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let [_, local, remote, state, _, _, _, user, _, socket, ..] = fields[..] else {
                return None;
            };
            let is_it = local == client && remote == server && state == ESTABLISHED;
            is_it.then(|| Some((user.parse().ok()?, socket.parse().ok()?)))?
        })
    }

    fn process_with(socket: u64) -> Option<u32> {
        let wanted = format!("socket:[{socket}]");
        let processes = fs::read_dir("/proc").ok()?;
        let mut numbers = processes.filter_map(|entry| {
            let name = entry.ok()?.file_name();
            name.to_str()?.parse::<u32>().ok()
        });
        numbers.find(|number| {
            let files = fs::read_dir(format!("/proc/{number}/fd"));
            files.into_iter().flatten().flatten().any(|file| {
                fs::read_link(file.path()).is_ok_and(|target| target.as_os_str() == wanted.as_str())
            })
        })
    }

    #[test]
    fn the_list_of_the_kernel_says_whose_a_connection_is() {
        let [client, server] = ["127.0.0.1:49404", "127.0.0.1:47474"].map(|a| a.parse().unwrap());
        let ip = format!("{:08X}", u32::from_ne_bytes([127, 0, 0, 1]));
        let line = |state: &str| {
            format!(
                "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
                 0: {ip}:B972 {ip}:C0FC 01 00000000:00000000 00:00000000 00000000  1000        0 41 1 0 20 4 30 10 -1\n\
                 1: {ip}:C0FC {ip}:B972 {state} 00000000:00000000 00:00000000 00000000  1001        0 42 1 0 20 4 30 10 -1\n"
            )
        };
        assert_eq!(read(&line("01"), client, server), Some((1001, 42)));
        assert_eq!(read(&line("06"), client, server), None);
    }
}

#[cfg(target_os = "windows")]
mod system {
    use super::*;
    use std::process::Command;

    /// Windows doesn't show the arguments of a program to other users, so it is enough to know
    /// which program it is.
    pub fn find(client: SocketAddr, server: SocketAddr) -> Option<Peer> {
        let run = |name: &str, arguments: &[&str]| {
            let output = Command::new(name).args(arguments).output().ok()?;
            Some(String::from_utf8_lossy(&output.stdout).into_owned())
        };
        let list = run("netstat", &["-ano", "-p", "TCP"])?;
        let [client, server] = [client, server].map(|address| address.to_string());
        let process = list.lines().find_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            match fields[..] {
                [_, local, remote, _, process] if local == client && remote == server => {
                    process.parse::<u32>().ok()
                }
                _ => None,
            }
        })?;
        let filter = format!("PID eq {process}");
        let task = run("tasklist", &["/FI", &filter, "/FO", "CSV", "/NH"])?;
        let program = task.trim().trim_start_matches('"').split('"').next()?;
        Some(Peer {
            owner: Owner::Unknown,
            process: Some(process),
            program: Some(file_name(program).trim_end_matches(".exe").to_string()),
        })
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
mod system {
    use super::*;

    pub fn find(_: SocketAddr, _: SocketAddr) -> Option<Peer> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_have_the_name_that_people_know() {
        let chrome = "/Applications/Google Chrome.app/Contents/Frameworks/Google Chrome Framework.framework/Versions/1/Helpers/Google Chrome Helper.app/Contents/MacOS/Google Chrome Helper";
        for (path, name) in [
            (chrome, "Google Chrome"),
            (
                "/Applications/Firefox.app/Contents/MacOS/firefox",
                "Firefox",
            ),
            (
                "/System/Library/Frameworks/WebKit.framework/Versions/A/XPCServices/com.apple.WebKit.Networking.xpc/Contents/MacOS/com.apple.WebKit.Networking",
                "Safari (WebKit)",
            ),
            ("/usr/bin/python3", "python3"),
            ("node", "node"),
        ] {
            assert_eq!(name_of(path), name);
        }
    }

    /// With a real connection, on the systems that know it.
    #[test]
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn a_connection_of_this_program_is_mine() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let server = listener.local_addr().unwrap();
        let client = std::net::TcpStream::connect(server).unwrap();
        let _accepted = listener.accept().unwrap();
        let peer = find(client.local_addr().unwrap(), server);
        if peer.owner == Owner::Unknown {
            eprintln!("this system doesn't say whose a connection is");
            return;
        }
        assert_eq!(
            (peer.owner, peer.process),
            (Owner::Me, Some(std::process::id()))
        );
        assert!(peer.program.is_some_and(|name| name.starts_with("slv_web")));
    }
}
