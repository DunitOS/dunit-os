//! Read-only identity of a possible installed Dunit System partition.
//!
//! The match uses the Limine kernel file's GPT disk and partition UUIDs. A
//! match describes topology, not a verified filesystem, trusted payload, or
//! authority to mount or write. The candidate is consumed by the opt-in
//! installed path only; the default initrd and /persist paths are unchanged.

use super::{gpt, policy};
use crate::drivers::block::BlockDeviceInfo;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct BootGptIdentity {
    pub(crate) disk_guid: [u8; 16],
    pub(crate) partition_guid: [u8; 16],
}

pub(crate) struct SystemPartition {
    pub(crate) device: BlockDeviceInfo,
    pub(crate) partition: gpt::Partition,
    pub(crate) data: Result<gpt::Partition, SelectionError>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SelectionError {
    MissingIdentity,
    DiskNotFound,
    AmbiguousDisk,
    PartitionNotOnDisk,
    PartitionOnAnotherDisk,
    PartitionNotEsp,
    SystemNotFound,
    AmbiguousSystem,
    DataNotFound,
    AmbiguousData,
}

impl SelectionError {
    pub(crate) const fn reason(self) -> &'static str {
        match self {
            Self::MissingIdentity => "no-boot-gpt",
            Self::DiskNotFound => "disk-not-found",
            Self::AmbiguousDisk => "ambiguous-disk",
            Self::PartitionNotOnDisk => "partition-not-on-disk",
            Self::PartitionOnAnotherDisk => "partition-on-another-disk",
            Self::PartitionNotEsp => "partition-not-esp",
            Self::SystemNotFound => "system-not-found",
            Self::AmbiguousSystem => "ambiguous-system",
            Self::DataNotFound => "data-not-found",
            Self::AmbiguousData => "ambiguous-data",
        }
    }
}

pub(crate) fn select(
    identity: Option<BootGptIdentity>,
    devices: impl IntoIterator<Item = BlockDeviceInfo>,
) -> Result<SystemPartition, SelectionError> {
    let identity = identity.ok_or(SelectionError::MissingIdentity)?;
    if identity.disk_guid == [0; 16] || identity.partition_guid == [0; 16] {
        return Err(SelectionError::MissingIdentity);
    }

    let mut matched_disk = None;
    let mut partition_on_another_disk = false;
    for device in devices {
        // Only valid primary GPTs yield evidence. Do not recover from a backup
        // or guess from partition labels, bus order, MBR, or superblocks.
        let Ok(table) = gpt::read(device) else {
            continue;
        };
        if table.disk_guid != identity.disk_guid {
            partition_on_another_disk |= table
                .partitions
                .iter()
                .flatten()
                .any(|partition| partition.unique_guid == identity.partition_guid);
            continue;
        }
        if matched_disk.is_some() {
            return Err(SelectionError::AmbiguousDisk);
        }
        matched_disk = Some(
            on_boot_disk(&table, identity.partition_guid).map(|partition| SystemPartition {
                device,
                partition,
                data: select_data(&table),
            }),
        );
    }

    let candidate = matched_disk.ok_or(SelectionError::DiskNotFound)?;
    if partition_on_another_disk {
        return Err(SelectionError::PartitionOnAnotherDisk);
    }
    candidate
}

fn on_boot_disk(
    table: &gpt::Table,
    boot_partition_guid: [u8; 16],
) -> Result<gpt::Partition, SelectionError> {
    let boot_partition = table
        .partitions
        .iter()
        .flatten()
        .find(|partition| partition.unique_guid == boot_partition_guid)
        .ok_or(SelectionError::PartitionNotOnDisk)?;
    if policy::classify(&boot_partition.type_guid) != policy::PartitionKind::Esp {
        return Err(SelectionError::PartitionNotEsp);
    }

    let mut systems = table
        .partitions
        .iter()
        .flatten()
        .filter(|partition| {
            policy::classify(&partition.type_guid) == policy::PartitionKind::DunitSystem
        });
    let system = systems
        .next()
        .copied()
        .ok_or(SelectionError::SystemNotFound)?;
    if systems.next().is_some() {
        return Err(SelectionError::AmbiguousSystem);
    }
    Ok(system)
}


fn select_data(table: &gpt::Table) -> Result<gpt::Partition, SelectionError> {
    let mut parts = table.partitions.iter().flatten().filter(|partition| {
        policy::classify(&partition.type_guid) == policy::PartitionKind::DunitData
    });
    let data = parts.next().copied().ok_or(SelectionError::DataNotFound)?;
    if parts.next().is_some() {
        return Err(SelectionError::AmbiguousData);
    }
    Ok(data)
}
