//! A small Chrome DevTools Protocol client over one WebSocket (the browser endpoint, flat sessions).
//!
//! One thread owns the socket: it sends what the main loop queued and passes every message it reads on. Chrome is our
//! own child process on a loopback port, but its messages are still parsed defensively (size-capped, malformed ones
//! skipped).

use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

use serde_json::{json, Value};
use tungstenite::Message;

/// Biggest message accepted (a screencast frame is the largest thing Chrome sends).
const MAX_MESSAGE: usize = 64 * 1024 * 1024;

/// The queue for requests, and the numbering of them.
pub struct Cdp {
    out: Sender<String>,
    next: AtomicU64,
}

impl Cdp {
    /// Connect to `ws://127.0.0.1:PORT/...`. Every message arrives as `wrap(Some(value))`; when the socket ends,
    /// `wrap(None)` follows.
    pub fn connect<T, F>(url: &str, sink: Sender<T>, wrap: F) -> Result<Self, String>
    where
        T: Send + 'static,
        F: Fn(Option<Value>) -> T + Send + 'static,
    {
        let host_port = url
            .strip_prefix("ws://")
            .and_then(|r| r.split('/').next())
            .ok_or("the browser address is not a ws:// address")?;
        // Only our own machine: the debugging port gives full control of the browser.
        let addr = host_port
            .to_socket_addrs()
            .map_err(|e| format!("bad browser address: {e}"))?
            .find(|a| a.ip().is_loopback())
            .ok_or("the browser is not on this machine")?;
        let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(5))
            .map_err(|e| format!("cannot reach the browser: {e}"))?;
        let _ = stream.set_nodelay(true);
        let config = tungstenite::protocol::WebSocketConfig::default()
            .max_message_size(Some(MAX_MESSAGE))
            .max_frame_size(Some(MAX_MESSAGE));
        let (mut ws, _) = tungstenite::client::client_with_config(url, stream, Some(config))
            .map_err(|e| format!("the browser refused the connection: {e}"))?;
        // Short reads, so queued requests go out between them.
        ws.get_ref()
            .set_read_timeout(Some(Duration::from_millis(25)))
            .map_err(|e| e.to_string())?;
        let (out, queue) = mpsc::channel::<String>();
        std::thread::Builder::new()
            .name("tf-web-cdp".into())
            .spawn(move || {
                'run: loop {
                    while let Ok(text) = queue.try_recv() {
                        if ws.send(Message::text(text)).is_err() {
                            break 'run;
                        }
                    }
                    match ws.read() {
                        Ok(Message::Text(t)) => {
                            if let Ok(v) = serde_json::from_str::<Value>(t.as_str()) {
                                if sink.send(wrap(Some(v))).is_err() {
                                    return;
                                }
                            }
                        }
                        Ok(Message::Close(_)) => break,
                        Ok(_) => {}
                        Err(tungstenite::Error::Io(e))
                            if matches!(
                                e.kind(),
                                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                            ) => {}
                        Err(_) => break,
                    }
                }
                let _ = sink.send(wrap(None));
            })
            .map_err(|e| format!("cannot start the browser link: {e}"))?;
        Ok(Self {
            out,
            next: AtomicU64::new(1),
        })
    }

    /// Queue a command (for a page session when `session` is given). Returns its id.
    pub fn send(&self, method: &str, params: Value, session: Option<&str>) -> u64 {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let mut msg = json!({"id": id, "method": method, "params": params});
        if let Some(s) = session {
            msg["sessionId"] = json!(s);
        }
        let _ = self.out.send(msg.to_string());
        id
    }
}
