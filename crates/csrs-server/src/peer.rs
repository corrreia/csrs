//! Which program is behind a request to the API that has no token.
//!
//! Without an admin token everything on this machine may use the API, but an
//! extension stays within its `allow`: its processes (and those they start)
//! carry its token in their environment, so leaving the token out of a
//! request gains nothing. This catches mistakes and buggy extensions. It is
//! not a sandbox: an extension runs as the same user as the supervisor.

use std::net::SocketAddr;
use std::path::Path;

use csrs_ipc::event::env;

#[derive(Debug, PartialEq)]
pub enum Peer {
    /// A process with this extension token in its environment.
    Extension(String),
    /// It closed its end already: nobody to ask.
    Gone,
    Other,
}

/// The process at the `client` end of a connection to `server` (both on this machine).
pub fn of(client: SocketAddr, server: SocketAddr) -> Peer {
    let table = if client.is_ipv4() { "/proc/self/net/tcp" } else { "/proc/self/net/tcp6" };
    let Ok(table) = std::fs::read_to_string(table) else { return Peer::Other };
    let Some(inode) = inode(&table, client, server) else { return Peer::Gone };
    let socket = format!("socket:[{inode}]");
    // Other users' processes can't be read, and aren't extensions.
    for p in std::fs::read_dir("/proc").into_iter().flatten().flatten().filter(|p| p.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit())) {
        if let Some(token) = token(&p.path())
            && holds(&p.path(), &socket)
        {
            return Peer::Extension(token);
        }
    }
    Peer::Other
}

/// `/proc/net/tcp`'s spelling of an address.
fn hex(a: SocketAddr) -> String {
    let ip: String = match a {
        SocketAddr::V4(a) => format!("{:08X}", u32::from_ne_bytes(a.ip().octets())),
        SocketAddr::V6(a) => a.ip().octets().chunks_exact(4).map(|c| format!("{:08X}", u32::from_ne_bytes([c[0], c[1], c[2], c[3]]))).collect(),
    };
    format!("{ip}:{:04X}", a.port())
}

/// The socket at `client`'s end of the connection; `None` once it is closed.
fn inode(table: &str, client: SocketAddr, server: SocketAddr) -> Option<u64> {
    let (client, server) = (hex(client), hex(server));
    let line = table.lines().map(|l| l.split_whitespace().collect::<Vec<_>>()).find(|f| f.get(1) == Some(&client.as_str()) && f.get(2) == Some(&server.as_str()))?;
    line.get(9)?.parse().ok().filter(|n| *n != 0)
}

fn token(process: &Path) -> Option<String> {
    let environ = std::fs::read(process.join("environ")).ok()?;
    let name = format!("{}=", env::TOKEN);
    environ.split(|b| *b == 0).find_map(|v| v.strip_prefix(name.as_bytes())).map(|t| String::from_utf8_lossy(t).into_owned()).filter(|t| !t.is_empty())
}

fn holds(process: &Path, socket: &str) -> bool {
    std::fs::read_dir(process.join("fd")).into_iter().flatten().flatten().any(|f| std::fs::read_link(f.path()).is_ok_and(|l| l.as_os_str() == socket))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, TcpStream};

    #[test]
    fn addresses_as_the_kernel_writes_them() {
        assert_eq!(hex("127.0.0.1:27080".parse().unwrap()), "0100007F:69C8");
        assert_eq!(hex("[::1]:80".parse().unwrap()), "00000000000000000000000001000000:0050");
    }

    #[test]
    fn who_is_connected() {
        for bind in ["127.0.0.1:0", "[::1]:0"] {
            // A machine without IPv6 has only the first.
            let Ok(l) = TcpListener::bind(bind) else { continue };
            let server = l.local_addr().unwrap();
            let c = TcpStream::connect(server).unwrap();
            let client = c.local_addr().unwrap();
            let _held = l.accept().unwrap();
            assert_eq!(of(client, server), Peer::Other, "this test isn't an extension");
            drop(c);
            assert_eq!(of(client, server), Peer::Gone);
        }
    }
}
