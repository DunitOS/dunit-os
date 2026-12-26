//! Browser state and filesystem authority, separate from painting and IPC.
use super::*;
use alloc::collections::BTreeMap;
use dunit::transfer::{Error as TransferError, File, FileKind, NativeResult, OwnedHandle, Payload};
use dunit::ui::{ListItem, ListSelection, SelectionMode};
#[derive(Clone)]
pub(super) struct Item {
    pub name: String,
    pub kind: IconKind,
    pub bytes: Option<u64>,
}
impl Item {
    pub fn is_dir(&self) -> bool {
        self.kind == IconKind::Folder
    }
}
struct Location {
    path: String,
    authority: Option<File>,
    restricted: bool,
    received: BTreeMap<String, File>,
}
pub(super) struct Preview {
    pub path: String,
    pub text: String,
    pub row: usize,
    pub image: Option<dunit_image::Image>,
    _file: File,
}
pub(super) struct Files {
    pub generation: u64,
    pub path: String,
    pub items: Vec<Item>,
    all_items: Vec<Item>,
    pub viewport: browser_chrome::Rect,
    pub view: browser_chrome::ViewKind,
    pub zoom:usize,
    pub sort: browser_chrome::SortKind,
    pub descending: bool,
    pub show_hidden: bool,
    pub filter: String,
    back: Vec<String>,
    forward: Vec<String>,
    pub selection: ListSelection,
    pub total: usize,
    pub w: i32,
    pub h: i32,
    pub pal: Palette,
    pub clear_bg: Color,
    pub status: String,
    pub scroll_row: usize,
    pub preview: Option<Preview>,
    received: BTreeMap<String, File>,
    authority: Option<File>,
    restricted: bool,
    parents: Vec<Location>,
    held: BTreeMap<String, File>,
}
/// Keep genuine text unchanged. Embedded NUL is not a representable XFR1
/// text value, even when the file is otherwise valid UTF-8. Use the same
/// complete byte preview as for invalid UTF-8 instead of truncating bytes.
pub(super) fn format_preview_bytes(bytes: Vec<u8>) -> String {
    let binary = match String::from_utf8(bytes) {
        Ok(text) if !text.contains('\0') => return text,
        Ok(text) => text.into_bytes(),
        Err(error) => error.into_bytes(),
    };
    let mut text = String::new();
    for chunk in binary.chunks(16) {
        for byte in chunk {
            use core::fmt::Write;
            let _ = write!(text, "{:02x} ", byte);
        }
        text.push('\n');
    }
    text
}

fn duplicate(file: &File, write: bool) -> NativeResult<File> {
    let rights = dunit::transfer::RIGHT_READ
        | dunit::transfer::RIGHT_TRANSFER
        | if write {
            dunit::transfer::RIGHT_WRITE
        } else {
            0
        };
    Ok(File {
        handle: file.handle.duplicate(rights)?,
        path: file.path.clone(),
        kind: file.kind,
    })
}
impl Files {
    pub fn new(pal: Palette, clear_bg: Color) -> Self {
        let mut files = Self {
            generation: 0,
            path: "/".into(),
            items: Vec::new(),
            all_items: Vec::new(),
            viewport: browser_chrome::Rect::new(PAD, HEADER_H, W as i32-2*PAD, H as i32-HEADER_H-STATUS_H),
            view: browser_chrome::ViewKind::Icons,
            zoom:2,
            sort: browser_chrome::SortKind::Name,
            descending: false,
            show_hidden: false,
            filter: String::new(),
            back: Vec::new(),
            forward: Vec::new(),
            selection: ListSelection::default(),
            total: 0,
            w: W as i32,
            h: H as i32,
            pal,
            clear_bg,
            status: String::new(),
            scroll_row: 0,
            preview: None,
            received: BTreeMap::new(),
            authority: None,
            restricted: false,
            parents: Vec::new(),
            held: BTreeMap::new(),
        };
        files.reload();
        files
    }
    #[cfg(test)]
    pub(crate) fn fixture(pal: Palette, clear_bg: Color, path: &str, items: Vec<Item>) -> Self {
        let mut f = Self {
            generation: 0, path: path.into(), items: Vec::new(), all_items: Vec::new(),
            viewport: browser_chrome::Rect::new(PAD, HEADER_H, W as i32-2*PAD, H as i32-HEADER_H-STATUS_H),
            view: browser_chrome::ViewKind::Icons,
            zoom:2, sort: browser_chrome::SortKind::Name, descending: false,
            show_hidden: false, filter: String::new(), back: Vec::new(), forward: Vec::new(),
            selection: ListSelection::default(),total:0,w:W as i32,h:H as i32,pal,clear_bg,status:String::new(),scroll_row:0,preview:None,
            received:BTreeMap::new(),authority:None,restricted:false,parents:Vec::new(),held:BTreeMap::new()
        };
        f.replace_items(items);
        f
    }
    pub fn cols(&self) -> i32 {
        if self.view == browser_chrome::ViewKind::Details { 1 } else { (self.viewport.w / self.cell_width()).max(1) }
    }
    pub fn rows(&self) -> i32 {
        (self.viewport.h / self.cell_height()).max(1)
    }
    pub fn icon_px(&self)->usize { ICON_LEVELS[self.zoom.min(ICON_LEVELS.len()-1)] }
    pub fn cell_width(&self)->i32 {
        match self.view {
            browser_chrome::ViewKind::Details=>self.viewport.w.max(1),
            browser_chrome::ViewKind::Compact=>184,
            browser_chrome::ViewKind::Icons=>(self.icon_px() as i32+46).max(88),
        }
    }
    pub fn cell_height(&self) -> i32 {
        match self.view{
            browser_chrome::ViewKind::Details|browser_chrome::ViewKind::Compact=>browser_chrome::ROW_H,
            browser_chrome::ViewKind::Icons=>self.icon_px() as i32+35,
        }
    }
    pub fn restricted(&self) -> bool { self.restricted }
    pub fn can_back(&self) -> bool { !self.restricted && !self.back.is_empty() }
    pub fn can_forward(&self) -> bool { !self.restricted && !self.forward.is_empty() }
    fn remember(&mut self, old: String) {
        if !self.restricted && old != self.path {
            if self.back.len() >= 64 { self.back.remove(0); }
            self.back.push(old);
            self.forward.clear();
        }
    }
    fn switch_path(&mut self, path: &str) -> NativeResult<()> {
        if self.restricted || !path.starts_with('/') || path.len() > 255 {
            return Err(TransferError(dunit::errno::EACCES));
        }
        // Canonicalize only absolute local paths; history never resolves an
        // incoming capability's descriptive path into ambient authority.
        let mut components: Vec<&str> = Vec::new();
        for part in path.split('/') {
            match part { "" | "." => {}, ".." => { components.pop(); }, _ => components.push(part) }
        }
        let canonical = if components.is_empty() { String::from("/") } else {
            alloc::format!("/{}", components.join("/"))
        };
        let authority = if canonical == "/" { None } else {
            match File::open(&canonical, true).or_else(|error| {
                if matches!(error.0, dunit::errno::EPERM | dunit::errno::EACCES) { File::open(&canonical, false) }
                else { Err(error) }
            }) {
                Ok(file) if file.kind == FileKind::Directory => Some(file),
                Ok(_) => return Err(TransferError(dunit::errno::ENOTDIR)),
                Err(error) if error.0 == dunit::errno::EOPNOTSUPP => None,
                Err(error) => return Err(error),
            }
        };
        let items = Self::listing(&canonical, authority.as_ref(), &BTreeMap::new())?;
        self.generation = self.generation.wrapping_add(1);
        self.path = canonical;
        self.authority = authority;
        self.received.clear();
        self.parents.clear();
        self.preview = None;
        self.clear_selection();
        self.filter.clear();
        self.replace_items(items);
        self.scroll_row = 0;
        self.status.clear();
        Ok(())
    }
    pub fn navigate(&mut self, path: &str) {
        let old = self.path.clone();
        match self.switch_path(path) {
            Ok(()) => self.remember(old),
            Err(error) => self.error("Open location", error),
        }
    }
    pub fn history(&mut self, forward: bool) {
        if self.restricted { return; }
        let target = if forward { self.forward.pop() } else { self.back.pop() };
        if let Some(target) = target {
            let old = self.path.clone();
            match self.switch_path(&target) {
                Ok(()) => {
                    let stack = if forward { &mut self.back } else { &mut self.forward };
                    if stack.len() >= 64 { stack.remove(0); }
                    stack.push(old);
                }
                Err(error) => {
                    if forward { self.forward.push(target); } else { self.back.push(target); }
                    self.error("Navigate history", error);
                }
            }
        }
    }
    fn replace_items(&mut self, items: Vec<Item>) {
        self.all_items = items;
        self.apply_view();
    }
    pub fn apply_view(&mut self) {
        use browser_chrome::SortKind;
        let needle = self.filter.to_lowercase();
        self.total = self.all_items.len();
        self.items = self.all_items.iter().filter(|item| {
            (self.show_hidden || !item.name.starts_with('.')) &&
            (needle.is_empty() || item.name.to_lowercase().contains(&needle))
        }).cloned().collect();
        let kind = self.sort;
        let descending = self.descending;
        self.items.sort_by(|a,b| {
            let ordering = match kind {
                SortKind::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                SortKind::Size => a.bytes.cmp(&b.bytes),
                SortKind::Kind => a.kind.label().cmp(b.kind.label()),
            }.then_with(|| a.name.cmp(&b.name));
            b.is_dir().cmp(&a.is_dir()).then(if descending { ordering.reverse() } else { ordering })
        });
        self.selection.retain(&self.choices());
        self.held.retain(|name,_| self.selection.selected.contains(name));
        self.clamp_scroll();
    }
    pub fn cap(&self) -> usize {
        (self.cols() * self.rows()) as usize
    }
    pub fn has_parent(&self) -> bool {
        if self.restricted {
            !self.parents.is_empty()
        } else {
            self.path != "/"
        }
    }
    pub fn current_index(&self) -> Option<usize> {
        self.selection
            .current
            .as_ref()
            .and_then(|key| self.items.iter().position(|item| &item.name == key))
    }
    pub fn single_index(&self) -> Option<usize> {
        if self.selection.selected.len() == 1 {
            self.selection
                .selected
                .iter()
                .next()
                .and_then(|key| self.items.iter().position(|item| &item.name == key))
        } else {
            None
        }
    }
    fn choices(&self) -> Vec<ListItem> {
        self.items
            .iter()
            .map(|item| ListItem::new(&item.name, &item.name))
            .collect()
    }
    pub fn selected(&self, index: usize) -> bool {
        self.items
            .get(index)
            .is_some_and(|item| self.selection.selected.contains(&item.name))
    }
    pub fn choose(&mut self, index: usize, mods: u8) {
        let ctrl = mods & dunit::window::KEYMOD_CTRL != 0;
        let shift = mods & dunit::window::KEYMOD_SHIFT != 0;
        self.selection = self.selection.choose(
            &self.choices(),
            SelectionMode::Multiple,
            index,
            shift,
            ctrl,
            ctrl && !shift,
        );
        self.capture_selected();
        self.reveal_current();
    }
    pub fn select_all(&mut self) {
        self.selection = self
            .selection
            .select_all(&self.choices(), SelectionMode::Multiple);
        self.capture_selected();
    }
    pub fn clear_selection(&mut self) {
        self.selection = ListSelection::default();
        self.held.clear();
    }
    fn capture_selected(&mut self) {
        self.held
            .retain(|name, _| self.selection.selected.contains(name));
        let names: Vec<_> = self
            .selection
            .selected
            .iter()
            .filter(|name| !self.held.contains_key(*name))
            .cloned()
            .collect();
        for name in names {
            match self.open_file(&name, false) {
                Ok(file) => {
                    self.held.insert(name, file);
                }
                Err(error) => self.error("File authority", error),
            }
        }
    }
    pub fn can_write(&self) -> bool {
        if self.preview.is_some() {
            return false;
        }
        self.authority
            .as_ref()
            .map_or(!self.restricted && self.path == "/", |f| {
                f.handle
                    .rights()
                    .is_ok_and(|r| r & dunit::transfer::RIGHT_WRITE != 0)
            })
    }
    pub fn can_export(&self, cut: bool) -> bool {
        !self.selection.selected.is_empty()
            && self.held.len() == self.selection.selected.len()
            && (!cut || self.can_write())
    }
    pub fn child_path(&self, name: &str) -> String {
        dunit::ui::file_browser::child_path(&self.path, name)
    }
    fn open_file(&self, name: &str, write: bool) -> NativeResult<File> {
        if let Some(parent) = &self.authority {
            return parent.child_with_rights(name, write);
        }
        if self.restricted {
            return self
                .received
                .get(name)
                .ok_or(TransferError(dunit::errno::ENOENT))
                .and_then(|file| duplicate(file, write));
        }
        File::open(&self.child_path(name), write)
    }
    pub fn directory(&self) -> NativeResult<OwnedHandle> {
        if let Some(file) = &self.authority {
            return file.handle.duplicate(
                dunit::transfer::RIGHT_READ
                    | dunit::transfer::RIGHT_WRITE
                    | dunit::transfer::RIGHT_TRANSFER,
            );
        }
        if self.restricted {
            return Err(TransferError(dunit::errno::EACCES));
        }
        Ok(File::open(&self.path, true)?.handle)
    }
    pub fn destination(&self, index: Option<usize>) -> NativeResult<OwnedHandle> {
        if let Some(index) = index.filter(|i| self.items.get(*i).is_some_and(Item::is_dir)) {
            return Ok(self.open_file(&self.items[index].name, true)?.handle);
        }
        self.directory()
    }
    pub fn payload(&self, cut: bool) -> NativeResult<Payload> {
        if self.selection.selected.is_empty() {
            return Err(TransferError(dunit::errno::EINVAL));
        }
        let mut files = Vec::new();
        for item in &self.items {
            if !self.selection.selected.contains(&item.name) {
                continue;
            }
            let held = self
                .held
                .get(&item.name)
                .ok_or(TransferError(dunit::errno::EOPNOTSUPP))?;
            let file = if cut {
                let writable = self.open_file(&item.name, true)?;
                if !held.same_object(&writable)? {
                    return Err(TransferError(dunit::errno::EAGAIN));
                }
                writable
            } else {
                duplicate(held, false)?
            };
            files.push(file);
        }
        Payload::from_files(files)
    }
    pub fn error(&mut self, operation: &str, error: TransferError) {
        self.status = alloc::format!("{}: {}", operation, dunit::Error(error.0).name());
        log(&alloc::format!("gui_files: {}", self.status));
    }
    fn listing(
        path: &str,
        authority: Option<&File>,
        received: &BTreeMap<String, File>,
    ) -> NativeResult<Vec<Item>> {
        if !received.is_empty() {
            return Ok(received
                .iter()
                .map(|(name, file)| Item {
                    name: name.clone(),
                    kind: classify(name, file.kind == FileKind::Directory, false),
                    bytes: if file.kind == FileKind::File { file.stat().ok().map(|s| s.size as u64) } else {None},
                })
                .collect());
        }
        let mut items: Vec<_> = if let Some(file) = authority {
            file.entries()?
                .into_iter()
                .map(|e| Item {
                    name: String::from(e.name()),
                    bytes: if e.file_type == dunit::transfer::FILE_TYPE_DIRECTORY { None } else { file.child(e.name()).and_then(|f| f.stat()).ok().map(|s| s.size as u64) },
                    kind: classify(
                        e.name(),
                        e.file_type == dunit::transfer::FILE_TYPE_DIRECTORY,
                        path == "/app",
                    ),
                })
                .collect()
        } else {
            dunit::fs::read_dir(path)
                .map_err(|e| TransferError(e.0))?
                .into_iter()
                .map(|e| Item {
                    kind: classify(
                        &e.name,
                        e.file_type == dunit::fs::FileType::Directory,
                        path == "/app",
                    ),
                    bytes: if e.file_type == dunit::fs::FileType::Directory { None } else { dunit::fs::metadata(&dunit::ui::file_browser::child_path(path,&e.name)).ok().map(|s| s.len) },
                    name: e.name,
                })
                .collect()
        };
        items.sort_by(|a, b| {
            b.is_dir()
                .cmp(&a.is_dir())
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(items)
    }
    pub fn reload(&mut self) {
        match Self::listing(&self.path, self.authority.as_ref(), &self.received) {
            Ok(items) => {
                self.replace_items(items);
                self.selection.retain(&self.choices());
                // A same-name replacement must not silently retarget a selection.
                let stale: Vec<_> = self
                    .selection
                    .selected
                    .iter()
                    .filter(|name| {
                        self.held.get(*name).is_some_and(|old| {
                            self.open_file(name, false)
                                .map_or(true, |new| !old.same_object(&new).unwrap_or(false))
                        })
                    })
                    .cloned()
                    .collect();
                for name in stale {
                    self.selection.selected.remove(&name);
                    self.held.remove(&name);
                }
                self.held
                    .retain(|name, _| self.selection.selected.contains(name));
                self.clamp_scroll();
            }
            Err(error) => self.error("Read directory", error),
        }
    }
    fn enter(&mut self, path: String, authority: Option<File>, restricted: bool) {
        match Self::listing(&path, authority.as_ref(), &BTreeMap::new()) {
            Ok(items) => {
                self.generation = self.generation.wrapping_add(1);
                let old=core::mem::replace(&mut self.path,path);
                if self.restricted {
                    self.parents.push(Location {
                        path: old, authority: self.authority.take(),
                        restricted: true, received: core::mem::take(&mut self.received),
                    });
                } else {
                    self.parents.clear();
                    self.received.clear();
                    self.remember(old);
                }
                self.authority = authority;
                self.restricted = restricted;
                self.filter.clear();
                self.replace_items(items);
                self.clear_selection();
                self.scroll_row = 0;
                self.status.clear();
            }
            Err(error) => self.error("Open directory", error),
        }
    }
    pub fn is_image_name(name: &str) -> bool {
        let lower = name.to_ascii_lowercase();
        lower.ends_with(".bmp")
            || lower.ends_with(".png")
            || lower.ends_with(".jpg")
            || lower.ends_with(".jpeg")
            || lower.ends_with(".svg")
    }
    pub fn open_with_app(&mut self, index: usize, edit: bool) -> bool {
        let Some(item) = self.items.get(index) else {
            return false;
        };
        if item.is_dir() {
            return false;
        }
        let name = item.name.clone();
        if !edit && Self::is_image_name(&name) {
            if let Ok(file) = self.open_file(&name, false) {
                if let Ok(bytes) = file.read_all(dunit_image::MAX_IMAGE_FILE_BYTES) {
                    if let Ok(img) = dunit_image::decode(&bytes) {
                        self.status = alloc::format!("Image {} {}x{}", name, img.width, img.height);
                        log(&alloc::format!("gui_files: decoded {} {}x{}", self.child_path(&name), img.width, img.height));
                        self.preview = Some(Preview {
                            path: self.child_path(&name),
                            text: alloc::format!("Image file: {}\nDimensions: {}x{} px\nBytes: {}", name, img.width, img.height, bytes.len()),
                            row: 0,
                            image: Some(img),
                            _file: file,
                        });
                        return true;
                    }
                }
            }
        }
        if let Ok(file) = self.open_file(&name, false) {
            if let Ok(preview) = Self::preview_file(file) {
                self.preview = Some(preview);
                self.status.clear();
                return true;
            }
        }
        false
    }
    pub fn open(&mut self, index: usize) {
        let Some((name, is_dir)) = self.items.get(index).map(|i| (i.name.clone(), i.is_dir())) else {
            return;
        };
        if !is_dir {
            if Self::is_image_name(&name) && self.open_with_app(index, false) {
                return;
            }
            let result = self
                .open_file(&name, false)
                .and_then(|file| Self::preview_file(file));
            match result {
                Ok(preview) => {
                    self.preview = Some(preview);
                    self.status.clear();
                }
                Err(error) => self.error("Open file", error),
            }
            return;
        }
        let path = self.child_path(&name);
        let authority = match self.open_file(&name, true) {
            Ok(file) => Some(file),
            Err(error) if matches!(error.0, dunit::errno::EPERM | dunit::errno::EACCES) => {
                match self.open_file(&name, false) {
                    Ok(file) => Some(file),
                    Err(error) => {
                        self.error("Open directory", error);
                        return;
                    }
                }
            }
            Err(error) if error.0 == dunit::errno::EOPNOTSUPP && !self.restricted => None,
            Err(error) => {
                self.error("Open directory", error);
                return;
            }
        };
        let path = authority.as_ref().map_or(path, |file| file.path.clone());
        self.enter(path, authority, self.restricted);
    }
    pub fn open_capability(&mut self, file: File) -> NativeResult<()> {
        if file.kind != FileKind::Directory {
            return Err(TransferError(dunit::errno::ENOTDIR));
        }
        let items = Self::listing(&file.path, Some(&file), &BTreeMap::new())?;
        self.generation = self.generation.wrapping_add(1);
        self.path = file.path.clone();
        self.received.clear();
        self.preview = None;
        self.authority = Some(file);
        self.restricted = true;
        self.back.clear();
        self.forward.clear();
        self.parents.clear();
        self.filter.clear();
        self.replace_items(items);
        self.clear_selection();
        self.scroll_row = 0;
        Ok(())
    }
    fn preview_file(file: File) -> NativeResult<Preview> {
        let bytes = file.read_all(64 * 1024)?;
        let text = format_preview_bytes(bytes);
        Ok(Preview {
            path: file.path.clone(),
            text,
            row: 0,
            image: None,
            _file: file,
        })
    }
    pub fn open_initial(&mut self, file: File) -> NativeResult<()> {
        if file.kind == FileKind::Directory {
            let path = file.path.clone();
            let items = Self::listing(&path, Some(&file), &BTreeMap::new())?;
            self.path = path;
            self.authority = Some(file);
            self.restricted = false;
            self.received.clear();
            self.parents.clear();
            self.filter.clear();
            self.replace_items(items);
            self.clear_selection();
            self.scroll_row = 0;
            self.generation = self.generation.wrapping_add(1);
            Ok(())
        } else {
            self.open_received(alloc::vec![file])
        }
    }
    pub fn open_received(&mut self, mut incoming: Vec<File>) -> NativeResult<()> {
        if incoming.is_empty() {
            return Err(TransferError(dunit::errno::EINVAL));
        }
        if incoming.len() == 1 {
            let file = incoming.pop().unwrap();
            if file.kind == FileKind::Directory {
                return self.open_capability(file);
            }
            let preview = Self::preview_file(file)?;
            self.preview = Some(preview);
            self.status.clear();
            self.generation = self.generation.wrapping_add(1);
            return Ok(());
        }
        let mut received = BTreeMap::new();
        for file in incoming {
            if received.insert(file.path.clone(), file).is_some() {
                return Err(TransferError(dunit::errno::EINVAL));
            }
        }
        let items = Self::listing("Received items", None, &received)?;
        self.received = received;
        self.path = "Received items".into();
        self.authority = None;
        self.restricted = true;
        self.back.clear();
        self.forward.clear();
        self.parents.clear();
        self.filter.clear();
        self.replace_items(items);
        self.clear_selection();
        self.scroll_row = 0;
        self.preview = None;
        self.generation = self.generation.wrapping_add(1);
        Ok(())
    }
    pub fn go_parent(&mut self) {
        if !self.restricted {
            if self.path != "/" {
                let parent = dunit::ui::file_browser::parent(&self.path);
                self.navigate(&parent);
            }
            return;
        }
        if let Some(parent) = self.parents.pop() {
            match Self::listing(&parent.path, parent.authority.as_ref(), &parent.received) {
                Ok(items) => {
                    self.generation = self.generation.wrapping_add(1);
                    self.path = parent.path;
                    self.authority = parent.authority;
                    self.restricted = parent.restricted;
                    self.received = parent.received;
                    self.filter.clear();
                    self.replace_items(items);
                    self.clear_selection();
                    self.scroll_row = 0;
                }
                Err(error) => {
                    self.parents.push(parent);
                    self.error("Parent directory", error);
                }
            }
        }
    }
    pub fn make_dir(&mut self, name: &str) -> bool {
        if !dunit::ui::file_browser::valid_name(name) {
            self.error("Create folder", TransferError(dunit::errno::EINVAL));
            return false;
        }
        let result = if !self.restricted && self.path == "/" {
            dunit::fs::create_dir(&self.child_path(name)).map_err(|e| TransferError(e.0))
        } else {
            self.directory()
                .and_then(|dir| dir.create_directory(name).map(drop))
        };
        match result {
            Ok(()) => {
                self.status = "Folder created".into();
                self.reload();
                true
            }
            Err(error) => {
                self.error("Create folder", error);
                false
            }
        }
    }
    pub fn rename_selected(&mut self, name: &str) -> bool {
        if !dunit::ui::file_browser::valid_name(name) {
            self.error("Rename", TransferError(dunit::errno::EINVAL));
            return false;
        }
        let result = self
            .single_index()
            .ok_or(TransferError(dunit::errno::EINVAL))
            .and_then(|index| self.open_file(&self.items[index].name, true))
            .and_then(|source| {
                let held = self
                    .held
                    .get(
                        &self.items[self
                            .single_index()
                            .ok_or(TransferError(dunit::errno::EINVAL))?]
                        .name,
                    )
                    .ok_or(TransferError(dunit::errno::EAGAIN))?;
                if !held.same_object(&source).unwrap_or(false) {
                    return Err(TransferError(dunit::errno::EAGAIN));
                }
                self.directory().and_then(|dir| source.move_to(&dir, name))
            });
        match result {
            Ok(()) => {
                self.status = "Renamed".into();
                self.reload();
                true
            }
            Err(error) => {
                self.error("Rename", error);
                false
            }
        }
    }
    pub fn delete_selected(&mut self) {
        let names: Vec<_> = self.selection.selected.iter().cloned().collect();
        let mut removed = 0;
        for name in names {
            let result = self.open_file(&name, true).and_then(|file| {
                let old = self
                    .held
                    .get(&name)
                    .ok_or(TransferError(dunit::errno::EAGAIN))?;
                if !old.same_object(&file).unwrap_or(false) {
                    return Err(TransferError(dunit::errno::EAGAIN));
                }
                file.remove()
            });
            match result {
                Ok(()) => removed += 1,
                Err(error) => {
                    self.error("Delete", error);
                    self.reload();
                    return;
                }
            }
        }
        self.status = alloc::format!("Deleted {} item(s)", removed);
        self.reload();
    }
    pub fn clamp_scroll(&mut self) {
        let rows =
            self.items.len().div_ceil(self.cols() as usize);
        self.scroll_row = self
            .scroll_row
            .min(rows.saturating_sub(self.rows() as usize));
    }
    pub fn scroll(&mut self, delta: i32) {
        if delta < 0 {
            self.scroll_row = self
                .scroll_row
                .saturating_sub(delta.unsigned_abs() as usize);
        } else {
            self.scroll_row = self.scroll_row.saturating_add(delta as usize);
        }
        self.clamp_scroll();
    }
    pub fn reveal_current(&mut self) {
        if let Some(index) = self.current_index() {
            let row = index / (self.cols() as usize);
            if row < self.scroll_row {
                self.scroll_row = row;
            } else if row >= self.scroll_row + self.rows() as usize {
                self.scroll_row = row + 1 - self.rows() as usize;
            }
        }
        self.clamp_scroll();
    }
}
