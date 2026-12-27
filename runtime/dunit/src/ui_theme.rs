//! Native theme resources. Parse every candidate before replacing live state.
use crate::{
    fs,
    io::Read,
    ui::{AppThemeStyle, Font, Theme},
    Error, Result,
};
use alloc::{string::String, vec};

pub(crate) const POLL: crate::time::Duration = crate::time::Duration::from_millis(500);
pub(crate) struct Failure {
    pub error: Error,
    pub detail: String,
}

fn bytes(path: &str, limit: usize) -> Result<alloc::vec::Vec<u8>> {
    if !path.starts_with('/') || path.split('/').any(|p| p == "..") {
        return Err(Error(libdunit::EINVAL));
    }
    let mut file = fs::File::open(path)?;
    let count = usize::try_from(file.metadata()?.len).map_err(|_| Error(libdunit::EFBIG))?;
    if count > limit {
        return Err(Error(libdunit::EFBIG));
    }
    let mut data = vec![0; count];
    file.read_exact(&mut data)?;
    Ok(data)
}
fn text(path: &str) -> Result<String> {
    String::from_utf8(bytes(path, 64 * 1024)?).map_err(|_| Error(libdunit::EINVAL))
}
#[derive(PartialEq)]
struct Source {
    font: String,
    profile: String,
    base: String,
    defaults: String,
    animations: bool,
}
impl Source {
    #[inline(never)]
    fn read() -> Result<Self> {
        let (config, base, shell) = if dwm_settings::compact_desktop::client_selected() {
            (dwm_settings::compact_desktop::load().map_err(|_| Error(libdunit::EINVAL))?,
                dwm_settings::compact_desktop::BASE, dwm_settings::compact_desktop::SHELL)
        } else {
            let document = dwm_settings::load_document().map_err(|_| Error(libdunit::EIO))?;
            (dwm_settings::validate_installed_document(&document).map_err(|_| Error(libdunit::EINVAL))?,
                dwm_settings::appearance::SDK_BASE, dwm_settings::appearance::SHELL_TOKENS)
        };
        if !config.valid {
            return Err(Error(libdunit::EINVAL));
        }
        let desktop = config.settings.desktop;
        Ok(Self {
            font: desktop.font.as_str().into(),
            profile: dwm_settings::appearance::profile(&text(desktop.sdk_theme.as_str())?, &config),
            base: text(base)?,
            defaults: text(shell)?,
            animations: config.settings.effects.anim,
        })
    }
    fn theme(&self, overlay: &str) -> core::result::Result<Theme, Failure> {
        Theme::parse_shell(&self.profile, &self.defaults, &self.base, overlay).map_err(|error| {
            Failure {
                error: Error(libdunit::EINVAL),
                detail: alloc::format!("{:?}", error),
            }
        })
    }
    fn font(&self, path: &str) -> Result<Font> {
        Font::parse(bytes(path, 4 * 1024 * 1024)?).map_err(|_| Error(libdunit::EINVAL))
    }
}
pub(crate) struct Watcher {
    source: Source,
    overlay: String,
    style: Option<fn(&Theme) -> AppThemeStyle>,
    font_path: String,
    pub tokens: crate::ui::style::Tokens,
}
impl Watcher {
    pub fn animations_enabled(&self) -> bool {
        self.source.animations
    }
    fn resolve(source: &Source, overlay: &str, style: Option<fn(&Theme) -> AppThemeStyle>)
        -> core::result::Result<(Theme, String), Failure>
    {
        if let Some(make_style) = style {
            let base = source.theme("")?;
            let app = make_style(&base);
            let mut theme = source.theme(&app.overlay)?;
            if let Some(bg) = app.background { theme.background = bg; }
            let font_path = app.font.filter(|p| !p.is_empty()).unwrap_or_else(|| source.font.clone());
            Ok((theme, font_path))
        } else {
            Ok((source.theme(overlay)?, source.font.clone()))
        }
    }
    #[inline(never)]
    pub fn open(overlay: &str) -> Result<(Self, Theme, Font)> {
        Self::open_with(overlay, None)
    }
    #[inline(never)]
    pub fn open_with(overlay: &str, style: Option<fn(&Theme) -> AppThemeStyle>) -> Result<(Self, Theme, Font)> {
        let source = Source::read()?;
        let (theme, font_path) = Self::resolve(&source, overlay, style).map_err(|failure| {
            libdunit::println(&alloc::format!("[SDKTHEME] {}", failure.detail));
            failure.error
        })?;
        let font = source.font(&font_path)?;
        let tokens = theme.tokens.clone();
        Ok((Self {source, overlay: overlay.into(), style, font_path, tokens}, theme, font))
    }
    /// A rejected candidate leaves both the current renderer and source intact.
    pub fn candidate(&self) -> core::result::Result<Option<(Self, Theme, Option<Font>)>, Failure> {
        let source = Source::read().map_err(|error| Failure {
            error,
            detail: alloc::format!("could not load configured SDK theme: {}", error),
        })?;
        if source == self.source {
            return Ok(None);
        }
        let (theme, font_path) = Self::resolve(&source, &self.overlay, self.style)?;
        let font = if font_path != self.font_path {
            Some(source.font(&font_path).map_err(|error| Failure {
                error,
                detail: alloc::format!("invalid or unreadable font {}: {}", font_path, error),
            })?)
        } else {
            None
        };
        let tokens = theme.tokens.clone();
        Ok(Some((
            Self { source, overlay: self.overlay.clone(), style: self.style, font_path, tokens },
            theme, font,
        )))
    }
}
