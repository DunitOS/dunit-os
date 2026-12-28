//! Checked seat text layout. The physical key identity is never remapped.
//! `us` keeps the kernel's existing ASCII text; other named maps can override
//! the printable USB HID usage with two Unicode scalars (normal and Shift).
use crate::ConfigError;
use alloc::{format, string::String, vec::Vec};

const MAX_LAYOUTS: usize = 8;
const MAX_LAYOUT_ID_BYTES: usize = 16;
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeyboardConfig {
    selected: Option<String>,
    // Only the active override table remains in the resolved configuration.
    keys: Vec<KeyText>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct KeyText { usage: u8, normal: char, shifted: char }
#[derive(Default)]
struct Layout { id: String, keys: Vec<KeyText> }
impl KeyboardConfig {
    pub fn layout(&self) -> &str { self.selected.as_deref().unwrap_or("us") }
    /// A committed scalar for a delivered physical make/repeat. Control, Alt
    /// and Super chords never commit text. Unmapped usages retain the existing
    /// ASCII behavior; no state accumulates between key events or focus scopes.
    pub fn committed(&self, usage: u32, modifiers: u8, kernel_ascii: u32) -> Option<char> {
        if modifiers & (libdunit::KEYMOD_CTRL | libdunit::KEYMOD_ALT | libdunit::KEYMOD_SUPER) != 0 { return None; }
        if let Some(key) = self.keys.iter().find(|k| u32::from(k.usage) == usage) {
            return Some(if modifiers & libdunit::KEYMOD_SHIFT != 0 { key.shifted } else { key.normal });
        }
        (0x20..=0x7e).contains(&kernel_ascii).then_some(kernel_ascii as u8 as char)
    }
}
fn id_valid(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_LAYOUT_ID_BYTES
        && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}
pub(crate) fn section(name: &str) -> bool { name == "keyboard" || name.starts_with("keyboard.layouts.") }
fn scalar(text: &str) -> Option<char> {
    let text = text.trim();
    let n = if let Some(hex) = text.strip_prefix("0x") {
        if hex.is_empty() || hex.len() > 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) { return None; }
        u32::from_str_radix(hex, 16).ok()?
    } else {
        if text.is_empty() || text.len() > 7 || !text.bytes().all(|b| b.is_ascii_digit()) { return None; }
        text.parse().ok()?
    };
    char::from_u32(n).filter(|c| !c.is_control())
}
fn key_value(key: &str, value: &str) -> Result<KeyText, &'static str> {
    let hex = key.strip_prefix("key_").ok_or("expected key_XX physical HID usage")?;
    if hex.len() != 2 || !hex.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        return Err("expected two lowercase hexadecimal HID digits");
    }
    let usage = u8::from_str_radix(hex, 16).map_err(|_| "invalid HID usage")?;
    if !matches!(usage, 0x04..=0x27 | 0x2c..=0x38) { return Err("only printable physical key usages may be mapped"); }
    let value = value.strip_prefix('[').and_then(|v| v.strip_suffix(']')).ok_or("expected [normal, shifted] Unicode scalar values")?;
    let (a,b) = value.split_once(',').ok_or("expected exactly two Unicode scalars")?;
    let normal=scalar(a).ok_or("invalid normal Unicode scalar")?;
    let shifted=scalar(b).ok_or("invalid shifted Unicode scalar")?;
    Ok(KeyText{usage,normal,shifted})
}
/// Validate all named maps, then retain only the selected layout. The caller
/// commits this together with the complete desktop document on live reload.
pub(crate) fn resolve(text: &str) -> Result<KeyboardConfig, ConfigError> {
    let mut selected = None;
    let mut layouts: Vec<Layout> = Vec::new();
    let mut active = None;
    let mut in_keyboard = false;
    for (index, raw) in text.lines().enumerate() {
        let line = crate::strip_comment(raw).trim();
        let error = |field: String, reason| ConfigError{line:index+1,field,reason};
        if line.is_empty() { continue; }
        if let Some(name) = line.strip_prefix('[').and_then(|s|s.strip_suffix(']')) {
            let name=name.trim(); active=None; in_keyboard=name=="keyboard";
            if let Some(id)=name.strip_prefix("keyboard.layouts.") {
                if !id_valid(id) || id=="us" { return Err(error(name.into(),"invalid or reserved keyboard layout id")); }
                if layouts.len()>=MAX_LAYOUTS || layouts.iter().any(|l|l.id==id) { return Err(error(name.into(),"too many or duplicate keyboard layouts")); }
                layouts.push(Layout{id:id.into(),keys:Vec::new()});active=Some(layouts.len()-1);
            }
            continue;
        }
        if !in_keyboard && active.is_none(){continue;}
        let (key,value)=line.split_once('=').ok_or_else(||error("keyboard".into(),"expected key = value"))?;
        let key=key.trim();let value=value.trim();
        if in_keyboard {
            if key!="layout" || selected.is_some(){return Err(error(format!("keyboard.{key}"),"unknown or duplicate keyboard field"));}
            let id=value.strip_prefix('"').and_then(|s|s.strip_suffix('"')).filter(|id|id_valid(id))
                .ok_or_else(||error("keyboard.layout".into(),"expected quoted layout id"))?;
            selected=Some(String::from(id));
        } else if let Some(i)=active {
            let layout=&mut layouts[i];let field=format!("keyboard.layouts.{}.{key}",layout.id);
            let mapped=key_value(key,value).map_err(|reason|error(field.clone(),reason))?;
            if layout.keys.iter().any(|k|k.usage==mapped.usage){return Err(error(field,"duplicate physical key mapping"));}
            layout.keys.push(mapped);
        }
    }
    if layouts.iter().any(|l|l.keys.is_empty()) {
        return Err(ConfigError{line:0,field:"keyboard.layouts".into(),reason:"empty keyboard layout"});
    }
    let Some(id)=selected.filter(|id|id!="us") else {return Ok(KeyboardConfig::default());};
    let layout=layouts.into_iter().find(|l|l.id==id).ok_or_else(||ConfigError{line:0,field:"keyboard.layout".into(),reason:"selected keyboard layout is not defined"})?;
    Ok(KeyboardConfig{selected:Some(id),keys:layout.keys})
}

#[cfg(test)]
mod tests {
    use super::*;
    const RU:&str=include_str!("../../../assets/dwm/keyboard/ru.toml");
    #[test]
    fn us_default_preserves_kernel_ascii_and_modifiers(){
        let c=resolve("").unwrap();assert_eq!(c.layout(),"us");
        for ascii in 0..=255 {assert_eq!(c.committed(4,0,ascii),(0x20..=0x7e).contains(&ascii).then_some(ascii as u8 as char));}
        assert_eq!(c.committed(4,libdunit::KEYMOD_SHIFT,b'A' as u32),Some('A'));
        for m in [libdunit::KEYMOD_CTRL,libdunit::KEYMOD_ALT,libdunit::KEYMOD_SUPER] {assert_eq!(c.committed(4,m,b'a' as u32),None);}
    }
    #[test]
    fn russian_example_resolves_physical_keys_and_shift(){
        let c=resolve(RU).unwrap();assert_eq!(c.layout(),"ru");
        // Same physical HID usages as US `ghbdtn` -> `привет`.
        let usages=[10,11,5,7,23,17];
        let typed:String=usages.into_iter().map(|u|c.committed(u,0,0).unwrap()).collect();assert_eq!(typed,"привет");
        assert_eq!(c.committed(10,libdunit::KEYMOD_SHIFT,0),Some('П'));
        assert_eq!(c.committed(0x20,libdunit::KEYMOD_SHIFT,0),Some('№'));
        assert_eq!(c.committed(0x2c,0,b' ' as u32),Some(' '));
        assert_eq!(c.committed(4,libdunit::KEYMOD_CTRL,b'a' as u32),None);
        let us=resolve(&RU.replace("layout = \"ru\"","layout = \"us\"")).unwrap();assert_eq!(us.committed(4,0,b'a' as u32),Some('a'));
    }
    #[test]
    fn complete_document_validation_preserves_explicit_layout(){
        let text=alloc::format!("[meta]\nschema_version=2\n[application.demo]\nname=\"Demo\"\nexec=\"/app/gui_demo\"\nlabel=\"D\"\n[startup]\nentries=[\"demo\"]\n{RU}");
        let c=crate::validate_document(&text).unwrap();assert_eq!(c.keyboard.layout(),"ru");
        assert!(crate::validate_document(&text.replace("layout = \"ru\"","layout = \"missing\"")).is_err());
    }
    #[test]
    fn rejects_invalid_layout_documents_without_partial_mapping(){
        for tail in ["[keyboard]\nlayout=\"missing\"", "[keyboard.layouts.us]\nkey_04=[97,65]", "[keyboard.layouts.x]\nkey_29=[97,65]", "[keyboard.layouts.x]\nkey_04=[0,65]", "[keyboard.layouts.x]\nkey_04=[0xd800,65]", "[keyboard.layouts.x]\nkey_04=[97,65,66]", "[keyboard.layouts.x]\nkey_04=[97,65]\nkey_04=[98,66]", "[keyboard.layouts.x]\n", "[keyboard]\nlayout=\"ru\"\nother=1"] {assert!(resolve(tail).is_err(),"{tail}");}
    }
}
