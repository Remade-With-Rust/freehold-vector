//! Loopback JSON-lines control server: one request per line, one reply per line.
//! This is the transport the MCP server (`vectorcraft mcp --connect`) wraps.
//!
//! The server only ever reads requests: a line that is not a JSON object with a string `method`
//! (an HTTP request line from a browser's cross-origin `fetch`, a stray `nc`, binary junk) gets
//! one error reply and the connection is closed, so nothing after it is executed. Lines are
//! bounded ([`MAX_LINE`]) and so is the number of open connections ([`MAX_CONNECTIONS`]); junk
//! never reaches the UI thread. See `docs/control-protocol.md`.

use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use serde_json::{Value, json};
use vectorcraft_engine::control_auth;
use vectorcraft_ui_egui::ControlRequest;

#[path = "control_deadlines.rs"]
mod deadlines;
use deadlines::{DeadlineReader, DeadlineWriter};

/// Longest accepted request line (bytes, without the newline). Requests are small JSON objects;
/// anything longer is refused and the connection closed.
pub const MAX_LINE: usize = 4 * 1024 * 1024;
/// Connections served at once; further ones get an error line and are closed.
pub const MAX_CONNECTIONS: usize = 16;
/// Size in bytes of the buffer that [`write_line`] writes a reply line through.
const REPLY_CHUNK: usize = 64 * 1024;

/// How long a request waits for the app's reply.
const REPLY_WAIT: Duration = Duration::from_secs(60);

/// The reply to a request the app didn't answer in [`REPLY_WAIT`]. One it had not started is
/// withdrawn, so it never runs after its caller was told it failed; one it is running can't be
/// stopped, and the reply says its outcome isn't known.
fn timed_out(ticket: &vectorcraft_ui_egui::ControlTicket) -> Value {
    let error = if ticket.give_up() {
        "timeout: the app did not start the request in time; it was withdrawn and will not run"
    } else {
        "timeout: the app is still running the request; it may yet complete"
    };
    json!({"ok": false, "error": error})
}

#[derive(Clone, Copy)]
struct ConnectionTimeouts {
    idle: Duration,
    line: Duration,
    write: Duration,
}

impl Default for ConnectionTimeouts {
    fn default() -> Self {
        Self { idle: Duration::from_secs(300), line: Duration::from_secs(30), write: Duration::from_secs(60) }
    }
}

/// The secret of this run (Freehold): the one given in the token variable, else 256 random bits from
/// the operating system, written to a file only this user can read.
fn make_token(port: u16) -> std::io::Result<String> {
    let chosen = std::env::var(control_auth::TOKEN_ENV).ok().map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
    if let Some(token) = chosen {
        if token.len() < control_auth::MIN_TOKEN_LEN {
            return Err(std::io::Error::other(format!("{} must have at least {} characters", control_auth::TOKEN_ENV, control_auth::MIN_TOKEN_LEN)));
        }
        return Ok(token);
    }
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| std::io::Error::other(format!("no random numbers for the control token: {e}")))?;
    let token = control_auth::hex(&bytes);
    let path = control_auth::write_token_file(port, &token)?;
    eprintln!("freehold-vector: the control token is in {}", path.display());
    Ok(token)
}

pub fn start(port: u16, ctx: egui::Context) -> Receiver<ControlRequest> {
    let (tx, rx) = channel::<ControlRequest>();
    let listener = match TcpListener::bind(("127.0.0.1", port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("freehold-vector: control server failed to bind 127.0.0.1:{port}: {e}");
            return rx;
        }
    };
    // Freehold: no token, no server.
    let token: Arc<str> = match make_token(listener.local_addr().map_or(port, |a| a.port())) {
        Ok(token) => token.into(),
        Err(e) => {
            eprintln!("freehold-vector: control server not started, as it has no token: {e}");
            return rx;
        }
    };
    eprintln!("freehold-vector: control server listening on 127.0.0.1:{port}");
    #[cfg(target_os = "macos")]
    keep_answering();
    std::thread::spawn(move || accept_loop_with(listener, tx, ctx, Some(token)));
    rx
}

/// The activity the control channel holds on macOS: work the user asked for, which may let the
/// system sleep when idle, with full timer precision. Without it, App Nap lowers every thread to
/// the lowest priority within about a minute of the window no longer being visible.
#[cfg(target_os = "macos")]
fn activity_options() -> objc2_foundation::NSActivityOptions {
    use objc2_foundation::NSActivityOptions;
    NSActivityOptions::UserInitiatedAllowingIdleSystemSleep | NSActivityOptions::LatencyCritical
}

/// Begins the control channel's activity. It lasts until the process ends.
#[cfg(target_os = "macos")]
fn keep_answering() {
    use objc2_foundation::{NSProcessInfo, NSString};
    let reason = NSString::from_str("Answering control requests");
    let activity = NSProcessInfo::processInfo().beginActivityWithOptions_reason(activity_options(), &reason);
    // The token is never released or passed to `endActivity`, so the activity lasts for the process's lifetime.
    std::mem::forget(activity);
}

/// Upstream's tests, which aren't about the handshake.
#[cfg(test)]
fn accept_loop(listener: TcpListener, tx: Sender<ControlRequest>, ctx: egui::Context) {
    accept_loop_with(listener, tx, ctx, None);
}

/// Accept connections; every one's first line is checked against `token` (Freehold).
fn accept_loop_with(listener: TcpListener, tx: Sender<ControlRequest>, ctx: egui::Context, token: Option<Arc<str>>) {
    let open = Arc::new(AtomicUsize::new(0));
    for stream in listener.incoming().flatten() {
        let Some(slot) = acquire_slot(&open) else {
            let mut out = DeadlineWriter::new(stream, ConnectionTimeouts::default().write);
            // Best effort: the connection is dropped either way, and a peer that can't read the reason loses nothing.
            if out.begin_reply().is_ok() {
                let _ = write_line(&mut out, &json!({"ok": false, "error": "too many control connections"}));
            }
            continue;
        };
        if let Err(e) = spawn_connection_with(stream, tx.clone(), ctx.clone(), slot, token.clone(), ConnectionTimeouts::default()) {
            eprintln!("freehold-vector: control worker failed to start: {e}");
        }
    }
}

struct ConnectionSlot(Arc<AtomicUsize>);

fn acquire_slot(open: &Arc<AtomicUsize>) -> Option<ConnectionSlot> {
    let mut n = open.load(Ordering::SeqCst);
    loop {
        if n >= MAX_CONNECTIONS {
            return None;
        }
        match open.compare_exchange_weak(n, n + 1, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => return Some(ConnectionSlot(Arc::clone(open))),
            Err(current) => n = current,
        }
    }
}

impl Drop for ConnectionSlot {
    fn drop(&mut self) {
        // Each successful acquisition creates exactly one non-cloneable guard.
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Upstream's tests, which aren't about the handshake.
#[cfg(test)]
fn spawn_connection(stream: TcpStream, tx: Sender<ControlRequest>, ctx: egui::Context, slot: ConnectionSlot, timeouts: ConnectionTimeouts) -> std::io::Result<std::thread::JoinHandle<()>> {
    spawn_connection_with(stream, tx, ctx, slot, None, timeouts)
}

/// Read a connection's first line, at most [`control_auth::MAX_AUTH_LINE`] bytes, a byte at a time (so
/// nothing after it is taken from the socket before the token is checked), within `wait` (Freehold).
fn first_line(stream: &TcpStream, wait: Duration) -> Vec<u8> {
    let mut line = Vec::new();
    if stream.set_read_timeout(Some(wait)).is_err() {
        return line;
    }
    let mut reader = stream;
    let mut byte = [0u8; 1];
    while line.len() < control_auth::MAX_AUTH_LINE {
        match reader.read(&mut byte) {
            Ok(1) if byte[0] == b'\n' => break,
            Ok(1) => line.push(byte[0]),
            _ => break,
        }
    }
    line
}

/// The handshake (Freehold): `true` when `token` is `None` or the first line carries it. Either way the
/// answer is written; a refused peer's further lines are drained and the connection closed.
fn authenticate(stream: &TcpStream, token: Option<&str>, wait: Duration) -> bool {
    let Some(token) = token else { return true };
    let first = first_line(stream, wait);
    let answer = control_auth::check_first_line(&String::from_utf8_lossy(&first), token);
    let ok = answer.is_ok();
    let mut out = stream;
    if writeln!(out, "{}", answer.unwrap_or_else(|refused| refused)).and_then(|()| out.flush()).is_err() {
        return false;
    }
    if !ok && let Ok(s) = stream.try_clone() {
        close_gracefully(s);
    }
    ok
}

fn spawn_connection_with(
    stream: TcpStream,
    tx: Sender<ControlRequest>,
    ctx: egui::Context,
    slot: ConnectionSlot,
    token: Option<Arc<str>>,
    timeouts: ConnectionTimeouts,
) -> std::io::Result<std::thread::JoinHandle<()>> {
    std::thread::Builder::new().name("vectorcraft-control".into()).spawn(move || {
        let _slot = slot;
        if !authenticate(&stream, token.as_deref(), timeouts.line) {
            return;
        }
        serve_socket(stream, timeouts, |method, params| {
            let (req, rrx) = ControlRequest::new(method, params);
            let ticket = req.ticket();
            tx.send(req).ok()?;
            ctx.request_repaint();
            Some(rrx.recv_timeout(REPLY_WAIT).unwrap_or_else(|_| timed_out(&ticket)))
        });
    })
}

fn serve_socket(stream: TcpStream, timeouts: ConnectionTimeouts, handle: impl FnMut(String, Value) -> Option<Value>) {
    let Ok(read) = stream.try_clone() else { return };
    let closer = stream.try_clone().ok();
    let read = DeadlineReader::new(read, timeouts.idle, timeouts.line);
    // Replies reach the writer in [`REPLY_CHUNK`] pieces ([`write_line`]), so checking the remaining
    // budget costs one socket option call per piece, not one per JSON token.
    let out = DeadlineWriter::new(stream, timeouts.write);
    serve_lines_with(
        read,
        out,
        handle,
        |reader| {
            let buffered = !reader.buffer().is_empty();
            reader.get_mut().begin_line(buffered)
        },
        DeadlineWriter::begin_reply,
    );
    if let Some(s) = closer {
        close_gracefully(s);
    }
}

/// How long [`close_gracefully`] waits for the peer to close its side.
const CLOSE_DRAIN: Duration = Duration::from_secs(1);

/// The most [`close_gracefully`] reads from a peer that keeps sending.
const MAX_DRAIN: usize = 1 << 20;

/// Ends a connection: no more replies (the peer reads them all, then end of stream), then what the
/// peer still sends is read and dropped until it closes too, for at most [`CLOSE_DRAIN`] and
/// [`MAX_DRAIN`] bytes. On Windows, dropping a socket with unread input resets the connection, and
/// the reset can discard replies the peer has not read yet.
fn close_gracefully(mut s: TcpStream) {
    // Each step is best effort: a peer that is already gone needs none of them.
    let _ = s.shutdown(std::net::Shutdown::Write);
    let _ = s.set_read_timeout(Some(CLOSE_DRAIN));
    let deadline = std::time::Instant::now() + CLOSE_DRAIN;
    let (mut buf, mut left) = ([0u8; 4096], MAX_DRAIN);
    while left > 0 && std::time::Instant::now() < deadline {
        match s.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => left = left.saturating_sub(n),
        }
    }
}

/// One parsed line.
enum Line {
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    Blank,
    /// Not a request: reply with this error and close the connection.
    Reject(String),
}

fn parse_line(bytes: &[u8]) -> Line {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return Line::Reject("not a control request (invalid UTF-8); closing the connection".into());
    };
    let text = text.trim();
    if text.is_empty() {
        return Line::Blank;
    }
    let msg = match serde_json::from_str::<Value>(text) {
        Ok(v) => v,
        Err(e) => return Line::Reject(format!("bad JSON ({e}); expected one JSON request object per line; closing the connection")),
    };
    let Some(obj) = msg.as_object() else {
        return Line::Reject("not a control request (expected a JSON object); closing the connection".into());
    };
    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        return Line::Reject("not a control request (missing string `method`); closing the connection".into());
    };
    Line::Request {
        id: obj.get("id").cloned().unwrap_or(Value::Null),
        method: method.to_string(),
        params: obj.get("params").cloned().unwrap_or(json!({})),
    }
}

/// Read one `\n`-terminated line of at most `max` bytes into `buf` (newline stripped).
/// `Ok(false)` at end of stream; `Err` when the line is too long or the read fails.
fn read_bounded_line(reader: &mut impl BufRead, buf: &mut Vec<u8>, max: usize) -> Result<bool, String> {
    buf.clear();
    // `take` bounds the bytes buffered for one line: a peer can't make us allocate more than `max`.
    let limit = u64::try_from(max).unwrap_or(u64::MAX).saturating_add(1);
    let n = reader.take(limit).read_until(b'\n', buf).map_err(|e| match e.kind() {
        // The line's deadline ran out (Windows reports it as TimedOut, Unix as WouldBlock).
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => "request line not completed in time; closing the connection".to_string(),
        _ => e.to_string(),
    })?;
    if n == 0 {
        return Ok(false);
    }
    if buf.last() == Some(&b'\n') {
        buf.pop();
        if buf.last() == Some(&b'\r') {
            buf.pop();
        }
        return Ok(true);
    }
    if buf.len() > max {
        return Err(format!("request line longer than {max} bytes; closing the connection"));
    }
    // Last line without a newline, then end of stream.
    Ok(true)
}

/// Write `v` and a newline to `out` through a buffer of [`REPLY_CHUNK`] bytes, then flush `out`.
fn write_line(out: &mut impl Write, v: &Value) -> std::io::Result<()> {
    let mut out = BufWriter::with_capacity(REPLY_CHUNK, out);
    writeln!(out, "{v}")?;
    out.flush()
}

/// Serve requests from `read`, answering on `out`, until the peer closes, sends something that is
/// not a request, or `handle` returns `None` (app gone). `handle` gets `(method, params)` and
/// returns the reply object (the request's `id` is added here).
#[cfg(test)]
fn serve_lines<R: Read, W: Write>(read: R, out: W, handle: impl FnMut(String, Value) -> Option<Value>) {
    serve_lines_with(read, out, handle, |_| Ok(()), |_| Ok(()));
}

fn serve_lines_with<R: Read, W: Write>(
    read: R,
    mut out: W,
    mut handle: impl FnMut(String, Value) -> Option<Value>,
    mut begin_line: impl FnMut(&mut BufReader<R>) -> std::io::Result<()>,
    mut begin_reply: impl FnMut(&mut W) -> std::io::Result<()>,
) {
    let mut reader = BufReader::new(read);
    let mut buf = Vec::new();
    loop {
        if begin_line(&mut reader).is_err() {
            return;
        }
        let reject = match read_bounded_line(&mut reader, &mut buf, MAX_LINE) {
            Ok(false) => return,
            // Nothing of a line arrived (the idle wait ran out, or the peer is gone): close without
            // a word. A line nobody asked for would be read as the reply to the client's next request.
            Err(_) if buf.is_empty() => return,
            Err(e) => e,
            Ok(true) => match parse_line(&buf) {
                Line::Blank => continue,
                Line::Reject(e) => e,
                Line::Request { id, method, params } => {
                    let Some(mut r) = handle(method, params) else { return };
                    if let Some(o) = r.as_object_mut() {
                        o.insert("id".into(), id);
                    }
                    if begin_reply(&mut out).and_then(|()| write_line(&mut out, &r)).is_err() {
                        return;
                    }
                    continue;
                }
            },
        };
        // Best effort: the connection closes either way, and a peer that can't read the reason loses nothing.
        let _ = begin_reply(&mut out).and_then(|()| write_line(&mut out, &json!({"ok": false, "error": reject})));
        return;
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod freehold_tests {
    use super::*;

    /// The whole server with a real token, and a stand-in UI that counts what reaches it.
    fn serve_locked() -> (std::net::SocketAddr, Arc<AtomicUsize>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = channel::<ControlRequest>();
        let reached = Arc::new(AtomicUsize::new(0));
        let count = reached.clone();
        std::thread::spawn(move || {
            for req in rx {
                count.fetch_add(1, Ordering::SeqCst);
                let _ = req.reply.send(json!({"ok": true, "result": {"method": req.method}}));
            }
        });
        std::thread::spawn(move || accept_loop_with(listener, tx, egui::Context::default(), Some(Arc::from("the right token, long enough"))));
        (addr, reached)
    }

    /// Sends `lines`; returns each reply line until the server closes or stops answering.
    fn talk(addr: std::net::SocketAddr, lines: &str) -> Vec<String> {
        let mut c = TcpStream::connect(addr).unwrap();
        c.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        c.write_all(lines.as_bytes()).unwrap();
        c.shutdown(std::net::Shutdown::Write).unwrap();
        BufReader::new(c).lines().map_while(Result::ok).collect()
    }

    #[test]
    fn only_the_right_token_reaches_the_app() {
        let (addr, reached) = serve_locked();
        let ping = "{\"id\":1,\"method\":\"engine.commands\"}\n";
        for (what, first) in [
            ("no token", String::new()),
            ("wrong token", "{\"id\":0,\"method\":\"auth\",\"params\":{\"token\":\"wrong\"}}\n".to_string()),
            ("a web page's POST", "POST / HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: text/plain\r\n\r\n".to_string()),
        ] {
            let replies = talk(addr, &format!("{first}{ping}"));
            assert_eq!(replies.len(), 1, "{what}: {replies:?}");
            assert!(replies[0].contains("authentication required"), "{what}: {replies:?}");
            assert_eq!(reached.load(Ordering::SeqCst), 0, "{what} reached the app");
        }
        let right = "{\"id\":0,\"method\":\"auth\",\"params\":{\"token\":\"the right token, long enough\"}}\n";
        let replies = talk(addr, &format!("{right}{ping}"));
        assert!(replies[0].contains("\"authenticated\":true"), "{replies:?}");
        assert!(replies[1].contains("engine.commands"), "{replies:?}");
        assert_eq!(reached.load(Ordering::SeqCst), 1, "the same request gets through with the right token");
    }
}
