//! Exact first installed source-only fixture identity, shared by init and PBC.
#![allow(dead_code)] // Each consumer uses its own subset of the shared pins.
pub const CONTEXT:&str="/system/libexec/pbc-context";
pub const MARKER_PATH:&str="/system/libexec/pbc-context/installed-source-profile.v1";
pub const MARKER:&[u8]=b"DUNIT-PBC-INSTALLED-SOURCE-C-V1\n";
pub const REVIEW_PATH:&str="/system/libexec/pbc-context/review.json";
pub const REVIEW_PIN:&str="ad6917f071c383dd4e3e21308eb530634707f7c8028f7ae29429e8ebdba3db30";
pub const HEAD:&str="572202cd7f80b0431efdd7314847d86e7e9e4dbcd6c08b4a9155583f163ccb6d";
pub const BUILD:&str="/tmp/pbc-build-bzip2";

// Separate, closed installed zlib source fixture; never a general resolver.
pub const ZLIB_MARKER_PATH:&str="/system/libexec/pbc-context/installed-zlib-source-profile.v1";
pub const ZLIB_MARKER:&[u8]=b"DUNIT-PBC-INSTALLED-ZLIB-SOURCE-C-V1\n";
pub const ZLIB_REVIEW_PATH:&str="/system/libexec/pbc-context/zlib-review.json";
pub const ZLIB_REVIEW_PIN:&str="a7cd265be4021cd8eaed90f96cc57889b10fd71fff5624efe8fdf86e1c675026";
pub const ZLIB_BUILD:&str="/tmp/pbc-build-zlib";
