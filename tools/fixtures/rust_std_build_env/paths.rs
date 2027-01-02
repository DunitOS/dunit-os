//! Dunit build-path conventions. Parsing a path list does not grant execution
//! authority or add the current directory to the program search policy.
use crate::ffi::{OsStr, OsString};
use crate::path::{Path, PathBuf};
use crate::{env, fmt, iter};

const SEPARATOR: char = ':';

pub struct SplitPathsRef<'a> {
    remaining: Option<&'a OsStr>,
}

impl<'a> Iterator for SplitPathsRef<'a> {
    type Item = &'a Path;

    fn next(&mut self) -> Option<Self::Item> {
        let value = self.remaining.take()?;
        let pos = value.as_encoded_bytes().iter().position(|&b| b == SEPARATOR as u8);
        let part = match pos {
            // ASCII separators are always valid OsStr encoding boundaries.
            Some(i) => {
                self.remaining = Some(value.slice_encoded_bytes(i + 1..));
                value.slice_encoded_bytes(..i)
            }
            None => value,
        };
        Some(Path::new(part))
    }
}

pub fn split_paths_ref(value: &OsStr) -> Option<SplitPathsRef<'_>> {
    Some(SplitPathsRef { remaining: Some(value) })
}

pub type SplitPaths<'a> = iter::Map<SplitPathsRef<'a>, fn(&Path) -> PathBuf>;

pub fn split_paths(value: &OsStr) -> SplitPaths<'_> {
    SplitPathsRef { remaining: Some(value) }.map(Path::to_path_buf)
}

#[derive(Debug)]
pub struct JoinPathsError;

impl fmt::Display for JoinPathsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "path segment contains separator `{SEPARATOR}`")
    }
}

impl crate::error::Error for JoinPathsError {}

pub fn join_paths<I, T>(paths: I) -> Result<OsString, JoinPathsError>
where
    I: Iterator<Item = T>,
    T: AsRef<OsStr>,
{
    let mut list = OsString::new();
    for (index, item) in paths.enumerate() {
        let path = item.as_ref();
        if path.as_encoded_bytes().contains(&(SEPARATOR as u8)) {
            return Err(JoinPathsError);
        }
        if index != 0 {
            list.push(":");
        }
        list.push(path);
    }
    Ok(list)
}

pub fn temp_dir() -> PathBuf {
    // Match Dunit musl's P_tmpdir. The caller must still securely create its
    // own file; the environment value is neither validated nor trusted here.
    env::var_os("TMPDIR")
        .filter(|path| !path.is_empty())
        .map_or_else(|| PathBuf::from("/tmp"), PathBuf::from)
}

pub fn home_dir() -> Option<PathBuf> {
    // The Dunit session supplies HOME. No host passwd or made-up user path.
    env::var_os("HOME").filter(|home| !home.is_empty()).map(PathBuf::from)
}
