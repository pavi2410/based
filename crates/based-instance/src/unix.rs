//! A Unix socket in a folder only this user can enter.

use std::fs::{self, DirBuilder, Permissions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

use tokio::net::{UnixListener, UnixStream};

/// Short, because the whole path has to fit in about 100 bytes.
fn socket(dir: &Path) -> PathBuf {
    dir.join("socket")
}

pub fn create_dir(dir: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    // It may be there already, with other permissions.
    fs::set_permissions(dir, Permissions::from_mode(0o700))
}

pub struct Endpoint(UnixListener);

impl Endpoint {
    /// Call with the lock held: it replaces what a crashed copy left behind.
    pub fn bind(dir: &Path) -> io::Result<Self> {
        let path = socket(dir);
        match fs::remove_file(&path) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
            _ => {}
        }
        UnixListener::bind(path).map(Self)
    }

    pub async fn accept(&mut self) -> io::Result<UnixStream> {
        self.0.accept().await.map(|(stream, _)| stream)
    }
}

pub async fn connect(dir: &Path) -> io::Result<UnixStream> {
    UnixStream::connect(socket(dir)).await
}
