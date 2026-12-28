//! Telling a SQLite database file from anything else before opening it.

use std::error::Error;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

/// The first bytes of every SQLite 3 database that has content.
const HEADER: &[u8; 16] = b"SQLite format 3\0";

/// Why a path can't be opened as a SQLite database.
#[derive(Debug)]
pub enum DatabaseFileError {
    Missing(PathBuf),
    /// A folder, socket or device.
    NotAFile(PathBuf),
    NotSqlite(PathBuf),
    Unreadable(PathBuf, io::Error),
}

impl fmt::Display for DatabaseFileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(path) => write!(f, "{} does not exist.", path.display()),
            Self::NotAFile(path) => write!(f, "{} is not a file.", path.display()),
            Self::NotSqlite(path) => write!(f, "{} is not a SQLite database.", path.display()),
            Self::Unreadable(path, err) => write!(f, "Can't read {}: {err}", path.display()),
        }
    }
}

impl Error for DatabaseFileError {}

/// Check that `path` is an existing SQLite database and return its canonical path.
/// An empty file counts: it is a database with nothing in it yet.
///
/// Opening a missing path would create it (see [`crate::sqlite_connect_options`]),
/// so check paths that come from outside the app first.
pub fn check_database_file(path: &Path) -> Result<PathBuf, DatabaseFileError> {
    let read_error = |err: io::Error| match err.kind() {
        io::ErrorKind::NotFound => DatabaseFileError::Missing(path.to_path_buf()),
        _ => DatabaseFileError::Unreadable(path.to_path_buf(), err),
    };
    // Before opening it: opening a pipe would block.
    if !fs::metadata(path).map_err(read_error)?.is_file() {
        return Err(DatabaseFileError::NotAFile(path.to_path_buf()));
    }
    let mut start = Vec::with_capacity(HEADER.len());
    File::open(path)
        .and_then(|file| file.take(HEADER.len() as u64).read_to_end(&mut start))
        .map_err(read_error)?;
    if !start.is_empty() && start != HEADER {
        return Err(DatabaseFileError::NotSqlite(path.to_path_buf()));
    }
    fs::canonicalize(path).map_err(read_error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};

    #[tokio::test]
    async fn accepts_a_real_database() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.db");
        let options = SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true);
        let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
        sqlx::query("CREATE TABLE t (x)")
            .execute(&mut conn)
            .await
            .unwrap();
        conn.close().await.unwrap();
        assert_eq!(
            check_database_file(&path).unwrap(),
            fs::canonicalize(&path).unwrap()
        );
    }

    #[test]
    fn accepts_an_empty_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("empty.db");
        fs::write(&path, b"").unwrap();
        assert!(check_database_file(&path).is_ok());
    }

    #[test]
    fn rejects_other_files_and_folders() {
        let dir = tempfile::tempdir().unwrap();
        let text = dir.path().join("notes.db");
        for content in ["not a database, just some text", "short"] {
            fs::write(&text, content).unwrap();
            assert!(matches!(
                check_database_file(&text),
                Err(DatabaseFileError::NotSqlite(_))
            ));
        }
        assert!(matches!(
            check_database_file(dir.path()),
            Err(DatabaseFileError::NotAFile(_))
        ));
    }

    #[test]
    fn a_missing_file_is_reported_and_not_created() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("typo.db");
        assert!(matches!(
            check_database_file(&path),
            Err(DatabaseFileError::Missing(_))
        ));
        assert!(!path.exists());
    }
}
