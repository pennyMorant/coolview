//! Single-instance Unix Domain Socket IPC for `--toggle` window activation
//! (ideal for Wayland compositor global shortcuts like `Ctrl+Shift+Esc`).

use std::path::{Path, PathBuf};
use std::sync::Arc;

#[cfg(unix)]
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
#[cfg(unix)]
use std::os::unix::net::UnixStream as StdUnixStream;
#[cfg(unix)]
use std::time::Duration;

#[cfg(unix)]
use tokio::io::{AsyncBufReadExt, BufReader};
#[cfg(unix)]
use tokio::net::UnixListener;

/// Resolve the IPC socket path: `$XDG_RUNTIME_DIR/coolview.sock`,
/// falling back to `/tmp/coolview-<uid>.sock`.
pub fn socket_path() -> PathBuf {
    if let Some(runtime_dir) = std::env::var_os("XDG_RUNTIME_DIR")
        && !runtime_dir.is_empty()
    {
        return PathBuf::from(runtime_dir).join("coolview.sock");
    }

    let uid_suffix = current_uid_string();
    PathBuf::from(format!("/tmp/coolview-{uid_suffix}.sock"))
}

fn current_uid_string() -> String {
    #[cfg(unix)]
    {
        if let Some(home) = dirs::home_dir()
            && let Ok(meta) = std::fs::metadata(home)
        {
            return meta.uid().to_string();
        }
    }
    std::env::var("USER")
        .or_else(|_| std::env::var("LOGNAME"))
        .unwrap_or_else(|_| "user".to_string())
}

/// Attempt to connect to an already-running Coolview instance and send `toggle\n`.
/// Returns `true` if the command was delivered to a live instance.
pub fn try_send_toggle() -> bool {
    try_send_toggle_at(&socket_path())
}

/// Attempt to send `toggle\n` to a specific Unix Domain Socket path.
pub fn try_send_toggle_at(path: &Path) -> bool {
    #[cfg(unix)]
    {
        let Ok(mut stream) = StdUnixStream::connect(path) else {
            return false;
        };
        let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
        if stream.write_all(b"toggle\n").is_err() {
            return false;
        }
        let _ = stream.flush();
        true
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        false
    }
}

/// Bind the default Coolview Unix Domain Socket (cleaning up stale socket files if needed)
/// and spawn a background Tokio listener that invokes `on_toggle` on each `toggle` command.
pub fn spawn_toggle_listener(
    on_toggle: Arc<dyn Fn() + Send + Sync>,
) -> std::io::Result<tokio::task::JoinHandle<()>> {
    spawn_toggle_listener_at(socket_path(), on_toggle)
}

/// Bind a specific Unix Domain Socket path and spawn the toggle listener task.
pub fn spawn_toggle_listener_at(
    path: PathBuf,
    on_toggle: Arc<dyn Fn() + Send + Sync>,
) -> std::io::Result<tokio::task::JoinHandle<()>> {
    #[cfg(unix)]
    {
        if path.exists() {
            // Check if a live instance is still listening before removing the socket file.
            if StdUnixStream::connect(&path).is_ok() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::AddrInUse,
                    format!(
                        "another Coolview instance is already listening on {}",
                        path.display()
                    ),
                ));
            }
            if let Err(err) = std::fs::remove_file(&path) {
                tracing::warn!(
                    path = %path.display(),
                    "failed to remove stale coolview socket: {err}"
                );
            }
        }

        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }

        let listener = UnixListener::bind(&path)?;
        tracing::info!(path = %path.display(), "coolview single-instance IPC socket bound");

        let handle = tokio::spawn(async move {
            loop {
                match listener.accept().await {
                    Ok((stream, _addr)) => {
                        let callback = Arc::clone(&on_toggle);
                        tokio::spawn(async move {
                            let mut reader = BufReader::new(stream);
                            let mut line = String::new();
                            while let Ok(bytes) = reader.read_line(&mut line).await {
                                if bytes == 0 {
                                    break;
                                }
                                if line.trim().eq_ignore_ascii_case("toggle") {
                                    callback();
                                }
                                line.clear();
                            }
                        });
                    }
                    Err(err) => {
                        tracing::warn!("single-instance IPC accept error: {err}");
                        break;
                    }
                }
            }
        });

        Ok(handle)
    }
    #[cfg(not(unix))]
    {
        let _ = (path, on_toggle);
        Ok(tokio::spawn(async {}))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[tokio::test]
    async fn toggle_ipc_round_trip() {
        let sock = PathBuf::from(format!(
            "/tmp/coolview-ipc-test-{}.sock",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&sock);

        let hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = Arc::clone(&hits);

        let handle = spawn_toggle_listener_at(
            sock.clone(),
            Arc::new(move || {
                hits_clone.fetch_add(1, Ordering::SeqCst);
            }),
        )
        .expect("listener should bind");

        assert!(try_send_toggle_at(&sock));

        for _ in 0..100 {
            if hits.load(Ordering::SeqCst) > 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        assert_eq!(hits.load(Ordering::SeqCst), 1);

        handle.abort();
        let _ = std::fs::remove_file(&sock);
    }
}
