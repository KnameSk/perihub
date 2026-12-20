use std::io::{self, BufRead, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use serde_json::Value;

use crate::backend::DeviceBackend;
use crate::protocol::handle_jsonrpc;
use crate::{SERVER_NAME, SERVER_VERSION};

/// Runs the newline-delimited JSON-RPC transport on standard input and standard output.
pub fn serve_stdio<B: DeviceBackend>(backend: B) -> io::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    serve_streams(&backend, stdin.lock(), stdout.lock())
}

/// The stdio loop, split out so tests can use in-memory buffers.
pub fn serve_streams<B: DeviceBackend, R: BufRead, W: Write>(
    backend: &B,
    mut reader: R,
    mut writer: W,
) -> io::Result<()> {
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let response = match serde_json::from_str::<Value>(line) {
            Ok(message) => handle_jsonrpc(backend, &message),
            Err(error) => Some(serde_json::json!({
                "jsonrpc": "2.0",
                "id": null,
                "error": { "code": -32700, "message": format!("Parse error: {error}") }
            })),
        };
        if let Some(response) = response {
            serde_json::to_writer(&mut writer, &response)?;
            writer.write_all(b"\n")?;
            writer.flush()?;
        }
    }
}

/// A loopback HTTP server (Streamable HTTP: `POST /mcp`) running on its own thread.
///
/// The listener stays open for the rest of the process: dropping this handle does not stop the
/// server (MonoHub's setup starts it and lets the handle go after logging the address). Call
/// [`HttpServer::shutdown`] to stop it before the process ends.
pub struct HttpServer {
    addr: SocketAddr,
    shutdown: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl HttpServer {
    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// Stops the accept loop. Requests already being answered finish on their own thread.
    pub fn shutdown(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take()
            && let Err(error) = thread.join()
        {
            log::error!("the MCP server thread stopped with a panic: {error:?}");
        }
    }
}

/// Starts the MCP HTTP server on a loopback address. Any other bind address is refused: this server
/// must never be reachable from another machine.
pub fn serve_http<B: DeviceBackend>(backend: B, addr: SocketAddr) -> io::Result<HttpServer> {
    if !addr.ip().is_loopback() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("the MCP server binds to loopback only, not {addr}"),
        ));
    }
    let listener = TcpListener::bind(addr).map_err(|error| {
        log::error!("the MCP server cannot listen on {addr}: {error}");
        error
    })?;
    let addr = listener.local_addr()?;
    listener.set_nonblocking(true).map_err(|error| {
        log::error!("the MCP server cannot poll its listener on {addr}: {error}");
        error
    })?;
    let shutdown = Arc::new(AtomicBool::new(false));
    let stop = Arc::clone(&shutdown);
    let backend = Arc::new(backend);
    let thread = thread::Builder::new()
        .name("perihub-mcp-http".into())
        .spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let backend = Arc::clone(&backend);
                        let _ = thread::Builder::new().name("perihub-mcp-request".into()).spawn(move || {
                            if let Err(error) = answer_http(stream, &*backend) {
                                log::debug!("MCP HTTP request: {error}");
                            }
                        });
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(20));
                    }
                    Err(error) => {
                        log::warn!("MCP HTTP accept failed: {error}");
                        thread::sleep(Duration::from_millis(100));
                    }
                }
            }
        })
        .map_err(|error| {
            log::error!("the MCP server thread cannot start for {addr}: {error}");
            error
        })?;
    Ok(HttpServer { addr, shutdown, thread: Some(thread) })
}

fn answer_http<B: DeviceBackend>(mut stream: TcpStream, backend: &B) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut reader = io::BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }
    let mut parts = request_line.split_whitespace();
    let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let mut content_length = None;
    let mut content_type = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            let value = value.trim();
            match name.trim().to_ascii_lowercase().as_str() {
                "content-length" => content_length = value.parse::<usize>().ok(),
                "content-type" => content_type = Some(value.to_ascii_lowercase()),
                _ => {}
            }
        }
    }
    match (method, path) {
        ("GET", "/health") => {
            let status = backend.get_status();
            let body = serde_json::json!({
                "ok": true,
                "server": SERVER_NAME,
                "version": SERVER_VERSION,
                "status": status.as_ref().ok(),
                "status_error": status.as_ref().err(),
            })
            .to_string();
            write_response(&mut stream, "200 OK", "application/json", Some(body.as_bytes()))
        }
        ("POST", "/mcp") => {
            if let Some(content_type) = &content_type
                && !content_type.starts_with("application/json")
            {
                return write_response(
                    &mut stream,
                    "415 Unsupported Media Type",
                    "text/plain",
                    Some(b"application/json required\n"),
                );
            }
            let Some(length) = content_length else {
                return write_response(
                    &mut stream,
                    "411 Length Required",
                    "text/plain",
                    Some(b"Content-Length required\n"),
                );
            };
            if length > 1024 * 1024 {
                return write_response(
                    &mut stream,
                    "413 Payload Too Large",
                    "text/plain",
                    Some(b"request too large\n"),
                );
            }
            let mut body = vec![0u8; length];
            reader.read_exact(&mut body)?;
            let message: Value = match serde_json::from_slice(&body) {
                Ok(message) => message,
                Err(error) => {
                    let response = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": null,
                        "error": { "code": -32700, "message": format!("Parse error: {error}") }
                    });
                    let body = response.to_string();
                    return write_response(&mut stream, "200 OK", "application/json", Some(body.as_bytes()));
                }
            };
            match handle_jsonrpc(backend, &message) {
                Some(response) => {
                    let body = response.to_string();
                    write_response(&mut stream, "200 OK", "application/json", Some(body.as_bytes()))
                }
                // A notification has no JSON-RPC response: Streamable HTTP answers 202 with no body.
                None => write_response(&mut stream, "202 Accepted", "text/plain", None),
            }
        }
        ("GET", "/mcp") => write_response(&mut stream, "405 Method Not Allowed", "text/plain", Some(b"POST /mcp\n")),
        _ => write_response(&mut stream, "404 Not Found", "text/plain", Some(b"not found\n")),
    }
}

fn write_response(stream: &mut TcpStream, status: &str, content_type: &str, body: Option<&[u8]>) -> io::Result<()> {
    let body = body.unwrap_or(&[]);
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(body)?;
    stream.flush()
}
