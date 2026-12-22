use dunit_component::{
    Application, DirectorySource, FileDialog, FileDialogLabels, FileDialogMode, FileDialogOptions,
    FileEntry, FileFilter, FileKind, Font, Key, Renderer, Theme,
};
use std::path::Path;

struct Source { size: u64 }
impl DirectorySource for Source {
    fn read_directory(&mut self, path: &str) -> Result<Vec<FileEntry>, String> {
        assert_eq!(path, "/assets/p4-picker");
        Ok(vec![
            FileEntry { name: "input.c".into(), kind: FileKind::File, size: Some(self.size) },
            FileEntry { name: "startup.toml".into(), kind: FileKind::File, size: Some(438) },
        ])
    }
    fn metadata(&mut self, path: &str) -> Result<Option<FileKind>, String> {
        Ok(match path {
            "/assets/p4-picker" => Some(FileKind::Directory),
            "/assets/p4-picker/input.c" => Some(FileKind::File),
            _ => None,
        })
    }
}

#[test]
fn exact_picker_images_from_direct_rust_components() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let target = std::env::var("P4_CPP_PICKER_REFERENCE").unwrap();
    let target = Path::new(&target);
    let size = std::fs::metadata(target.join("cxx-overlay/assets/p4-picker/input.c")).unwrap().len();
    let options = FileDialogOptions {
        key: "picker".into(), title: "C++20 SDK save file".into(),
        directory: "/assets/p4-picker".into(), filename: "input.c".into(), mode: FileDialogMode::Save,
        filters: vec![FileFilter::new("source", "C source", vec!["c".into()])],
        labels: FileDialogLabels {
            location: "Location".into(), name: "Name".into(), files: "Files".into(),
            back: "Back".into(), forward: "Forward".into(), up: "Up".into(),
            refresh: "Refresh".into(), enter: "Enter".into(), accept: "Save".into(),
            cancel: "Cancel".into(), hidden: "Hidden".into(), filter: "Filter".into(),
            name_column: "Name".into(), kind_column: "Kind".into(), size_column: "Size".into(),
            file_kind: "File".into(), directory_kind: "Directory".into(), device_kind: "Device".into(),
            replace_title: "Replace file?".into(), replace_message: "This file exists. Replace?".into(),
            replace_accept: "Replace".into(), invalid_path: "Invalid path".into(),
            invalid_name: "Invalid name".into(), missing_file: "Missing file".into(),
            not_directory: "Not a directory".into(), invalid_entries: "Invalid entries".into(),
        },
    };
    let theme = Theme::parse_shell(
        &std::fs::read_to_string(root.join("assets/dwm/sdk/dark.dss")).unwrap(),
        &std::fs::read_to_string(root.join("assets/dwm/sdk/shell.dss")).unwrap(),
        &std::fs::read_to_string(root.join("assets/dwm/sdk/base.dss")).unwrap(),
        "",
    ).unwrap();
    let font = Font::parse(std::fs::read(root.join("assets/fonts/DejaVuSans.ttf")).unwrap()).unwrap();
    let mut scene = Application::new(FileDialog::new(Source { size }, options).unwrap()).unwrap();
    let mut renderer = Renderer::new(font, theme.cascade, theme.background);
    renderer.set_motion_enabled(false);
    for (state, active) in [("initial", "picker"), ("confirm", "picker/replace")] {
        assert_eq!(scene.active_dialog(), Some(active));
        assert_eq!(scene.component().outcome(), None);
        renderer.render_application(&scene, 640, 500).unwrap();
        let rgb: Vec<u8> = renderer.pixels().iter().flat_map(|p| [
            (p >> 16) as u8, (p >> 8) as u8, *p as u8,
        ]).collect();
        std::fs::write(target.join(format!("p4-cpp-picker-{state}.rgb")), rgb).unwrap();
        scene.key(Key::plain('\r')).unwrap();
    }
    assert_eq!(scene.component().outcome(), Some(&dunit_component::FileDialogOutcome::Accepted("/assets/p4-picker/input.c".into())));
}
