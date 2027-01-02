//! RTL8852BE MFW catalogue validation only. No transport or device I/O.
//!
//! Layout and CE preference: Linux v6.15 rtw89/fw.h, fw.c (rtw89_mfw_recognize,
//! rtw89_fw_recognize), and rtw8852b.c. This reader deliberately rejects
//! malformed or ambiguous catalogues, including overlapping image extents.
//! It does not authenticate firmware, parse the inner image, or authorize a
//! download. Only a hardware-observed silicon cut can justify a selection.

const HEADER_LEN: usize = 16;
const RECORD_LEN: usize = 16;
const SIGNATURE: u8 = 0xff;

pub(super) const NORMAL: u8 = 1;
pub(super) const NORMAL_CE: u8 = 5;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ParseError {
    HeaderTruncated,
    UnsupportedFormat,
    EmptyCatalogue,
    TableTruncated,
    ImageEmpty,
    ImageBeforeTableEnd,
    ImageOutOfBounds,
    OverlappingImages,
    DuplicateSelectableImage,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Entry<'a> {
    pub(super) cut: u8,
    pub(super) kind: u8,
    pub(super) mp: u8,
    pub(super) offset: usize,
    pub(super) bytes: &'a [u8],
}

impl Entry<'_> {
    fn end(&self) -> usize {
        // The private decoder already checked both the sum and slice bounds.
        self.offset + self.bytes.len()
    }
}

#[derive(Debug)]
pub(super) struct Catalogue<'a> {
    bytes: &'a [u8],
    count: usize,
    table_end: usize,
    version: [u8; 4],
}

impl<'a> Catalogue<'a> {
    pub(super) fn parse(bytes: &'a [u8]) -> Result<Self, ParseError> {
        let header = bytes.get(..HEADER_LEN).ok_or(ParseError::HeaderTruncated)?;
        if header[0] != SIGNATURE {
            // Legacy single-image firmware is not within this MFW reader.
            return Err(ParseError::UnsupportedFormat);
        }
        let count = usize::from(header[1]);
        if count == 0 {
            return Err(ParseError::EmptyCatalogue);
        }
        let table_end = HEADER_LEN + count * RECORD_LEN;
        if bytes.len() < table_end {
            return Err(ParseError::TableTruncated);
        }
        let catalogue = Self {
            bytes,
            count,
            table_end,
            version: [header[4], header[5], header[6], header[7]],
        };

        // count is a single byte. This bounded, allocation-free check validates
        // every extent, including types that won't participate in selection.
        for i in 0..count {
            let current = catalogue.decode(i)?;
            for j in 0..i {
                let prior = catalogue.decode(j)?;
                if current.offset < prior.end() && prior.offset < current.end() {
                    return Err(ParseError::OverlappingImages);
                }
                if current.mp == 0
                    && prior.mp == 0
                    && matches!(current.kind, NORMAL | NORMAL_CE)
                    && current.kind == prior.kind
                    && current.cut == prior.cut
                {
                    return Err(ParseError::DuplicateSelectableImage);
                }
            }
        }
        Ok(catalogue)
    }

    pub(super) fn version(&self) -> [u8; 4] {
        self.version
    }

    pub(super) fn count(&self) -> usize {
        self.count
    }

    pub(super) fn entry(&self, index: usize) -> Option<Entry<'a>> {
        if index >= self.count {
            return None;
        }
        // Immutable backing bytes and parse() guarantee this decode succeeds.
        self.decode(index).ok()
    }

    /// Prefer a compatible non-MP CE suit, then a compatible non-MP normal
    /// suit. Within either type choose the highest cut <= the observed
    /// silicon cut. Unknown cuts never produce a selection.
    pub(super) fn select_normal(&self, observed_cut: Option<u8>) -> Option<Entry<'a>> {
        let cut = observed_cut?;
        // R_AX_SYS_CFG1 reports the cut in a 4-bit field for RTL8852B.
        if cut > 0x0f {
            return None;
        }
        let mut ce = None;
        let mut normal = None;
        for i in 0..self.count {
            let entry = self.entry(i)?;
            if entry.mp != 0 || entry.cut > cut {
                continue;
            }
            let best: &mut Option<Entry<'a>> = match entry.kind {
                NORMAL_CE => &mut ce,
                NORMAL => &mut normal,
                _ => continue,
            };
            if best.is_none_or(|prior| entry.cut > prior.cut) {
                *best = Some(entry);
            }
        }
        ce.or(normal)
    }

    // Only called with an in-table index by parse() or entry().
    fn decode(&self, index: usize) -> Result<Entry<'a>, ParseError> {
        let start = HEADER_LEN + index * RECORD_LEN;
        let record = &self.bytes[start..start + RECORD_LEN];
        let offset = le32(&record[4..8]);
        let length = le32(&record[8..12]);
        if length == 0 {
            return Err(ParseError::ImageEmpty);
        }
        // Check the 32-bit on-wire extent before widening; then check the
        // architecture's usize conversion and the actual slice bounds.
        let end = offset.checked_add(length).ok_or(ParseError::ImageOutOfBounds)?;
        let offset = usize::try_from(offset).map_err(|_| ParseError::ImageOutOfBounds)?;
        let end = usize::try_from(end).map_err(|_| ParseError::ImageOutOfBounds)?;
        if offset < self.table_end {
            return Err(ParseError::ImageBeforeTableEnd);
        }
        let bytes = self.bytes.get(offset..end).ok_or(ParseError::ImageOutOfBounds)?;
        Ok(Entry {
            cut: record[0],
            kind: record[1],
            mp: record[2],
            offset,
            bytes,
        })
    }
}

fn le32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])
}
