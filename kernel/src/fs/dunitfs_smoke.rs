//! Legacy v2 recovery checks on the explicitly selected boot-smoke image.

use alloc::format;

use super::{metadata::{read_slot, reserve_slot, write_slot}, wire::SuperBlock, *};

// ====================================================================
// Boot smoke self-test (feature `boot-smoke-tests`): проверяет оба
// acceptance-критерия item 4 — (1) create/write/fsync/reboot/read и
// (2) восстановление после прерванного обновления метаданных. Запускается
// из drivers::init ПЕРЕД auto_mount на отдельном экземпляре ФС, который
// полностью отбрасывается до монтирования /persist (нет двух писателей).
// Деструктивный тест и переформатирование выполняются только на первой
// загрузке (sentinel отсутствует), чтобы persist переживал перезагрузку
// при повторном использовании того же диска.
// ====================================================================
#[cfg(feature = "boot-smoke-tests")]
const SMOKE_PAYLOAD: &str = "DUNIT-PERSIST-V2";
#[cfg(feature = "boot-smoke-tests")]
const SMOKE_SENTINEL: &str = "smoke_persist";

#[cfg(feature = "boot-smoke-tests")]
fn smoke_write_flags() -> OpenFlags {
    OpenFlags::from_bits(
        OpenFlags::READ.bits()
            | OpenFlags::WRITE.bits()
            | OpenFlags::CREATE.bits()
            | OpenFlags::TRUNC.bits(),
    )
}

#[cfg(feature = "boot-smoke-tests")]
fn smoke_append_flags() -> OpenFlags {
    OpenFlags::from_bits(OpenFlags::WRITE.bits() | OpenFlags::APPEND.bits())
}

#[cfg(feature = "boot-smoke-tests")]
fn write_whole(fs: &mut DunitFs, path: &str, data: &[u8]) -> Result<()> {
    let handle = fs.open(path, smoke_write_flags())?;
    fs.write(handle, data)?;
    fs.close(handle)?; // close → commit
    Ok(())
}

#[cfg(feature = "boot-smoke-tests")]
fn read_whole(fs: &mut DunitFs, path: &str) -> Result<String> {
    let handle = fs.open(path, OpenFlags::READ)?;
    let mut out: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 128];
    loop {
        let read = fs.read(handle, &mut chunk)?;
        if read == 0 {
            break;
        }
        out.extend_from_slice(&chunk[..read]);
    }
    fs.close(handle)?;
    String::from_utf8(out).map_err(|_| VfsError::IoError)
}

#[cfg(feature = "boot-smoke-tests")]
impl DunitFs {
    /// Симулирует прерванный коммит метаданных: сериализует отложенный образ и
    /// его CRC как настоящий `commit`, пишет его в НЕактивный слот, но затем
    /// портит ПОСЛЕДНИЙ блок слота (как при потере питания на последнем секторе
    /// записи слота). После этого публикует валидный primary-суперблок (gen+1),
    /// объявляющий CRC ЦЕЛОГО образа; backup остаётся на прошлом поколении.
    /// Экземпляр затем отбрасывается без `commit` (у `DunitFs` нет `Drop`),
    /// поэтому на диске: разорванный primary + целый backup. Загрузчик обязан
    /// отвергнуть primary по несовпадению CRC и восстановить прошлое поколение
    /// из backup. Порча последнего блока гарантирует несовпадение CRC
    /// независимо от геометрии и прежнего содержимого слота.
    fn commit_torn_for_test(&mut self) -> Result<()> {
        self.refresh_node_table();
        let slot_crc = crc32(&self.slot_image);
        let inactive = 1 - self.active_slot;
        write_slot(
            self.device,
            self.partition_start,
            &self.geom,
            inactive,
            &self.slot_image,
        )
        .map_err(|_| VfsError::IoError)?;

        // Прерываем запись на последнем секторе слота: инвертируем его байты,
        // так что содержимое слота на диске заведомо отличается от CRC, который
        // объявит суперблок.
        let last = self.geom.slot_blocks - 1;
        let offset = (last * BLOCK_SIZE as u64) as usize;
        let mut torn = [0u8; BLOCK_SIZE];
        for (dst, src) in torn.iter_mut().zip(&self.slot_image[offset..offset + BLOCK_SIZE]) {
            *dst = !*src;
        }
        self.write_raw(self.geom.slot_start(inactive) + last, &torn)?;

        let sb = SuperBlock {
            generation: self.generation + 1,
            active_slot: inactive,
            slot_crc,
            geom: self.geom,
        };
        let mut block = [0u8; BLOCK_SIZE];
        sb.encode(&mut block);
        self.write_raw(PRIMARY_SB, &block)?;
        Ok(())
    }
}
#[cfg(feature = "boot-smoke-tests")]
fn run_recovery_test(device: BlockDeviceInfo, start: u64, blocks: u64) {
    if format(device, start, blocks).is_err() {
        crate::serial_write("[DUNITFS-V2] recovery format FAIL\r\n");
        return;
    }
    crate::serial_write("[DUNITFS-V2] format ok\r\n");

    let gen_before;
    {
        let Ok(mut fs) = DunitFs::load(device, start, blocks) else {
            crate::serial_write("[DUNITFS-V2] recovery load FAIL\r\n");
            return;
        };
        if write_whole(&mut fs, "keep", b"durable-A").is_err() {
            crate::serial_write("[DUNITFS-V2] recovery seed FAIL\r\n");
            return;
        }
        gen_before = fs.generation;
        // Отложенное изменение метаданных: дописываем в "keep" данные, выделяя
        // новый блок (size/extents/bitmap/mtime становятся dirty), и рвём коммит,
        // НЕ закрывая файл (close иначе зафиксировал бы метаданные).
        let staged = fs
            .open("keep", smoke_append_flags())
            .and_then(|handle| fs.write(handle, &[0x42u8; 600]).map(|_| ()))
            .and_then(|_| fs.commit_torn_for_test());
        if staged.is_err() {
            crate::serial_write("[DUNITFS-V2] recovery torn-stage FAIL\r\n");
            return;
        }
        // fs отбрасывается без commit → разорванный primary + целый backup.
    }

    match DunitFs::load(device, start, blocks) {
        Ok(mut fs) => {
            let recovered = fs.generation;
            let content = read_whole(&mut fs, "keep").unwrap_or_default();
            if recovered == gen_before && content == "durable-A" {
                crate::serial_write(&format!(
                    "[DUNITFS-V2] torn-commit recovered gen={} content={}\r\n",
                    recovered, content
                ));
            } else {
                crate::serial_write(&format!(
                    "[DUNITFS-V2] torn-commit recovery FAIL gen={} expected={} content={}\r\n",
                    recovered, gen_before, content
                ));
            }
        }
        Err(_) => crate::serial_write("[DUNITFS-V2] torn-commit recovery load FAIL\r\n"),
    }
}
/// Портит запись узла на диске так, чтобы воспроизвести DEGRADED, а не
/// Unrecoverable: ломает self-CRC целевого узла, но ПЕРЕСЧИТЫВАЕТ slot_crc под
/// порчу и переиздаёт оба суперблока (то же поколение/слот). Итог: slot-CRC
/// проходит (слот физически цел) ⇒ строгий `from_slot` падает на self-CRC узла
/// ⇒ `load()` поднимает read-only degraded mount, отбросив только битый узел.
#[cfg(feature = "boot-smoke-tests")]
fn corrupt_node_on_disk(
    device: BlockDeviceInfo,
    start: u64,
    blocks: u64,
    node_index: usize,
) -> Result<()> {
    let geom = Geometry::derive(blocks, Version::V2).ok_or(VfsError::IoError)?;
    let mut block = [0u8; BLOCK_SIZE];
    read_partition_block(device, start, blocks, PRIMARY_SB, &mut block)
        .map_err(|_| VfsError::IoError)?;
    let sb = SuperBlock::decode(&block, blocks).ok_or(VfsError::IoError)?;
    let mut slot_image = Vec::new();
    reserve_slot(&mut slot_image, &geom).map_err(|_| VfsError::IoError)?;
    read_slot(device, start, &geom, sb.active_slot, &mut slot_image)
        .map_err(|_| VfsError::IoError)?;

    // Байт внутри записи узла (в crc-покрытой области [..252]) → ломаем self-CRC.
    let byte = geom.bitmap_len() + node_index * NODE_SIZE + 140;
    slot_image[byte] ^= 0xff;
    write_slot(device, start, &geom, sb.active_slot, &slot_image)
        .map_err(|_| VfsError::IoError)?;

    let new_sb = SuperBlock {
        generation: sb.generation,
        active_slot: sb.active_slot,
        slot_crc: crc32(&slot_image),
        geom,
    };
    let mut sb_block = [0u8; BLOCK_SIZE];
    new_sb.encode(&mut sb_block);
    write_partition_block(device, start, blocks, PRIMARY_SB, &sb_block)
        .map_err(|_| VfsError::IoError)?;
    write_partition_block(device, start, blocks, BACKUP_SB, &sb_block)
        .map_err(|_| VfsError::IoError)?;
    Ok(())
}
/// Деструктивный тест item 5: формат → два файла → fsck ждёт Clean → порча узла
/// "bad" → fsck ждёт Degraded → load() даёт read-only degraded mount, уцелевший
/// "good" читается, битый "bad" отброшен, запись отклонена. Маркеры [FSCK-TEST].
#[cfg(feature = "boot-smoke-tests")]
fn run_fsck_test(device: BlockDeviceInfo, start: u64, blocks: u64) {
    if format(device, start, blocks).is_err() {
        crate::serial_write("[FSCK-TEST] format FAIL\r\n");
        return;
    }
    {
        let Ok(mut fs) = DunitFs::load(device, start, blocks) else {
            crate::serial_write("[FSCK-TEST] seed load FAIL\r\n");
            return;
        };
        if write_whole(&mut fs, "good", b"hello").is_err()
            || write_whole(&mut fs, "bad", b"corruptme").is_err()
        {
            crate::serial_write("[FSCK-TEST] seed FAIL\r\n");
            return;
        }
    }

    let bad_index = {
        let Ok(fs) = DunitFs::load(device, start, blocks) else {
            crate::serial_write("[FSCK-TEST] index load FAIL\r\n");
            return;
        };
        match fs.node_index("bad") {
            Some(i) => i,
            None => {
                crate::serial_write("[FSCK-TEST] seed FAIL\r\n");
                return;
            }
        }
    };

    // (1) до порчи — Clean.
    let Ok(clean) = fsck(device, start, blocks) else {
        crate::serial_write("[FSCK-TEST] clean verdict FAIL\r\n");
        return;
    };
    clean.emit();
    if clean.verdict == FsckVerdict::Clean {
        crate::serial_write("[FSCK-TEST] clean verdict ok\r\n");
    } else {
        crate::serial_write("[FSCK-TEST] clean verdict FAIL\r\n");
        return;
    }

    if corrupt_node_on_disk(device, start, blocks, bad_index).is_err() {
        crate::serial_write("[FSCK-TEST] corrupt FAIL\r\n");
        return;
    }

    // (2) после порчи — Degraded, ≥1 битый узел.
    let Ok(degraded) = fsck(device, start, blocks) else {
        crate::serial_write("[FSCK-TEST] degraded verdict FAIL\r\n");
        return;
    };
    degraded.emit();
    if degraded.verdict == FsckVerdict::Degraded && degraded.nodes_corrupt >= 1 {
        crate::serial_write("[FSCK-TEST] degraded verdict ok\r\n");
    } else {
        crate::serial_write("[FSCK-TEST] degraded verdict FAIL\r\n");
        return;
    }

    // (3) load() на битой ФС → read-only degraded mount.
    let Ok(mut fs) = DunitFs::load(device, start, blocks) else {
        crate::serial_write("[FSCK-TEST] degraded mount load FAIL\r\n");
        return;
    };
    if fs.read_only {
        crate::serial_write("[FSCK-TEST] degraded mount read-only ok\r\n");
    } else {
        crate::serial_write("[FSCK-TEST] degraded mount read-only FAIL\r\n");
        return;
    }

    let survivor = read_whole(&mut fs, "good").unwrap_or_default();
    if survivor == "hello" {
        crate::serial_write("[FSCK-TEST] survivor readable ok\r\n");
    } else {
        crate::serial_write(&format!(
            "[FSCK-TEST] survivor readable FAIL content={}\r\n",
            survivor
        ));
        return;
    }

    if fs.node_index("bad").is_none() {
        crate::serial_write("[FSCK-TEST] corrupt node dropped ok\r\n");
    } else {
        crate::serial_write("[FSCK-TEST] corrupt node dropped FAIL\r\n");
        return;
    }

    // Запись на read-only монтаже отклоняется (open успешен — мутатор нет).
    let write_attempt = match fs.open("good", smoke_append_flags()) {
        Ok(handle) => fs.write(handle, b"x").map(|_| ()),
        Err(e) => Err(e),
    };
    if matches!(write_attempt, Err(VfsError::PermissionDenied)) {
        crate::serial_write("[FSCK-TEST] write rejected ok\r\n");
    } else {
        crate::serial_write("[FSCK-TEST] write rejected FAIL\r\n");
    }
}
/// Entry point вызывается из `drivers::init` ПЕРЕД `auto_mount` (единственный
/// писатель). На первой загрузке (sentinel отсутствует) гоняет деструктивный
/// recovery-тест и провиженит sentinel; на повторной — только читает sentinel,
/// подтверждая персистентность через перезагрузку, и ничего не разрушает.
#[cfg(feature = "boot-smoke-tests")]
pub fn smoke_self_test() {
    let Some((device, start, blocks)) = locate_dunit_partition() else {
        crate::serial_write("[DUNITFS-V2] smoke skipped: no Dunit partition\r\n");
        return;
    };

    // This legacy test deliberately formats an image. Do not do that to
    // v3, even if its header or slot fails the normal mount-time checks.
    let mut header = [0; BLOCK_SIZE];
    for lba in [PRIMARY_SB, BACKUP_SB] {
        if read_partition_block(device, start, blocks, lba, &mut header).is_ok()
            && &header[..8] == Version::V3.magic()
        {
            crate::serial_write("[DUNITFS-V2] smoke skipped: v3 partition\r\n");
            return;
        }
    }

    let second_boot = match DunitFs::load(device, start, blocks) {
        Ok(fs) => fs.node_index(SMOKE_SENTINEL).is_some(),
        Err(DunitFsError::OutOfMemory) => {
            crate::serial_write("[DUNITFS-V2] smoke skipped: insufficient memory for DunitFS metadata\r\n");
            return;
        }
        Err(_) => false,
    };

    if second_boot {
        match DunitFs::load(device, start, blocks) {
            Ok(mut fs) => {
                let content = read_whole(&mut fs, SMOKE_SENTINEL).unwrap_or_default();
                if content == SMOKE_PAYLOAD {
                    crate::serial_write(&format!(
                        "[DUNITFS-V2] persist reboot verified content={}\r\n",
                        content
                    ));
                } else {
                    crate::serial_write(&format!(
                        "[DUNITFS-V2] persist reboot MISMATCH content={}\r\n",
                        content
                    ));
                }
            }
            Err(_) => crate::serial_write("[DUNITFS-V2] persist reboot load FAIL\r\n"),
        }
        return;
    }

    // Первая загрузка: деструктивный тест восстановления, затем тест fsck +
    // degraded mount, затем чистый формат и запись sentinel, который должна
    // подтвердить следующая загрузка.
    run_recovery_test(device, start, blocks);
    run_fsck_test(device, start, blocks);

    if format(device, start, blocks).is_err() {
        crate::serial_write("[DUNITFS-V2] persist reformat FAIL\r\n");
        return;
    }
    match DunitFs::load(device, start, blocks) {
        Ok(mut fs) => {
            if write_whole(&mut fs, SMOKE_SENTINEL, SMOKE_PAYLOAD.as_bytes()).is_ok() {
                crate::serial_write(&format!(
                    "[DUNITFS-V2] persist first-boot wrote content={}\r\n",
                    SMOKE_PAYLOAD
                ));
            } else {
                crate::serial_write("[DUNITFS-V2] persist first-boot write FAIL\r\n");
            }
        }
        Err(_) => crate::serial_write("[DUNITFS-V2] persist post-format load FAIL\r\n"),
    }
}
