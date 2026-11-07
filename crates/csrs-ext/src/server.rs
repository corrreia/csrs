//! A small HTTP server for extensions that listen (a web panel, a metrics
//! endpoint): one thread per connection, one request each, the same HTTP the
//! supervisor's API speaks ([`csrs_ipc::http`]).

use std::io::BufReader;
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::time::Duration;

pub use csrs_ipc::http::{MAX_BODY, Request, is_loopback, respond, respond_stream, same};

use crate::Error;

/// Listens on `bind` (`127.0.0.1:9187`).
pub fn listen(bind: &str) -> Result<TcpListener, Error> {
    TcpListener::bind(bind).map_err(|e| Error(format!("can't listen on {bind}: {e}")))
}

/// Answers every connection on its own thread: `handle` gets the request and
/// the connection to write the answer to (with [`respond`] or, for a live
/// stream, [`respond_stream`]). Requests that aren't HTTP or carry a body
/// over `max_body` are dropped.
pub fn serve(listener: TcpListener, max_body: usize, handle: impl Fn(Request, &mut TcpStream) + Send + Sync + 'static) -> ! {
    let handle = Arc::new(handle);
    loop {
        let conn = match listener.accept() {
            Ok((conn, _)) => conn,
            Err(e) => {
                // A lasting error (out of file descriptors) would otherwise spin.
                crate::log(&format!("accept: {e}"));
                std::thread::sleep(Duration::from_millis(500));
                continue;
            }
        };
        let handle = handle.clone();
        std::thread::spawn(move || answer(conn, max_body, &*handle));
    }
}

/// Reads one request from `conn` and lets `handle` answer it.
pub fn answer(conn: TcpStream, max_body: usize, handle: &(impl Fn(Request, &mut TcpStream) + ?Sized)) {
    let _ = conn.set_read_timeout(Some(Duration::from_secs(15)));
    let Ok(read) = conn.try_clone() else { return };
    let Some(req) = csrs_ipc::http::read_request(&mut BufReader::new(read), max_body) else { return };
    let mut conn = conn;
    handle(req, &mut conn);
}
