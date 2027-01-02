//! Cross-platform IPC between the live GUI window and `--mcp` / `--cmd` clients.
//!
//! On Unix this uses a Unix domain socket at `/tmp/rust_modeler_ipc.sock`.
//! On Windows it uses a loopback TCP listener (`127.0.0.1:0`) with a per-session secret token
//! stored in the user's temp folder, so unrelated processes on the machine cannot send commands
//! and a stale port reused after a crash is rejected cleanly during the handshake.
use crate::ipc::{IpcRequest, IpcResponse};
use std::fs;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const READ_TIMEOUT: Duration = Duration::from_secs(120);
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_IPC_LINE_BYTES: usize = 64 * 1024 * 1024;
#[cfg(any(windows, test))]
const MAX_HANDSHAKE_BYTES: usize = 256;

#[cfg(unix)]
pub const IPC_SOCKET_PATH: &str = "/tmp/rust_modeler_ipc.sock";

#[cfg(windows)]
fn default_endpoint_path() -> PathBuf {
    std::env::temp_dir().join("rust_modeler_ipc.addr")
}

/// How to tell whether the endpoint file is still the one this editor made.
enum Mark {
    /// Device and inode of the socket. The open listener keeps the number from being used again.
    #[cfg(unix)]
    Socket(u64, u64),
    /// Port and token of the loopback listener.
    #[cfg(any(windows, test))]
    Content(String),
}

/// Removes the IPC endpoint file when the editor exits.
///
/// Only if it still belongs to this editor: a window that opens takes the endpoint over, and
/// closing the older one must not cut agents off from the newer one.
pub struct Cleanup {
    path: PathBuf,
    mark: Mark,
}

impl Cleanup {
    pub fn run(&self) {
        let ours = match &self.mark {
            #[cfg(unix)]
            Mark::Socket(device, inode) => socket_id(&self.path) == Some((*device, *inode)),
            #[cfg(any(windows, test))]
            Mark::Content(expected) => fs::read_to_string(&self.path).is_ok_and(|now| now == *expected),
        };
        if ours {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(unix)]
fn socket_id(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    fs::symlink_metadata(path).ok().map(|m| (m.dev(), m.ino()))
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        self.run();
    }
}

/// Bind the live-editor IPC endpoint and spawn a background thread serving incoming requests.
pub fn spawn_listener<F>(dispatch: F) -> Option<Cleanup>
where
    F: Fn(IpcRequest) -> Option<IpcResponse> + Send + Sync + 'static,
{
    #[cfg(unix)]
    {
        unix::bind_and_spawn(Path::new(IPC_SOCKET_PATH), Arc::new(dispatch))
    }
    #[cfg(windows)]
    {
        tcp::bind_and_spawn(&default_endpoint_path(), Arc::new(dispatch))
    }
}

/// Send one request to the running GUI editor, or return `None` if no editor is listening.
pub fn send_request(req: &IpcRequest) -> Option<IpcResponse> {
    #[cfg(unix)]
    {
        unix::send_request(Path::new(IPC_SOCKET_PATH), req)
    }
    #[cfg(windows)]
    {
        tcp::send_request(&default_endpoint_path(), req)
    }
}

fn read_bounded_line<R: BufRead>(reader: &mut R, max_bytes: usize) -> io::Result<Option<String>> {
    let mut buf = Vec::new();
    let limit = (max_bytes as u64).saturating_add(1);
    let mut limited = reader.by_ref().take(limit);
    let n = limited.read_until(b'\n', &mut buf)?;
    if n == 0 {
        return Ok(None);
    }
    if buf.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "IPC message exceeds size limit",
        ));
    }
    let text = String::from_utf8(buf)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "IPC message is not valid UTF-8"))?;
    Ok(Some(text))
}

fn exchange_json_line<R: BufRead, W: Write>(
    reader: &mut R,
    writer: &mut W,
    req: &IpcRequest,
) -> Option<IpcResponse> {
    let mut payload = serde_json::to_vec(req).ok()?;
    payload.push(b'\n');
    if writer.write_all(&payload).is_err() || writer.flush().is_err() {
        return Some(IpcResponse::error(
            "Could not send command to the live editor; inspect its state before retrying",
        ));
    }

    let line = match read_bounded_line(reader, MAX_IPC_LINE_BYTES) {
        Ok(Some(line)) if !line.trim().is_empty() => line,
        _ => {
            return Some(IpcResponse::error(
                "The live editor did not reply. Inspect its state before retrying; the command may have completed.",
            ));
        }
    };
    Some(
        serde_json::from_str::<IpcResponse>(&line)
            .unwrap_or_else(|_| IpcResponse::error("Invalid response from live editor")),
    )
}

fn serve_json_line<R: BufRead, W: Write>(
    reader: &mut R,
    writer: &mut W,
    dispatch: &(dyn Fn(IpcRequest) -> Option<IpcResponse> + Send + Sync),
) {
    if let Ok(Some(line)) = read_bounded_line(reader, MAX_IPC_LINE_BYTES)
        && !line.trim().is_empty()
        && let Ok(req) = serde_json::from_str::<IpcRequest>(&line)
        && let Some(resp) = dispatch(req)
        && let Ok(mut out_bytes) = serde_json::to_vec(&resp)
    {
        out_bytes.push(b'\n');
        let _ = writer.write_all(&out_bytes);
        let _ = writer.flush();
    }
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::os::unix::net::{UnixListener, UnixStream};

    pub(super) fn bind_and_spawn(
        path: &Path,
        dispatch: Arc<dyn Fn(IpcRequest) -> Option<IpcResponse> + Send + Sync>,
    ) -> Option<Cleanup> {
        let _ = fs::remove_file(path);
        let listener = match UnixListener::bind(path) {
            Ok(l) => l,
            Err(e) => {
                log::warn!("Failed to bind IPC socket at {}: {e}", path.display());
                return None;
            }
        };
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o600));
        }
        let Some((device, inode)) = socket_id(path) else {
            log::warn!("The IPC socket at {} is gone", path.display());
            return None;
        };
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let dispatch = Arc::clone(&dispatch);
                std::thread::spawn(move || {
                    let _ = stream.set_read_timeout(Some(WRITE_TIMEOUT));
                    let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
                    let Ok(read_stream) = stream.try_clone() else {
                        return;
                    };
                    let mut reader = BufReader::new(read_stream);
                    let mut writer = stream;
                    serve_json_line(&mut reader, &mut writer, dispatch.as_ref());
                });
            }
        });
        Some(Cleanup {
            path: path.to_path_buf(),
            mark: Mark::Socket(device, inode),
        })
    }

    pub(super) fn send_request(path: &Path, req: &IpcRequest) -> Option<IpcResponse> {
        let mut stream = UnixStream::connect(path).ok()?;
        let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
        let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
        let read_stream = stream.try_clone().ok()?;
        let mut reader = BufReader::new(read_stream);
        exchange_json_line(&mut reader, &mut stream, req)
    }
}

#[cfg(any(windows, test))]
mod tcp {
    use super::*;
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    use std::net::{SocketAddr, TcpListener, TcpStream};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    const HANDSHAKE_PREFIX: &str = "RUST_MODELER_IPC ";
    const CONNECT_TIMEOUT: Duration = Duration::from_secs(1);
    const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(2);

    fn generate_token() -> String {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let pid = std::process::id();
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
        let mut out = String::with_capacity(32);
        for i in 0u64..2 {
            let mut hasher = RandomState::new().build_hasher();
            hasher.write_u32(pid);
            hasher.write_u128(nanos);
            hasher.write_u64(seq);
            hasher.write_u64(i);
            out.push_str(&format!("{:016x}", hasher.finish()));
        }
        out
    }

    fn parse_endpoint(content: &str) -> Option<(u16, &str)> {
        let mut parts = content.split_whitespace();
        let port: u16 = parts.next()?.parse().ok()?;
        let token = parts.next()?;
        if port == 0 || token.is_empty() || parts.next().is_some() {
            return None;
        }
        Some((port, token))
    }

    pub(super) fn bind_and_spawn(
        endpoint_path: &Path,
        dispatch: Arc<dyn Fn(IpcRequest) -> Option<IpcResponse> + Send + Sync>,
    ) -> Option<Cleanup> {
        let listener = match TcpListener::bind(("127.0.0.1", 0)) {
            Ok(l) => l,
            Err(e) => {
                log::warn!("Failed to bind local IPC listener: {e}");
                return None;
            }
        };
        let port = match listener.local_addr() {
            Ok(addr) => addr.port(),
            Err(e) => {
                log::warn!("Failed to read local IPC port: {e}");
                return None;
            }
        };
        let token = generate_token();
        let record = format!("{port} {token}\n");
        if let Some(parent) = endpoint_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            let _ = fs::create_dir_all(parent);
        }
        if let Err(e) = crate::project::atomic_write(endpoint_path, record.as_bytes(), false) {
            log::warn!("Failed to publish IPC endpoint at {}: {e}", endpoint_path.display());
            return None;
        }
        let expected_handshake = Arc::new(format!("{HANDSHAKE_PREFIX}{token}"));
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let dispatch = Arc::clone(&dispatch);
                let expected = Arc::clone(&expected_handshake);
                std::thread::spawn(move || {
                    let _ = stream.set_nodelay(true);
                    let _ = stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT));
                    let _ = stream.set_write_timeout(Some(HANDSHAKE_TIMEOUT));
                    let Ok(read_stream) = stream.try_clone() else {
                        return;
                    };
                    let mut reader = BufReader::new(read_stream);
                    let Ok(Some(hello)) = read_bounded_line(&mut reader, MAX_HANDSHAKE_BYTES) else {
                        return;
                    };
                    if hello.trim() != expected.as_str() {
                        return;
                    }
                    let mut writer = stream;
                    if writer.write_all(b"OK\n").is_err() || writer.flush().is_err() {
                        return;
                    }
                    let _ = writer.set_read_timeout(Some(WRITE_TIMEOUT));
                    let _ = writer.set_write_timeout(Some(WRITE_TIMEOUT));
                    serve_json_line(&mut reader, &mut writer, dispatch.as_ref());
                });
            }
        });
        Some(Cleanup {
            path: endpoint_path.to_path_buf(),
            mark: Mark::Content(record),
        })
    }

    pub(super) fn send_request(endpoint_path: &Path, req: &IpcRequest) -> Option<IpcResponse> {
        let content = fs::read_to_string(endpoint_path).ok()?;
        let (port, token) = parse_endpoint(&content)?;
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        let mut stream = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT).ok()?;
        let _ = stream.set_nodelay(true);
        let _ = stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT));
        let _ = stream.set_write_timeout(Some(HANDSHAKE_TIMEOUT));

        let read_stream = stream.try_clone().ok()?;
        let mut reader = BufReader::new(read_stream);

        let hello = format!("{HANDSHAKE_PREFIX}{token}\n");
        stream.write_all(hello.as_bytes()).ok()?;
        stream.flush().ok()?;

        let ack = read_bounded_line(&mut reader, MAX_HANDSHAKE_BYTES).ok()??;
        if ack.trim() != "OK" {
            return None;
        }

        let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
        let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
        exchange_json_line(&mut reader, &mut stream, req)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn temp_endpoint(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "rust_modeler_ipc_test_{tag}_{}.addr",
            std::process::id()
        ))
    }

    #[test]
    fn tcp_ipc_round_trip_rejects_bad_tokens_and_preserves_newer_endpoints() {
        let endpoint = temp_endpoint("roundtrip");
        let _ = fs::remove_file(&endpoint);

        let calls = Arc::new(AtomicUsize::new(0));
        let calls_for_server = Arc::clone(&calls);
        let cleanup = tcp::bind_and_spawn(
            &endpoint,
            Arc::new(move |req| {
                calls_for_server.fetch_add(1, Ordering::SeqCst);
                Some(IpcResponse::success(
                    format!("echo {}", req.tool),
                    json!({ "args": req.args }),
                ))
            }),
        )
        .expect("TCP IPC listener should bind");

        let req = IpcRequest {
            tool: "get_scene_info".into(),
            args: json!({ "ok": true }),
        };
        let resp = tcp::send_request(&endpoint, &req).expect("should reach live TCP listener");
        assert!(resp.ok);
        assert_eq!(resp.message, "echo get_scene_info");
        assert_eq!(resp.data["args"]["ok"], true);
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // Wrong token must be refused without dispatching the request.
        let original = fs::read_to_string(&endpoint).unwrap();
        let port = original.split_whitespace().next().unwrap();
        let wrong = temp_endpoint("wrong_token");
        fs::write(&wrong, format!("{port} deadbeef\n")).unwrap();
        assert!(tcp::send_request(&wrong, &req).is_none());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        let _ = fs::remove_file(&wrong);

        // If a newer window overwrote the endpoint, closing the older one keeps the newer file.
        let newer = "65000 newer_window_token\n";
        fs::write(&endpoint, newer).unwrap();
        cleanup.run();
        assert_eq!(fs::read_to_string(&endpoint).unwrap(), newer);

        // Restoring our own content allows cleanup on drop to remove it.
        fs::write(&endpoint, &original).unwrap();
        drop(cleanup);
        assert!(!endpoint.exists());
    }

    #[test]
    fn tcp_ipc_returns_none_for_stale_port_reused_by_another_service() {
        let unrelated = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = unrelated.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = unrelated.accept() {
                let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n");
            }
        });

        let endpoint = temp_endpoint("stale");
        fs::write(&endpoint, format!("{port} sometoken\n")).unwrap();
        let req = IpcRequest {
            tool: "get_scene_info".into(),
            args: json!({}),
        };
        assert!(tcp::send_request(&endpoint, &req).is_none());
        let _ = fs::remove_file(&endpoint);
    }

    #[cfg(unix)]
    #[test]
    fn unix_ipc_round_trip_and_cleanup() {
        let socket = std::env::temp_dir().join(format!(
            "rust_modeler_unix_ipc_test_{}.sock",
            std::process::id()
        ));
        let cleanup = unix::bind_and_spawn(
            &socket,
            Arc::new(|req| Some(IpcResponse::success(format!("unix {}", req.tool), json!({})))),
        )
        .expect("Unix IPC listener should bind");
        let req = IpcRequest {
            tool: "ping".into(),
            args: json!({}),
        };
        let resp = unix::send_request(&socket, &req).expect("should reach Unix listener");
        assert!(resp.ok && resp.message == "unix ping");
        drop(cleanup);
        assert!(!socket.exists());
    }

    #[cfg(unix)]
    #[test]
    fn closing_an_older_window_leaves_the_newer_one_connected() {
        let socket = std::env::temp_dir().join(format!(
            "rust_modeler_unix_ipc_two_windows_{}.sock",
            std::process::id()
        ));
        let open = |name: &'static str| {
            unix::bind_and_spawn(&socket, Arc::new(move |_| Some(IpcResponse::success(name, json!({})))))
                .expect("Unix IPC listener should bind")
        };
        let ask = || {
            let req = IpcRequest { tool: "ping".into(), args: json!({}) };
            unix::send_request(&socket, &req).map(|r| r.message)
        };
        let older = open("older");
        assert_eq!(ask().as_deref(), Some("older"));
        let newer = open("newer");
        drop(older);
        assert_eq!(ask().as_deref(), Some("newer"));
        drop(newer);
        assert_eq!(ask(), None);
        assert!(!socket.exists());
    }

    #[test]
    fn bounded_line_reader_and_flooding_stale_port_are_capped() {
        let mut short = BufReader::new(&b"hello\nworld\n"[..]);
        assert_eq!(read_bounded_line(&mut short, 16).unwrap().as_deref(), Some("hello\n"));
        let mut huge = BufReader::new(&b"aaaaaaaaaaaaaaaaaaaaaaaa"[..]);
        assert!(read_bounded_line(&mut huge, 8).is_err());

        // An unrelated local service streaming data without newlines on a reused port must be
        // rejected quickly once MAX_HANDSHAKE_BYTES is exceeded rather than allocating unboundedly.
        let flooder = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = flooder.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = flooder.accept() {
                let chunk = [b'X'; 1024];
                for _ in 0..16 {
                    if stream.write_all(&chunk).is_err() {
                        break;
                    }
                }
            }
        });
        let endpoint = temp_endpoint("flood");
        fs::write(&endpoint, format!("{port} sometoken\n")).unwrap();
        let req = IpcRequest { tool: "ping".into(), args: json!({}) };
        assert!(tcp::send_request(&endpoint, &req).is_none());
        let _ = fs::remove_file(&endpoint);
    }

    #[cfg(unix)]
    #[test]
    fn unix_socket_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let socket = std::env::temp_dir().join(format!(
            "rust_modeler_unix_ipc_perms_{}.sock",
            std::process::id()
        ));
        let cleanup = unix::bind_and_spawn(
            &socket,
            Arc::new(|_| Some(IpcResponse::success("ok", json!({})))),
        )
        .expect("Unix IPC listener should bind");
        let mode = fs::metadata(&socket).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "socket permissions were {:o}", mode);
        drop(cleanup);
    }
}
