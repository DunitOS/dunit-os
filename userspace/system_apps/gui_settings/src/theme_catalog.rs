//! Optional, user-editable catalog in the configured themes directory.
//! Presentation is data; complete documents and overlays retain their existing
//! validation and save contracts.
use alloc::{format, string::String, vec::Vec};
use dunit::io::Read;
use serde::Deserialize;

pub const FILE: &str = "catalog.toml";
const MAX_BYTES: usize = 16 * 1024;
const MAX_ENTRIES: usize = 64;
const MAX_FEATURED: usize = 3;

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub featured: bool,
    #[serde(default)]
    pub complete: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    schema_version: u32,
    theme: Vec<Entry>,
}

#[inline(never)]
pub fn parse(source: &str) -> Result<Vec<Entry>, &'static str> {
    if source.len() > MAX_BYTES { return Err("Theme catalog exceeds size limit."); }
    let catalog: Catalog = toml::from_str(source).map_err(|_| "Invalid theme catalog.")?;
    if catalog.schema_version != 1 || catalog.theme.len() > MAX_ENTRIES ||
       catalog.theme.iter().filter(|e| e.featured).count() > MAX_FEATURED {
        return Err("Unsupported theme catalog version or size.");
    }
    for (i, e) in catalog.theme.iter().enumerate() {
        if e.name.trim().is_empty() || e.name.chars().count() > 40 ||
           e.name.chars().any(char::is_control) ||
           !e.path.starts_with('/') || !e.path.ends_with(".toml") ||
           e.path.len() > 255 || e.path.chars().any(char::is_control) ||
           e.path[1..].split('/').any(|p| p.is_empty() || p == "." || p == "..") ||
           e.path.rsplit('/').next() == Some(FILE) ||
           catalog.theme[..i].iter().any(|old| old.path == e.path) {
            return Err("Theme catalog contains an invalid or duplicate entry.");
        }
    }
    Ok(catalog.theme)
}

#[inline(never)]
pub fn load(directory: &str) -> Result<Vec<Entry>, &'static str> {
    let path = format!("{}/{}", directory.trim_end_matches('/'), FILE);
    let mut file = match dunit::fs::File::open(&path) {
        Ok(file) => file,
        Err(e) if e.0 == dunit::errno::ENOENT => return Ok(Vec::new()),
        Err(_) => return Err("Cannot read theme catalog."),
    };
    let mut bytes = Vec::new();
    let mut chunk = alloc::vec![0u8; 1024];
    loop {
        let n = file.read(&mut chunk).map_err(|_| "Cannot read theme catalog.")?;
        if n == 0 { break; }
        if n > MAX_BYTES - bytes.len() { return Err("Theme catalog exceeds size limit."); }
        bytes.extend_from_slice(&chunk[..n]);
    }
    file.close().map_err(|_| "Cannot close theme catalog.")?;
    let source = core::str::from_utf8(&bytes).map_err(|_| "Invalid theme catalog UTF-8.")?;
    parse(source)
}

pub fn fallback_name(path: &str) -> String {
    let raw = path.rsplit('/').next().unwrap_or(path).trim_end_matches(".toml");
    raw.replace('-', " ")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_order_and_validation_are_data_driven() {
        let a = r#"schema_version = 1
[[theme]]
name = "Zebra"
path = "/custom/z.toml"
featured = true
complete = true
[[theme]]
name = "Amber"
path = "/custom/a.toml"
featured = true
"#;
        let entries = parse(a).unwrap();
        assert_eq!(entries[0].name,"Zebra");
        assert_eq!(entries[1].name,"Amber");
        assert!(entries[0].complete && !entries[1].complete);
        for bad in [
            a.replace("/custom/a.toml","/custom/z.toml"),
            a.replace("/custom/a.toml","/custom/../a.toml"),
            a.replace("/custom/a.toml","/custom/catalog.toml"),
            a.replace("schema_version = 1","schema_version = 2"),
        ] { assert!(parse(&bad).is_err()); }
    }
}
