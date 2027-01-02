//! Resource binding for the explicit compact Installed DWM proof. Choosing this
//! library resource set is not authority: the kernel independently binds the seat.
use crate::{Config, ConfigError};

pub const DOCUMENT: &str = "/system/share/dwm/compact.toml";
pub const BASE: &str = "/system/share/dwm/sdk/base.dss";
pub const SHELL: &str = "/system/share/dwm/sdk/shell.dss";
pub const CURSOR: &str = "/system/share/dwm/cursor.txt";
pub const MONO_FONT: &str = "/system/share/fonts/DejaVuSansMono.ttf";
pub const FONT: &str = "/system/share/fonts/DejaVuSans.ttf";
pub const PROFILE: &str = "/system/share/dwm/sdk/dark.dss";
pub const CAPTION_LOGO: &str = "/system/share/images/logo.rgba";
pub const WALLPAPER: &str = "/system/share/wallpapers/wallpaper.bmp";
pub const CLIENT_ENV: &str = "DUNIT_DESKTOP_RESOURCES=compact-v1";
pub const CLIENT_PATH: &str = "PATH=/system/bin:/apps/calc/bin:/apps/dufetch/bin";
pub const TERMINAL: &str = "/apps/gui_terminal/bin/gui_terminal";
pub const CALCULATOR: &str = "/apps/gui_calc/bin/gui_calc";

pub fn client_selected() -> bool {
    libdunit::getenv("DUNIT_DESKTOP_RESOURCES") == Some("compact-v1")
}

fn invalid() -> ConfigError {
    ConfigError { line: 0, field: DOCUMENT.into(), reason: "invalid compact desktop inventory" }
}

pub fn validate(text: &str) -> Result<Config, ConfigError> {
    let conf = crate::validate_document(text)?;
    let apps = &conf.apps;
    let desktop = &conf.settings.desktop;
    let expected = [
        ("gui_terminal", TERMINAL, "/system/share/icons/breeze/gui_terminal.rgba"),
        ("gui_calc", CALCULATOR, "/system/share/icons/breeze/gui_calc.rgba"),
    ];
    if !conf.valid || apps.apps.len() != expected.len()
        || apps.apps.iter().zip(expected).any(|(app, (id, exec, icon))| {
            app.id != id || app.exec != exec || app.icon != icon
                || app.kind != crate::AppKind::Gui || !app.arguments.is_empty() || !app.open_formats.is_empty()
        })
        || apps.terminal.as_deref() != Some(TERMINAL)
        || apps.startup.as_slice() != [0, 1] || apps.self_test
        || desktop.font.as_str() != FONT || desktop.sdk_theme.as_str() != PROFILE
        || desktop.wallpaper.as_str() != WALLPAPER || desktop.logo.as_str() != CAPTION_LOGO
        || conf.settings.scripts.enabled || !conf.settings.scripts.motion.as_str().is_empty()
        || conf.settings.session.restore || conf.settings.widgets.enabled
        || conf.shell.explicit || !conf.shell.stylesheet.is_empty()
    {
        return Err(invalid());
    }
    Ok(conf)
}

/// Always the one packaged document; there is no /persist or archive fallback.
pub fn load() -> Result<Config, ConfigError> {
    validate(&crate::load_document_from(DOCUMENT)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    const PACKAGED: &str = include_str!("../../../images/minimal/installed-dwm-v1/compact.toml");
    #[test]
    fn exact_packaged_resources_and_reject_rebinding() {
        let config = validate(PACKAGED).unwrap();
        assert_eq!(config.apps.startup, [0, 1]);
        for (old, new) in [
            (CALCULATOR, "/persist/gui_calc"), (FONT, "/assets/fonts/DejaVuSans.ttf"),
            (CAPTION_LOGO, "/tmp/logo.rgba"), (WALLPAPER, "/assets/wallpaper.bmp"),
            ("entries = [\"gui_terminal\", \"gui_calc\"]", "entries = [\"gui_calc\"]"),
            ("restore = false", "restore = true"), ("enabled = false", "enabled = true"),
        ] {
            assert!(validate(&PACKAGED.replace(old, new)).is_err(), "{old}");
        }
    }
}
