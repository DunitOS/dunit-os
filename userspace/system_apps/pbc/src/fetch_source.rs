//! Read-only package admission + a one-shot request to the existing scoped
//! HTTPS worker. The worker's result is advisory; check the source pin ourselves.
use super::{digest, format, search, source_request, verify_file, File, Handle, Result,ui::{self,Tone}};

use super::fetch_source_policy::{FIXTURE, PUBLIC, SOURCE_SIZE, recipe_pin};
#[cfg(feature="github-release-fetch")]
#[path="../../pbc_github_release.rs"]
mod github_release;
const SOURCE_POLICY: &str = "/system/boot-services/pbc-fetch.v1";
const SOURCE_PATH: &str = "/tmp/pbc-net-inbox/bzip2-source.tar.gz";

pub(super) fn acquire(catalog: &search::Snapshot<'_>, name: &str) -> Result<()> {
    let sha = digest(recipe_pin(catalog, name)?)?;
    if !source_request::enabled()? {
        return Err("reviewed HTTPS source acquisition unavailable in this image");
    }
    // Read exactly the bounded built-in policy. Writable /tmp entries cannot
    // specify a URL, output name, digest, TLS roots, or network grant.
    let f = Handle::open_read(SOURCE_POLICY)?;
    let size = usize::try_from(f.regular_size()?).map_err(|_| "invalid HTTPS source policy extent")?;
    if size>1024 || size==0 || (!cfg!(feature="github-release-fetch") && size!=PUBLIC.len() && size!=FIXTURE.len()) {
        return Err("invalid HTTPS source policy extent");
    }
    let mut raw = alloc::vec![0;size];
    if f.read_at(0, &mut raw)? != size { return Err("short HTTPS source policy"); }
    f.finish_read(size as u64)?;
    #[cfg(feature="github-release-fetch")]
    let approved_github=github_release::policy(&raw,true);
    #[cfg(not(feature="github-release-fetch"))]
    let approved_github=false;
    if raw != PUBLIC && raw != FIXTURE && !approved_github { return Err("HTTPS source policy not pinned for bzip2"); }
    drop(f);
    ui::title();
    ui::phase(1,3,"Recipe and HTTPS route verified");
    ui::phase(2,3,&format!("Acquire bzip2 source ({SOURCE_SIZE} bytes)"));
    source_request::fetch()?;
    ui::phase(3,3,"Verify downloaded bytes");
    verify_file(&Handle::open_read(SOURCE_PATH)?, &File { size: SOURCE_SIZE, sha })?;
    // This is a volatile inbox, not authenticated package metadata, an
    // immutable installation, or an instruction to execute the source.
    ui::line(Tone::Success,&format!("pbc: verified source bzip2, {SOURCE_SIZE} bytes at {SOURCE_PATH}; not installed"));
    Ok(())
}

