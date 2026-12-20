//! Native packed argv/env representation. The caller owns the copied bytes.
use crate::exec_limits::{MAX_ITEMS, MAX_ITEM_BYTES};
pub(super) const MAX_WIRE_BYTES: usize = 2 * MAX_ITEMS * (MAX_ITEM_BYTES + 1);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Error { TooBig, Invalid }

pub(super) fn check_shape(bytes: usize, argc: usize, envc: usize) -> Result<(), Error> {
    if argc > MAX_ITEMS || envc > MAX_ITEMS || bytes > MAX_WIRE_BYTES {
        return Err(Error::TooBig);
    }
    if argc == 0 || bytes < argc + envc {
        return Err(Error::Invalid);
    }
    Ok(())
}

pub(super) struct Args<'a> {
    values: [&'a [u8]; 2 * MAX_ITEMS],
    argc: usize,
    total: usize,
}

impl<'a> Args<'a> {
    pub(super) fn parse(bytes: &'a [u8], argc: usize, envc: usize) -> Result<Self, Error> {
        check_shape(bytes.len(), argc, envc)?;
        let total = argc + envc;
        let mut values = [&[][..]; 2 * MAX_ITEMS];
        let mut pieces = bytes.split_inclusive(|byte| *byte == 0);
        for value in &mut values[..total] {
            let item = pieces.next().ok_or(Error::Invalid)?.strip_suffix(&[0]).ok_or(Error::Invalid)?;
            if item.len() > MAX_ITEM_BYTES {
                return Err(Error::TooBig);
            }
            *value = item;
        }
        if pieces.next().is_some() {
            return Err(Error::Invalid);
        }
        Ok(Self { values, argc, total })
    }

    pub(super) fn argv(&self) -> &[&[u8]] { &self.values[..self.argc] }
    pub(super) fn envp(&self) -> &[&[u8]] { &self.values[self.argc..self.total] }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_empty_and_non_utf8_arguments_keep_exact_bytes() {
        let args = Args::parse(b"app\0\0\xff\0V=value\0\0", 3, 2).unwrap();
        assert_eq!(args.argv(), &[b"app".as_slice(), b"", b"\xff"]);
        assert_eq!(args.envp(), &[b"V=value".as_slice(), b""]);
    }

    #[test]
    fn rejects_uncounted_missing_or_unterminated_strings() {
        assert!(Args::parse(b"app\0extra", 1, 0).is_err());
        assert!(Args::parse(b"app\0extra\0", 1, 0).is_err());
        assert!(Args::parse(b"app\0", 2, 0).is_err());
        assert!(Args::parse(b"app", 1, 0).is_err());
        assert!(Args::parse(b"\0", 0, 1).is_err());
    }

    #[test]
    fn exact_boundary_is_accepted_and_larger_counts_are_refused() {
        let mut max = [b'x'; MAX_WIRE_BYTES];
        for i in (MAX_ITEM_BYTES..max.len()).step_by(MAX_ITEM_BYTES + 1) {
            max[i] = 0;
        }
        assert!(Args::parse(&max, MAX_ITEMS, MAX_ITEMS).is_ok());
        assert_eq!(check_shape(MAX_WIRE_BYTES + 1, 1, 0), Err(Error::TooBig));
        assert_eq!(check_shape(1, usize::MAX, usize::MAX), Err(Error::TooBig));
        max[MAX_ITEM_BYTES] = b'x';
        assert_eq!(Args::parse(&max, 1, 0).err(), Some(Error::TooBig));
    }
}
