//! Typothek core: font parsing, the library database, scanning and the
//! in-memory snapshot the UI filters on. No UI code lives here.

pub mod activate;
pub mod db;
pub mod facets;
pub mod index;
pub mod license;
pub mod user;
pub mod parse;
pub mod scan;
pub mod snapshot;
pub mod watch;

use std::fmt;

#[derive(Debug)]
pub enum Error {
    Db(rusqlite::Error),
    Io(std::io::Error),
    Watch(notify::Error),
    Other(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Db(e) => write!(f, "database: {e}"),
            Error::Io(e) => write!(f, "file system: {e}"),
            Error::Watch(e) => write!(f, "file watcher: {e}"),
            Error::Other(s) => f.write_str(s),
        }
    }
}

impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Error::Db(e)
    }
}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}
impl From<notify::Error> for Error {
    fn from(e: notify::Error) -> Self {
        Error::Watch(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

pub(crate) fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
