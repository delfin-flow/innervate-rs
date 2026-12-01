//! Fs contract (R12): the file-system surface the `fs.*` tools execute through (note 04).

use std::future::Future;
use std::pin::Pin;

use crate::domain::error::Error;

/// A minimal, statically-checkable view of a path (what `fs.stat` returns).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsStat {
    pub exists: bool,
    pub is_file: bool,
    pub is_dir: bool,
    pub size_bytes: u64,
}

/// The file-system operations the narrow `fs.*` tools (R12) run against. Note 04 adds the
/// concrete tools and the facade; this fixes the seam so policy and confinement can wrap
/// the same contract.
pub trait Fs: Send + Sync {
    /// `fs.read`
    fn read<'a>(
        &'a self,
        path: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<u8>, Error>> + Send + 'a>>;
    /// `fs.write` / `fs.write_tmp`
    fn write<'a>(
        &'a self,
        path: &'a str,
        data: &'a [u8],
    ) -> Pin<Box<dyn Future<Output = Result<(), Error>> + Send + 'a>>;
    /// `fs.list`
    fn list<'a>(
        &'a self,
        path: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<String>, Error>> + Send + 'a>>;
    /// `fs.stat`
    fn stat<'a>(
        &'a self,
        path: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<FsStat, Error>> + Send + 'a>>;
}
