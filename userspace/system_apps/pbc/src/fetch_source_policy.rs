//! Shared package admission for the narrow public source route.
use super::search;
pub const PUBLIC: &[u8] = include_bytes!("../../pbc_bzip2_fetch.public.policy");
pub const FIXTURE: &[u8] = include_bytes!("../../pbc_bzip2_fetch.policy");
pub const SOURCE_SIZE: u64 = 810029;

pub fn recipe_pin<'a>(catalog: &search::Snapshot<'a>, name: &str) -> Result<&'a str, &'static str> {
    let recipe = catalog.lookup(name).ok_or("package not in snapshot")?;
    if recipe.name != "bzip2" || recipe.kind != "archive" {
        return Err("no reviewed HTTPS source route for this package");
    }
    let pin = recipe.source_pin;
    // Reject a snapshot/source-policy mismatch before signaling init. Do not
    // rely on the older worker's expected source hash alone.
    for policy in [PUBLIC, FIXTURE] {
        let hash = core::str::from_utf8(policy).map_err(|_|"invalid pinned route")?
                   .lines().nth(3).and_then(|v| v.strip_prefix("sha256="))
                   .ok_or("invalid pinned route")?;
        if hash != pin { return Err("source route differs from recipe snapshot"); }
    }
    Ok(pin)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_recipe_only() {
        let c=search::Snapshot::parse(search::INDEX).unwrap();
        assert_eq!(recipe_pin(&c,"bzip2"), recipe_pin(&c,"dunit/bzip2"));
        assert!(recipe_pin(&c,"bzip2").is_ok());
        for name in ["zlib","ffmpeg","dwm","other/bzip2","/tmp/bzip2"] {
            assert!(recipe_pin(&c,name).is_err());
        }
        let pin=c.lookup("bzip2").unwrap().source_pin;
        let wrong=search::INDEX.replace(pin,&"1".repeat(64));
        assert!(recipe_pin(&search::Snapshot::parse(&wrong).unwrap(),"bzip2").is_err());
    }
}
