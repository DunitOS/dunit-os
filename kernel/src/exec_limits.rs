/// Total number of argv slots, and separately of environment slots.
pub(crate) const MAX_ITEMS: usize = 16;
/// Per slot, excluding the terminating NUL.
pub(crate) const MAX_ITEM_BYTES: usize = 128;
