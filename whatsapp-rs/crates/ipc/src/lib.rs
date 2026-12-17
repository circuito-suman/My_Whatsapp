//! Single-instance Unix domain socket IPC guard with `SO_PEERCRED` peer UID verification.

#![deny(unsafe_op_in_unsafe_fn)]
#![warn(clippy::pedantic)]

use rustix::net::sockopt;
use rustix::process::geteuid;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;
use thiserror::Error;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;

/// Maximum IPC message payload accepted over the single-instance socket.
const MAX_IPC_MSG_BYTES: usize = 64;

/// Default IPC command sent by secondary launches to raise the primary window.
pub const CMD_SHOW: &[u8] = b"SHOW\n";

/// Errors returned by `whatsapp-ipc`.
#[derive(Debug, Error)]
pub enum IpcError {
    /// Underlying socket or filesystem I/O failure.
    #[error("IPC I/O error at {path:?}: {source}")]
    Io {
        /// Socket path associated with the error, if any.
        path: Option<PathBuf>,
        /// Underlying OS error.
        #[source]
        source: std::io::Error,
    },

    /// `SO_PEERCRED` inspection failed.
    #[error("failed to verify peer credentials: {0}")]
    PeerCred(#[from] rustix::io::Errno),

    /// Connecting peer UID did not match current effective UID.
    #[error("rejected IPC connection from unauthorized UID {actual} (expected {expected})")]
    UnauthorizedPeer {
        /// Peer UID reported by kernel `SO_PEERCRED`.
        actual: u32,
        /// Current effective UID.
        expected: u32,
    },
}

/// Commands delivered from secondary instances to the primary window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstanceCommand {
    /// Raise and focus the existing primary window.
    Show,
}

/// Returns the default per-user Unix socket path under `$XDG_RUNTIME_DIR`
/// (or `/tmp/whatsapp_desktop_<uid>_ipc.sock` when unset).
#[must_use]
pub fn default_socket_path() -> PathBuf {
    let uid = geteuid().as_raw();
    if let Ok(runtime_dir) = std::env::var("XDG_RUNTIME_DIR")
        && !runtime_dir.is_empty()
    {
        return PathBuf::from(runtime_dir).join("whatsapp_desktop_instance_ipc.sock");
    }
    PathBuf::from(format!("/tmp/whatsapp_desktop_{uid}_ipc.sock"))
}

/// Checks if a primary instance is already listening at `socket_path` and, if so,
/// sends `"SHOW\n"` and returns `Ok(true)`. Returns `Ok(false)` if no active
/// primary instance is reachable.
///
/// # Errors
///
/// Returns `IpcError::Io` if writing to an active connection fails.
pub async fn try_notify_existing_instance(socket_path: &Path) -> Result<bool, IpcError> {
    let Ok(Ok(mut stream)) =
        tokio::time::timeout(Duration::from_millis(500), UnixStream::connect(socket_path)).await
    else {
        return Ok(false);
    };

    // Verify the server itself is owned by our UID via SO_PEERCRED before sending.
    let cred = sockopt::socket_peercred(&stream)?;
    let my_uid = geteuid().as_raw();
    if cred.uid.as_raw() != my_uid {
        return Err(IpcError::UnauthorizedPeer {
            actual: cred.uid.as_raw(),
            expected: my_uid,
        });
    }

    stream
        .write_all(CMD_SHOW)
        .await
        .map_err(|source| IpcError::Io {
            path: Some(socket_path.to_path_buf()),
            source,
        })?;
    stream.flush().await.map_err(|source| IpcError::Io {
        path: Some(socket_path.to_path_buf()),
        source,
    })?;
    Ok(true)
}

/// Primary-instance Unix socket server that validates `SO_PEERCRED` and emits
/// `InstanceCommand` notifications.
pub struct SingleInstanceServer {
    socket_path: PathBuf,
    listener: UnixListener,
}

impl SingleInstanceServer {
    /// Binds a single-instance Unix socket at `socket_path`, removing any stale
    /// socket file and enforcing strict `0600` permissions.
    ///
    /// # Errors
    ///
    /// Returns `IpcError::Io` if binding or setting `0600` permissions fails.
    pub fn bind(socket_path: PathBuf) -> Result<Self, IpcError> {
        if let Some(parent) = socket_path.parent() {
            fs::create_dir_all(parent).map_err(|source| IpcError::Io {
                path: Some(parent.to_path_buf()),
                source,
            })?;
        }
        if socket_path.exists() {
            let _ = fs::remove_file(&socket_path);
        }

        let listener = UnixListener::bind(&socket_path).map_err(|source| IpcError::Io {
            path: Some(socket_path.clone()),
            source,
        })?;

        fs::set_permissions(&socket_path, fs::Permissions::from_mode(0o600)).map_err(|source| {
            IpcError::Io {
                path: Some(socket_path.clone()),
                source,
            }
        })?;

        Ok(Self {
            socket_path,
            listener,
        })
    }

    /// Accepts one incoming peer connection, validates `SO_PEERCRED` UID parity,
    /// parses the bounded command, and returns `Some(InstanceCommand::Show)` when
    /// a valid `"SHOW"` command is received.
    ///
    /// # Errors
    ///
    /// Returns `IpcError` on accept failure, `SO_PEERCRED` failure, or unauthorized UID.
    pub async fn accept_one(&self) -> Result<Option<InstanceCommand>, IpcError> {
        let (mut stream, _) = self
            .listener
            .accept()
            .await
            .map_err(|source| IpcError::Io {
                path: Some(self.socket_path.clone()),
                source,
            })?;

        let cred = sockopt::socket_peercred(&stream)?;
        let expected_uid = geteuid().as_raw();
        if cred.uid.as_raw() != expected_uid {
            return Err(IpcError::UnauthorizedPeer {
                actual: cred.uid.as_raw(),
                expected: expected_uid,
            });
        }

        let mut buf = [0_u8; MAX_IPC_MSG_BYTES];
        let n = match tokio::time::timeout(Duration::from_millis(500), stream.read(&mut buf)).await
        {
            Ok(Ok(n)) => n,
            Ok(Err(source)) => {
                return Err(IpcError::Io {
                    path: Some(self.socket_path.clone()),
                    source,
                });
            }
            Err(_) => return Ok(None),
        };

        if buf[..n].starts_with(b"SHOW") {
            Ok(Some(InstanceCommand::Show))
        } else {
            Ok(None)
        }
    }

    /// Spawns a background accept loop forwarding valid `InstanceCommand` values to `tx`.
    #[must_use]
    pub fn spawn_loop(
        self,
        tx: mpsc::UnboundedSender<InstanceCommand>,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            loop {
                match self.accept_one().await {
                    Ok(Some(cmd)) => {
                        if tx.send(cmd).is_err() {
                            break;
                        }
                    }
                    Ok(None) => {}
                    Err(_) => {
                        // Brief yield on transient accept/auth errors to avoid hot loops
                        tokio::time::sleep(Duration::from_millis(25)).await;
                    }
                }
            }
        })
    }

    /// Returns the bound Unix socket path.
    #[must_use]
    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }
}

impl Drop for SingleInstanceServer {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.socket_path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn single_instance_handshake_delivers_show_command_and_sets_0600() {
        let dir = tempfile::tempdir().expect("tempdir");
        let sock = dir.path().join("instance.sock");

        let server = SingleInstanceServer::bind(sock.clone()).expect("bind");
        let mode = fs::metadata(&sock).expect("meta").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);

        let (tx, mut rx) = mpsc::unbounded_channel();
        let handle = server.spawn_loop(tx);

        let notified = try_notify_existing_instance(&sock).await.expect("notify");
        assert!(notified);

        let cmd = tokio::time::timeout(Duration::from_secs(1), rx.recv())
            .await
            .expect("timeout")
            .expect("channel open");
        assert_eq!(cmd, InstanceCommand::Show);

        handle.abort();
    }
}
