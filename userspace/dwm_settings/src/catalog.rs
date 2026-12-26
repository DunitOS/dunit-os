//! Installed metadata is read at startup/reload; desktop composition stays user policy.
use crate::{AppEntry, Applications, ConfigError, MAX_APPS};
use alloc::{format, string::String, vec, vec::Vec};
use dunit_app_manifest::Application;
const ROOT: &str = "/system/share/dunit/apps";
const MAX_CATALOG: usize = 256;
fn error(path: &str, reason: &'static str) -> ConfigError {
    ConfigError {
        line: 0,
        field: String::from(path),
        reason,
    }
}
pub(crate) fn entries(manifests: &[Application]) -> Result<Applications, ConfigError> {
    let mut result = Applications::baseline();
    for (index, app) in manifests.iter().enumerate() {
        if manifests[..index].iter().any(|other| other.id == app.id) {
            return Err(error(&app.id, "duplicate installed application id"));
        }
        if result.apps.len() == MAX_APPS {
            return Err(error(ROOT, "too many desktop applications"));
        }
        result.apps.push(AppEntry {
            kind: app.kind.clone(),
            open_formats:Vec::new(),
            arguments:Vec::new(),
            id: app.id.clone(),
            name: app.name.clone(),
            exec: format!("/app/{}", app.binary),
            icon: app.icon.clone().unwrap_or_default(),
            label: String::new(),
        });
    }
    result.dock = (0..result.apps.len()).collect();
    result.launcher = result.dock.clone();
    Ok(result)
}
pub(crate) fn load() -> Result<Applications, ConfigError> {
    let mut directories = vec![libdunit::DirEntry::empty(); MAX_CATALOG + 1];
    let count = libdunit::readdir(ROOT, &mut directories);
    if count == libdunit::ENOENT {
        return Ok(Applications::baseline());
    }
    if count < 0 {
        return Err(error(ROOT, "could not read application catalog"));
    }
    if count as usize > MAX_CATALOG {
        return Err(error(ROOT, "application catalog exceeds limit"));
    }
    directories.truncate(count as usize);
    directories.sort_by(|a, b| a.name().cmp(b.name()));
    let mut manifests = Vec::new();
    for directory in directories {
        let id = directory.name();
        if directory.file_type != libdunit::FILE_TYPE_DIRECTORY
            || !dunit_app_manifest::identifier(id)
        {
            return Err(error(ROOT, "invalid application catalog directory"));
        }
        let path = format!("{}/{}/dunit.toml", ROOT, id);
        let text = crate::read_file_checked(&path)
            .map_err(|_| error(&path, "could not read complete application manifest"))?;
        let app = dunit_app_manifest::parse(&text).map_err(|reason| {
            libdunit::println(&format!(
                "dwm_settings: manifest={} reason={}",
                path, reason
            ));
            error(&path, "invalid installed application manifest")
        })?;
        if app.id != id {
            return Err(error(&path, "manifest id differs from directory"));
        }
        let mut stat = libdunit::FileStat::default();
        if libdunit::stat(&format!("/app/{}", app.binary), &mut stat) < 0
            || stat.file_type != libdunit::FILE_TYPE_FILE
        {
            return Err(error(&path, "manifest executable is unavailable"));
        }
        manifests.push(app);
    }
    entries(&manifests)
}

/// Pure resolver used by host tests and tools which supply installed manifests.
pub fn validate_document_with_manifests(
    text: &str,
    manifests: &[Application],
) -> Result<crate::Config, ConfigError> {
    let catalog = entries(manifests)?;
    crate::validate_seeded_document(text, &catalog)
}
/// Resolve an editable full desktop document against the installed catalog.
pub fn validate_installed_document(text: &str) -> Result<crate::Config, ConfigError> {
    crate::validation::validate_syntax(text)?;
    crate::validate_seeded_document(text, &load()?)
}

/// Complete import admission using the same installed catalog and resolver.
/// Unlike a compatibility resolution, this requires actual composition intent.
pub(crate) fn validate_complete_installed_document(text: &str) -> Result<crate::Config, ConfigError> {
    crate::validation::validate_syntax(text)?;
    crate::validate_complete_seeded_document(text, &load()?)
}

#[cfg(test)]
mod import_tests {
    use super::*;

    fn manifest() -> Application {
        dunit_app_manifest::parse(r#"schema_version=1
[application]
id="example.monitor"
name="Manifest Monitor"
kind="gui"
binary="gui_stat"
icon="/assets/icons/monitor.rgba"
capabilities=[]
"#).unwrap()
    }

    #[test]
    fn seeded_registry_never_turns_scalar_or_noncomposition_document_into_full_import() {
        let base = entries(&[manifest()]).unwrap();
        for text in [
            "[theme]\nmenu=\"#123456\"",
            "[meta]\nschema_version=2\n[theme]\nmenu=\"#123456\"\n[dock] # no selection",
            "[meta]\nschema_version=2",
            "[diagnostics]\nperformance=true",
            "[workspaces]\ncount=3",
            "[startup]\nself_test=false",
            "[shell]\nstylesheet=\"/assets/dwm/shell.dss\"",
            "[rules.example]\napp=\"*\"\nwidth=320",
            "# [application.fake]\n[theme]\nmenu=\"#123456\"\n# [dock]\n# entries=[]",
        ] {
            // Exactly the previous import predicate: runtime validity and a
            // nonempty model, which is deliberately still legal for legacy
            // active documents and merged scalar saves.
            let runtime = crate::validate_seeded_document(text, &base).unwrap();
            assert!(runtime.valid && !runtime.apps.apps.is_empty(), "{text}");
            let error = crate::validate_complete_seeded_document(text, &base).err().unwrap();
            assert_eq!(error.field, "application");
            assert!(error.reason.contains("use theme overlay"), "{text}");
        }
    }

    #[test]
    fn manifest_only_composition_and_legacy_registry_remain_valid_full_documents() {
        let base = entries(&[manifest()]).unwrap();
        let selected = "[meta]\nschema_version=2\n[dock]\nentries=[\"example.monitor\"]\n[launcher]\nentries=[]\n[startup]\nentries=[]";
        let config = crate::validate_complete_seeded_document(selected, &base).unwrap();
        assert_eq!(config.apps.dock.len(), 1);
        assert!(config.apps.launcher.is_empty() && config.apps.startup.is_empty());
        assert_eq!(config.apps.apps[config.apps.dock[0]].id, "example.monitor");
        for text in [
            "[dock]\nentries=[]",
            "[launcher]\nterminal=\"/app/gui_terminal\"",
            "[panels.top]\nchildren=[\"clock\"]\n[components.clock]\nkind=\"clock\"",
            "[application.example.monitor]\nname=\"Custom presentation\"",
        ] {
            assert!(crate::validate_complete_seeded_document(text, &base).is_ok(), "{text}");
        }
        assert!(crate::validate_complete_seeded_document("[application.legacy]\nname=\"Legacy\"", &Applications::baseline()).is_ok());
        assert!(crate::validate_complete_seeded_document("[dock]\nentries=[\"missing\"]", &base).is_err());
        assert!(crate::validate_complete_seeded_document("[panels.top]\nchildren=[\"missing\"]", &base).is_err());
        assert!(crate::validate_complete_seeded_document("[panels.top]\nchildren=[\"clock\"]\n[components.clock]\nkind=\"clock\"", &Applications::baseline()).is_err());
    }
}
