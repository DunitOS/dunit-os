//! Host-only test device. A write changes the visible image but only a successful
//! barrier (or a failed barrier with simulated completion) updates durable bytes.
//! This is an ordered, in-memory checkpoint model, not a physical media model.

use std::{
    collections::{btree_map::Entry, BTreeMap},
    ops::Range,
};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Operation {
    Read,
    Write,
    Barrier,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Fault {
    /// Transfer the specified prefix and return its length, which must be short.
    Short(usize),
    /// Transfer the specified prefix, then return an I/O error (even if full).
    IoAfter(usize),
    /// Return an I/O error before or after committing the dirty sectors.
    BarrierIo { persisted: bool },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Error {
    Geometry,
    UnalignedTransfer,
    OutOfRange,
    InvalidFault,
    Io,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Outcome {
    Transfer { bytes: usize, failed: bool },
    Barrier { persisted: bool, failed: bool },
    DiscardVolatile,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Event {
    /// `None` for discarding pending changes.
    pub operation: Option<Operation>,
    /// `None` for barriers and discards.
    pub lba: Option<u64>,
    pub requested: usize,
    pub outcome: Outcome,
}

pub(crate) struct RecoveryDevice {
    sector_size: usize,
    visible: Vec<u8>,
    durable: Vec<u8>,
    dirty: Vec<bool>,
    seen: [usize; 3],
    faults: BTreeMap<(Operation, usize), Fault>,
    trace: Vec<Event>,
}

impl RecoveryDevice {
    /// Start with a known durable image from a formatted fixture or a checkpoint.
    pub(crate) fn from_durable(sector_size: usize, image: Vec<u8>) -> Result<Self, Error> {
        if sector_size == 0 || image.is_empty() || image.len() % sector_size != 0 {
            return Err(Error::Geometry);
        }
        Ok(Self {
            sector_size,
            dirty: vec![false; image.len() / sector_size],
            visible: image.clone(),
            durable: image,
            seen: [0; 3],
            faults: BTreeMap::new(),
            trace: Vec::new(),
        })
    }

    /// Schedule the nth future valid call of this kind (1 = next). Bounds or
    /// alignment rejects do not advance the count or consume an armed fault.
    pub(crate) fn inject(
        &mut self,
        operation: Operation,
        nth: usize,
        fault: Fault,
    ) -> Result<(), Error> {
        if nth == 0
            || (operation == Operation::Barrier) != matches!(fault, Fault::BarrierIo { .. })
        {
            return Err(Error::InvalidFault);
        }
        let occurrence = self.seen[operation as usize]
            .checked_add(nth)
            .ok_or(Error::InvalidFault)?;
        match self.faults.entry((operation, occurrence)) {
            Entry::Vacant(entry) => {
                entry.insert(fault);
                Ok(())
            }
            Entry::Occupied(_) => Err(Error::InvalidFault),
        }
    }

    pub(crate) fn read(&mut self, lba: u64, out: &mut [u8]) -> Result<usize, Error> {
        let range = self.range(lba, out.len())?;
        let (bytes, failed) = self.transfer(Operation::Read, lba, out.len())?;
        out[..bytes].copy_from_slice(&self.visible[range.start..range.start + bytes]);
        if failed { Err(Error::Io) } else { Ok(bytes) }
    }

    pub(crate) fn write(&mut self, lba: u64, data: &[u8]) -> Result<usize, Error> {
        let range = self.range(lba, data.len())?;
        let (bytes, failed) = self.transfer(Operation::Write, lba, data.len())?;
        if bytes != 0 {
            let end = range.start + bytes;
            self.visible[range.start..end].copy_from_slice(&data[..bytes]);
            self.dirty[range.start / self.sector_size..end.div_ceil(self.sector_size)].fill(true);
        }
        if failed { Err(Error::Io) } else { Ok(bytes) }
    }

    pub(crate) fn barrier(&mut self) -> Result<(), Error> {
        let (persisted, failed) = match self.next_fault(Operation::Barrier) {
            None => (true, false),
            Some(Fault::BarrierIo { persisted }) => (persisted, true),
            _ => return Err(Error::InvalidFault),
        };
        if persisted {
            self.reconcile(true);
        }
        self.trace.push(Event {
            operation: Some(Operation::Barrier),
            lba: None,
            requested: 0,
            outcome: Outcome::Barrier { persisted, failed },
        });
        if failed { Err(Error::Io) } else { Ok(()) }
    }

    /// Drop bytes not committed by a barrier and clear future injected faults.
    /// Keep the trace and call counts so both sides of the reset can be checked.
    pub(crate) fn discard_volatile(&mut self) {
        self.reconcile(false);
        self.faults.clear();
        self.trace.push(Event {
            operation: None,
            lba: None,
            requested: 0,
            outcome: Outcome::DiscardVolatile,
        });
    }

    pub(crate) fn durable_bytes(&self) -> &[u8] {
        &self.durable
    }

    pub(crate) fn take_trace(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.trace)
    }

    fn range(&self, lba: u64, bytes: usize) -> Result<Range<usize>, Error> {
        if bytes == 0 || bytes % self.sector_size != 0 {
            return Err(Error::UnalignedTransfer);
        }
        let start = usize::try_from(lba)
            .ok()
            .and_then(|lba| lba.checked_mul(self.sector_size))
            .ok_or(Error::OutOfRange)?;
        let end = start
            .checked_add(bytes)
            .filter(|end| *end <= self.visible.len())
            .ok_or(Error::OutOfRange)?;
        Ok(start..end)
    }

    fn next_fault(&mut self, operation: Operation) -> Option<Fault> {
        let seen = &mut self.seen[operation as usize];
        *seen += 1;
        self.faults.remove(&(operation, *seen))
    }

    fn transfer(
        &mut self,
        operation: Operation,
        lba: u64,
        requested: usize,
    ) -> Result<(usize, bool), Error> {
        let (bytes, failed) = match self.next_fault(operation) {
            None => (requested, false),
            Some(Fault::Short(bytes)) if bytes < requested => (bytes, false),
            Some(Fault::IoAfter(bytes)) if bytes <= requested => (bytes, true),
            _ => return Err(Error::InvalidFault),
        };
        self.trace.push(Event {
            operation: Some(operation),
            lba: Some(lba),
            requested,
            outcome: Outcome::Transfer { bytes, failed },
        });
        Ok((bytes, failed))
    }

    fn reconcile(&mut self, persist: bool) {
        // Copy only touched sectors, and only the content their visible image
        // actually has. A partial write leaves the unwritten suffix in place.
        for (sector, dirty) in self.dirty.iter_mut().enumerate() {
            if !*dirty {
                continue;
            }
            let start = sector * self.sector_size;
            let end = start + self.sector_size;
            if persist {
                self.durable[start..end].copy_from_slice(&self.visible[start..end]);
            } else {
                self.visible[start..end].copy_from_slice(&self.durable[start..end]);
            }
            *dirty = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECTOR: usize = 512;

    fn device() -> RecoveryDevice {
        RecoveryDevice::from_durable(SECTOR, vec![1; 4 * SECTOR]).unwrap()
    }

    #[test]
    fn invalid_requests_do_not_consume_faults_or_write() {
        assert!(matches!(RecoveryDevice::from_durable(0, vec![1]), Err(Error::Geometry)));
        assert!(matches!(RecoveryDevice::from_durable(SECTOR, vec![]), Err(Error::Geometry)));
        assert!(matches!(RecoveryDevice::from_durable(SECTOR, vec![1]), Err(Error::Geometry)));
        let mut disk = device();
        disk.inject(Operation::Write, 1, Fault::IoAfter(0)).unwrap();
        assert_eq!(disk.write(u64::MAX, &[2; SECTOR]), Err(Error::OutOfRange));
        assert_eq!(disk.read((usize::MAX / SECTOR) as u64, &mut [0; SECTOR]), Err(Error::OutOfRange));
        assert_eq!(disk.write(3, &[2; 2 * SECTOR]), Err(Error::OutOfRange));
        assert_eq!(disk.write(0, &[2; SECTOR - 1]), Err(Error::UnalignedTransfer));
        assert_eq!(disk.read(4, &mut [0; SECTOR]), Err(Error::OutOfRange));
        assert_eq!(disk.read(0, &mut []), Err(Error::UnalignedTransfer));
        assert!(disk.take_trace().is_empty());
        assert_eq!(disk.write(3, &[2; SECTOR]), Err(Error::Io));
        disk.barrier().unwrap();
        assert_eq!(disk.durable_bytes(), &[1; 4 * SECTOR]);
    }

    #[test]
    fn discard_restores_only_uncommitted_writes() {
        let mut disk = device();
        let mut out = [0; SECTOR];
        assert_eq!(disk.write(0, &[2; SECTOR]), Ok(SECTOR));
        assert_eq!(disk.read(0, &mut out), Ok(SECTOR));
        assert_eq!(out, [2; SECTOR]);
        assert_eq!(disk.durable_bytes(), &[1; 4 * SECTOR]);
        disk.barrier().unwrap();
        disk.write(0, &[3; SECTOR]).unwrap();
        disk.write(3, &[4; SECTOR]).unwrap();
        disk.inject(Operation::Read, 1, Fault::Short(1)).unwrap();
        disk.discard_volatile();
        assert_eq!(disk.read(0, &mut out), Ok(SECTOR));
        assert_eq!(out, [2; SECTOR]);
        disk.read(3, &mut out).unwrap();
        assert_eq!(out, [1; SECTOR]);
        let mut remounted = RecoveryDevice::from_durable(SECTOR, disk.durable_bytes().to_vec()).unwrap();
        remounted.read(0, &mut out).unwrap();
        assert_eq!(out, [2; SECTOR]);
        assert!(disk.take_trace().iter().any(|e| e.outcome == Outcome::DiscardVolatile));
    }

    #[test]
    fn partial_operations_have_distinct_transfer_and_report() {
        let mut disk = device();
        let cut = SECTOR + 13;
        disk.inject(Operation::Write, 2, Fault::Short(cut)).unwrap();
        disk.inject(Operation::Read, 1, Fault::IoAfter(9)).unwrap();
        assert_eq!(disk.write(3, &[7; SECTOR]), Ok(SECTOR));
        assert_eq!(disk.write(0, &[2; 2 * SECTOR]), Ok(cut));
        let mut out = [9; 2 * SECTOR];
        assert_eq!(disk.read(0, &mut out), Err(Error::Io));
        assert_eq!(out[..9], [2; 9]);
        assert_eq!(out[9..], [9; 2 * SECTOR - 9]);
        assert_eq!(disk.read(0, &mut out), Ok(2 * SECTOR));
        assert_eq!(out[..cut], [2; SECTOR + 13]);
        assert_eq!(out[cut..], [1; SECTOR - 13]);
        assert_eq!(disk.durable_bytes(), &[1; 4 * SECTOR]);
        disk.barrier().unwrap();
        assert_eq!(&disk.durable_bytes()[..2 * SECTOR], &out);
        assert_eq!(&disk.durable_bytes()[2 * SECTOR..3 * SECTOR], &[1; SECTOR]);
        assert_eq!(&disk.durable_bytes()[3 * SECTOR..], &[7; SECTOR]);
        let events = disk.take_trace();
        assert_eq!(events[1], Event {
            operation: Some(Operation::Write), lba: Some(0), requested: 2 * SECTOR,
            outcome: Outcome::Transfer { bytes: cut, failed: false },
        });
        assert_eq!(events[2], Event {
            operation: Some(Operation::Read), lba: Some(0), requested: 2 * SECTOR,
            outcome: Outcome::Transfer { bytes: 9, failed: true },
        });
        assert!(disk.take_trace().is_empty());
    }

    #[test]
    fn failed_barrier_models_both_checkpoint_outcomes() {
        let mut disk = device();
        disk.inject(Operation::Barrier, 1, Fault::BarrierIo { persisted: false }).unwrap();
        disk.write(0, &[2; SECTOR]).unwrap();
        assert_eq!(disk.barrier(), Err(Error::Io));
        assert_eq!(disk.durable_bytes(), &[1; 4 * SECTOR]);
        disk.discard_volatile();
        let mut out = [0; SECTOR];
        disk.read(0, &mut out).unwrap();
        assert_eq!(out, [1; SECTOR]);
        disk.inject(Operation::Write, 1, Fault::IoAfter(SECTOR)).unwrap();
        disk.inject(Operation::Barrier, 1, Fault::BarrierIo { persisted: true }).unwrap();
        assert_eq!(disk.write(0, &[3; SECTOR]), Err(Error::Io));
        assert_eq!(disk.durable_bytes(), &[1; 4 * SECTOR]);
        assert_eq!(disk.barrier(), Err(Error::Io));
        disk.discard_volatile();
        disk.read(0, &mut out).unwrap();
        assert_eq!(out, [3; SECTOR]);
        assert_eq!(disk.take_trace().into_iter().filter_map(|event| match event.outcome {
            Outcome::Barrier { persisted, failed: true } => Some(persisted),
            _ => None,
        }).collect::<Vec<_>>(), vec![false, true]);
    }

    #[test]
    fn failed_barrier_keeps_dirty_bytes_available_for_retry() {
        let mut disk = device();
        disk.inject(Operation::Barrier, 1, Fault::BarrierIo { persisted: false }).unwrap();
        disk.inject(Operation::Read, 1, Fault::Short(2)).unwrap();
        disk.write(1, &[2; SECTOR]).unwrap();
        assert_eq!(disk.barrier(), Err(Error::Io));
        let mut out = [9; SECTOR];
        assert_eq!(disk.read(1, &mut out), Ok(2));
        assert_eq!(out[..2], [2; 2]);
        assert_eq!(out[2..], [9; SECTOR - 2]);
        disk.barrier().unwrap();
        disk.discard_volatile();
        assert_eq!(disk.read(1, &mut out), Ok(SECTOR));
        assert_eq!(out, [2; SECTOR]);
    }

    #[test]
    fn bad_fault_plans_do_not_touch_data() {
        let mut disk = device();
        assert_eq!(disk.inject(Operation::Write, 0, Fault::Short(1)), Err(Error::InvalidFault));
        assert_eq!(disk.inject(Operation::Barrier, 1, Fault::Short(1)), Err(Error::InvalidFault));
        disk.inject(Operation::Write, 1, Fault::Short(SECTOR)).unwrap();
        assert_eq!(disk.inject(Operation::Write, 1, Fault::IoAfter(0)), Err(Error::InvalidFault));
        assert_eq!(disk.write(0, &[2; SECTOR]), Err(Error::InvalidFault));
        disk.inject(Operation::Write, 1, Fault::IoAfter(SECTOR + 1)).unwrap();
        assert_eq!(disk.write(0, &[2; SECTOR]), Err(Error::InvalidFault));
        let mut out = [0; SECTOR];
        disk.read(0, &mut out).unwrap();
        assert_eq!(out, [1; SECTOR]);
        disk.barrier().unwrap();
        assert_eq!(disk.durable_bytes(), &[1; 4 * SECTOR]);
    }
}
