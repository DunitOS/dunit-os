//! Borrowed DUNITRD1 decoding, shared by early boot and the normal VFS loader.
//! No allocator, platform dependencies or changes to the archive format.

pub const MAGIC: [u8; 8] = *b"DUNITRD1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadError {
    MissingModule,
    Truncated,
    InvalidSignature,
    InvalidName,
    EmptyArchive,
}

impl LoadError {
    pub fn message(self) -> &'static str {
        match self {
            Self::MissingModule => "Limine did not supply the archive",
            Self::Truncated => "DUNITRD1 archive is truncated",
            Self::InvalidSignature => "module signature is invalid (expected DUNITRD1)",
            Self::InvalidName => "DUNITRD1 entry has an invalid UTF-8 name",
            Self::EmptyArchive => "DUNITRD1 archive has no files",
        }
    }
}

#[derive(Debug)]
pub struct Entry<'a> {
    pub name: &'a str,
    pub data: &'a [u8],
}

pub struct Entries<'a> {
    remaining: usize,
    bytes: &'a [u8],
}

fn u32_le(bytes: &[u8], at: usize) -> usize {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]) as usize
}

impl<'a> Entries<'a> {
    pub fn new(module: &'a [u8]) -> Result<Self, LoadError> {
        let (header, bytes) = module.split_at_checked(12).ok_or(LoadError::Truncated)?;
        if header[..8] != MAGIC {
            return Err(LoadError::InvalidSignature);
        }
        let remaining = u32_le(header, 8);
        if remaining == 0 {
            return Err(LoadError::EmptyArchive);
        }
        if remaining > bytes.len() / 8 {
            return Err(LoadError::Truncated);
        }
        Ok(Self { remaining, bytes })
    }

    fn take_entry(&mut self) -> Result<Entry<'a>, LoadError> {
        let (lengths, rest) = self.bytes.split_at_checked(8).ok_or(LoadError::Truncated)?;
        let (name, rest) = rest.split_at_checked(u32_le(lengths, 0)).ok_or(LoadError::Truncated)?;
        let (data, rest) = rest.split_at_checked(u32_le(lengths, 4)).ok_or(LoadError::Truncated)?;
        let name = core::str::from_utf8(name).map_err(|_| LoadError::InvalidName)?;
        self.bytes = rest;
        Ok(Entry { name, data })
    }
}

impl<'a> Iterator for Entries<'a> {
    type Item = Result<Entry<'a>, LoadError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.remaining == 0 {
            return None;
        }
        self.remaining -= 1;
        let result = self.take_entry();
        if result.is_err() {
            self.remaining = 0;
        }
        Some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_is_terminal_and_does_not_publish_a_partial_entry() {
        // Two declared entries, a valid first entry, then an impossible length.
        let bytes = b"DUNITRD1\x02\0\0\0\x01\0\0\0\x01\0\0\0ab\xff\xff\xff\xff\0\0\0\0";
        let mut entries = Entries::new(bytes).unwrap();
        let first = entries.next().unwrap().unwrap();
        assert_eq!((first.name, first.data), ("a", &b"b"[..]));
        assert!(matches!(entries.next(), Some(Err(LoadError::Truncated))));
        assert!(entries.next().is_none());
    }
}
