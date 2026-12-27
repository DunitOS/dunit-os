#![cfg_attr(not(test), no_std)]
#![cfg_attr(not(test), no_main)]

//! Native multi-pane file browser with capability-bound file operations and previews.
//! SDK owns window resources, cached text, menus and filename dialogs.

extern crate alloc;
use dunit::ui::{Component, ComponentWindow, DialogAction, InputOptions, MenuItem, View};
#[cfg(test)]
use dunit::ui::Renderer;
use dunit::window::{PixelFormat, WindowEvent};
use dunit::window::{
    IN_DOWN, IN_FOCUS_IN, IN_FOCUS_OUT, IN_KEY, IN_LEAVE, IN_MOVE, IN_SCROLL, IN_UP,
};
type Window = ComponentWindow<Controls>;
mod file_model;
use file_model::Files;
mod file_transfer;
mod browser_chrome;
mod thumbnail_frame;
use browser_chrome::{Chrome,Command as BrowserCommand};

use alloc::string::String;
use alloc::vec::Vec;

use dunit::canvas::{Color, Font, Surface};

// Cooked key bytes the compositor forwards in the IN_KEY `button` field.
const KEY_ENTER_LF: u8 = 0x0a;
const KEY_ENTER_CR: u8 = 0x0d;
const KEY_ESC: u8 = 0x1b;

const W: u32 = 980;
const H: u32 = 620;

// --- Grid geometry (client-local pixels) ---
const PAD: i32 = 10;
const HEADER_H: i32 = 30;
const STATUS_H: i32 = 24;
// The app caches the configured theme's icons at all supported zoom levels.
const ICON_LEVELS: [usize;5] = [32,48,64,80,96];
const ICON: i32 = 96;
// --- Palette (config-resolved ARGB via Color) ---
/// Resolved color scheme, built once from `FilesCfg` (config→behavior). Each
/// field is a straight-alpha ARGB `Color`; the chrome colors are forced opaque
/// and the selection wash keeps its configured alpha so it blends over the grid.
#[derive(Clone, Copy)]
struct Palette {
    header_bg: Color,
    status_bg: Color,
    accent: Color,
    label: Color,
    muted: Color,
    /// Selection wash painted behind the icon+label of the active cell.
    sel_bg: Color,
}

/// Unpack a `0xAARRGGBB` config word into a straight-alpha `Color`.
fn col(argb: u32) -> Color {
    Color::rgba(
        ((argb >> 16) & 0xFF) as u8,
        ((argb >> 8) & 0xFF) as u8,
        (argb & 0xFF) as u8,
        ((argb >> 24) & 0xFF) as u8,
    )
}

/// Load the configured TTF (`[desktop] font`) from the VFS, falling back to the
/// shipped /assets default font on any error — the desktop font is a live config knob.
fn load_font() -> dunit::Result<Font> {
    let cfg = dwm_settings::load();
    Font::load(&[cfg.desktop.font.as_str(), "/assets/fonts/DejaVuSans.ttf"])
}
fn log(message: &str) {
    let _ = dunit::println!("{}", message);
}
fn fatal(why: &str, error: isize) -> ! {
    log(&alloc::format!("gui_files: FAIL {} ({})", why, error));
    dunit::process::exit(1)
}
fn checked<T>(result: dunit::Result<T>, why: &str) -> T {
    result.unwrap_or_else(|e| fatal(why, e.0))
}

fn draw_text(
    s: &mut Surface,
    font: &Font,
    x: i32,
    baseline: i32,
    px: f32,
    text: &str,
    color: Color,
) {
    font.draw_baseline(s, x, baseline, px, text, color)
}
fn fit_label(font: &Font, text: &str, px: f32, width: f32) -> String {
    font.fit(text, px, width)
}

#[derive(Clone, Copy, PartialEq)]
enum IconKind {
    Folder,
    Text,
    Exec,
    Image,
    Archive,
    Unknown,
}

impl IconKind {
    fn label(self) -> &'static str { match self {
        Self::Folder=>"Folder",Self::Text=>"Text",Self::Exec=>"Program",
        Self::Image=>"Image",Self::Archive=>"Archive",Self::Unknown=>"File",
    }}
}

/// The extension after the last dot (empty if none).
fn ext_of(name: &str) -> &str {
    match name.rfind('.') {
        Some(i) if i + 1 < name.len() => &name[i + 1..],
        _ => "",
    }
}

/// Bucket a listing entry. `exec_dir` marks `/app`, whose extensionless files
/// are program binaries and get the executable icon.
fn classify(name: &str, is_dir: bool, exec_dir: bool) -> IconKind {
    if is_dir {
        return IconKind::Folder;
    }
    match ext_of(name) {
        "txt" | "toml" | "md" | "rs" | "cfg" | "conf" | "log" | "json" | "c" | "h" => {
            IconKind::Text
        }
        "svg" | "rgba" | "bmp" | "png" | "jpg" | "jpeg" | "gif" | "ppm" => IconKind::Image,
        "zip" | "gz" | "tar" | "xz" | "iso" => IconKind::Archive,
        "" if exec_dir => IconKind::Exec,
        _ => IconKind::Unknown,
    }
}

/// Native theme SVGs and the legacy 32px fallback, cached at actual icon sizes.
struct IconRaster { levels:[Vec<u8>;6] }
impl IconRaster {
    fn from_image(image:dunit_image::Image)->Option<Self>{
        let w=image.width;let h=image.height;
        if w==0 || h==0 || image.pixels.len()!=w.checked_mul(h)? {return None;}
        let rgba=image.rgba();
        Some(Self { levels:core::array::from_fn(|i| {
            let side=if i==0{16}else{ICON_LEVELS[i-1]};
            let mut out=alloc::vec![0;side*side*4];
            for y in 0..side {for x in 0..side {
                // Pixel-center sampling keeps existing icon alpha and geometry.
                let xx=((2*x+1)*w/(2*side)).min(w-1);
                let yy=((2*y+1)*h/(2*side)).min(h-1);
                let from=(yy*w+xx)*4;let to=(y*side+x)*4;
                out[to..to+4].copy_from_slice(&rgba[from..from+4]);
            }}
            out
        })})
    }
    fn get(&self,side:usize)->Option<&[u8]>{
        let i=if side==16{0}else{ICON_LEVELS.iter().position(|s|*s==side)?+1};
        Some(&self.levels[i])
    }
}
struct Icons {
    folder: Option<IconRaster>,
    text: Option<IconRaster>,
    exec: Option<IconRaster>,
    image: Option<IconRaster>,
    archive: Option<IconRaster>,
    unknown: Option<IconRaster>,
}
fn read_theme_icon(theme: &mut Option<dunit_image::IconTheme>, name: &str) -> Option<IconRaster> {
    let source=theme.as_mut()?;
    // Prefer the artwork variant intended for large folder tiles. The generic
    // freedesktop distance rule can pick a HiDPI 22px symbolic folder, which
    // is appropriate for a sidebar, not the configured large folder view.
    if name=="mime_folder" {
        if let Ok(image)=source.icon("places/64/folder.svg",ICON as u32){
            if let Some(icon)=IconRaster::from_image(image){return Some(icon);}
        }
    }
    match source.icon(name, ICON as u32) {
        Ok(image) => IconRaster::from_image(image),
        Err(dunit_image::Error::Missing) => None,
        Err(error) => {
            log(&alloc::format!("gui_files: image rejected {} {:?}",name,error));
            None
        }
    }
}
impl Icons {
    #[inline(never)]
    fn load(name: &str) -> Icons {
        let mut theme = match dunit_image::IconTheme::open(name) {
            Ok(theme) => Some(theme),
            Err(error) => {
                log(&alloc::format!("gui_files: icon theme rejected {} {:?}",name,error));
                None
            }
        };
        let icons = Icons {
            folder: read_theme_icon(&mut theme, "mime_folder"),
            text: read_theme_icon(&mut theme, "mime_text"),
            exec: read_theme_icon(&mut theme, "mime_exec"),
            image: read_theme_icon(&mut theme, "mime_image"),
            archive: read_theme_icon(&mut theme, "mime_archive"),
            unknown: read_theme_icon(&mut theme, "mime_unknown"),
        };
        let count = [&icons.folder,&icons.text,&icons.exec,&icons.image,&icons.archive,&icons.unknown]
            .iter().filter(|v|v.is_some()).count();
        log(&alloc::format!("gui_files: icon assets loaded theme={} count={}",name,count));
        icons
    }
    fn get(&self,k:IconKind,side:usize)->Option<&[u8]>{
        match k {
            IconKind::Folder=>self.folder.as_ref(),IconKind::Text=>self.text.as_ref(),
            IconKind::Exec=>self.exec.as_ref(),IconKind::Image=>self.image.as_ref(),
            IconKind::Archive=>self.archive.as_ref(),IconKind::Unknown=>self.unknown.as_ref(),
        }?.get(side)
    }
}

fn render_preview(s:&mut Surface, font:&Font, files:&Files, w:i32, h:i32) {
    if let Some(preview)=&files.preview {
        s.clear(files.clear_bg);
        s.fill_rect(0.,0.,w as f32,38.,files.pal.header_bg);
        draw_text(s,font,PAD,24,14.,&fit_label(font,&preview.path,14.,(w-2*PAD) as f32),files.pal.accent);
        let image_height=if let Some(image)=&preview.image {
            if let Some(thumb)=thumbnail_frame::framed(image,(w-40).max(0) as usize,(h-145).max(0) as usize){
                s.blit_image((w-thumb.width as i32)/2,50,&thumb.rgba,thumb.width,thumb.height);
                thumb.height as i32+12
            }else{0}
        }else{0};
        for (row,line) in preview.text.lines().skip(preview.row).take(((h-70-image_height)/18).max(0) as usize).enumerate() {
            let shown=fit_label(font,line,12.,(w-2*PAD) as f32);
            draw_text(s,font,PAD,60+image_height+row as i32*18,12.,&shown,files.pal.label);
        }
        let footer = if files.status.is_empty() {
            String::from("Read-only preview  •  Ctrl+C copy text  •  Esc close")
        } else {
            alloc::format!("{}  •  Ctrl+C copy text  •  Esc close",files.status)
        };
        draw_text(s,font,PAD,h-8,11.,&fit_label(font,&footer,11.,(w-2*PAD) as f32),files.pal.muted);
    }
}

/// What a client-local pointer landed on in the grid.
enum Hit {
    Item(usize),
}

/// Map a client-local pointer `(lx, ly)` to a grid cell, if any.
fn hit_cell(files:&Files,lx:i32,ly:i32)->Option<Hit>{
    if !files.viewport.contains(lx,ly){return None;}
    let cols=files.cols();
    let col=if files.view==browser_chrome::ViewKind::Details{0}else{(lx-files.viewport.x)/files.cell_width()};
    let row=(ly-files.viewport.y)/files.cell_height();
    if col>=cols || row>=files.rows(){return None;}
    let ci=(row*cols+col) as usize+files.scroll_row*cols as usize;
    if ci>=files.items.len(){return None;}
    Some(Hit::Item(ci))
}

/// The interaction mode: plain browsing, a
/// text-entry overlay (for New Folder / Rename), or a delete confirmation.
#[derive(Clone, PartialEq, Eq)]
enum Mode {
    Browse,
    Text { rename: bool, text: String },
    Location { filter:bool, text:String },
    Confirm,
    Preview,
}

/// A context-menu command.
#[derive(Clone, Copy)]
enum Action {
    OpenViewer,
    EditFile,
    NewFolder,
    Rename,
    Delete,
    Copy,
    Cut,
    Paste,
}

/// The fixed context-menu rows, in display order.
const MENU_ACTIONS: [(Action, &str); 8] = [
    (Action::OpenViewer, "Open"),
    (Action::EditFile, "View text"),
    (Action::NewFolder, "New Folder"),
    (Action::Rename, "Rename"),
    (Action::Delete, "Delete"),
    (Action::Copy, "Copy"),
    (Action::Cut, "Cut"),
    (Action::Paste, "Paste"),
];

/// Whether `a` is applicable given the current selection / clipboard state.
fn action_enabled(action: Action, files: &Files) -> bool {
    match action {
        Action::OpenViewer => files.single_index().is_some(),
        Action::EditFile => files.single_index().is_some_and(|idx| !files.items[idx].is_dir()),
        Action::NewFolder | Action::Paste => files.can_write(),
        Action::Rename => files.can_write() && files.single_index().is_some(),
        Action::Delete => files.can_write() && !files.selection.selected.is_empty(),
        Action::Copy => files.can_export(false),
        Action::Cut => files.can_export(true),
    }
}

#[derive(Clone)]
enum Message {
    Sync(Mode, [bool; 8]),
    Action(Action),
    Name(String),
    Confirm,
    Cancel,
    Consumed,
}
struct Controls {
    mode: Mode,
    enabled: [bool; 8],
    pending: Option<Message>,
}
impl Controls {
    // Pure canvas repaints do not change the retained model. In particular,
    // a DragDrop captures an SDK input revision before its asynchronous Data
    // arrives. An identical Sync would invalidate that context and cancel a
    // valid filename drop (or clipboard edit) depending on packet timing.
    fn sync_message(&self, mode: &Mode, enabled: [bool; 8]) -> Option<Message> {
        (self.mode != *mode || self.enabled != enabled)
            .then(|| Message::Sync(mode.clone(), enabled))
    }
}
impl Component for Controls {
    type Message = Message;
    fn update(&mut self, message: Message) {
        match message {
            Message::Sync(mode, enabled) => {
                self.mode = mode;
                self.enabled = enabled;
            }
            Message::Name(text) => {
                if let Mode::Text { text: current, .. } | Mode::Location { text: current, .. } = &mut self.mode {
                    *current = text;
                }
            }
            Message::Consumed => self.pending = None,
            message => self.pending = Some(message),
        }
    }
    fn view(&self) -> View<Message> {
        let menu = MENU_ACTIONS
            .iter()
            .enumerate()
            .map(|(i, (a, label))| {
                MenuItem::action(alloc::format!("command{}", i), *label, Message::Action(*a))
                    .disabled(!self.enabled[i])
            })
            .collect();
        let background = View::stack("browser", alloc::vec![]);
        let background = if matches!(self.mode, Mode::Browse) {
            background.context_menu(menu)
        } else {
            background
        };
        let dialog = match &self.mode {
            Mode::Text { rename, text } => Some(View::dialog(
                "filename",
                if *rename {
                    "Rename to:"
                } else {
                    "New folder name:"
                },
                View::input(
                    "name",
                    "Filename",
                    text.clone(),
                    Message::Name,
                    InputOptions {
                        max_chars: 255,
                        ..Default::default()
                    },
                )
                .on_submit(Message::Confirm),
                alloc::vec![
                    DialogAction::new("ok", "OK", Message::Confirm),
                    DialogAction::new("cancel", "Cancel", Message::Cancel)
                ],
                None,
                Some(Message::Cancel),
            )),
            Mode::Location { filter,text } => Some(View::dialog(
                "location-editor", if *filter {"Filter this folder"} else {"Go to location"},
                View::input("name",if *filter {"Name contains"}else{"Absolute Dunit path"},text.clone(),Message::Name,
                    InputOptions {max_chars:255,..Default::default()}).on_submit(Message::Confirm),
                alloc::vec![DialogAction::new("ok","Apply",Message::Confirm),DialogAction::new("cancel","Cancel",Message::Cancel)],
                None,Some(Message::Cancel),
            )),
            Mode::Confirm => Some(View::message_box(
                "delete",
                "Delete selected files?",
                "This removes the selected entries.",
                alloc::vec![
                    DialogAction::new("ok", "Delete", Message::Confirm),
                    DialogAction::new("cancel", "Cancel", Message::Cancel)
                ],
                Some("ok"),
                Some(Message::Cancel),
            )),
            _ => None,
        };
        View::modal("files", background, dialog)
    }
}
fn paint(window: &mut Window, files: &mut Files, chrome:&mut Chrome, font: &Font, icons: &Icons, mode: &Mode) {
    let (w, h) = window.size();
    chrome.update_layout(files,w as i32,h as i32);
    let mut pixels = alloc::vec![0;w as usize*h as usize];
    chrome.render(&mut pixels,w,h,font,files,icons,mode);
    checked(window.set_canvas(pixels, w, h), "canvas frame");
    let enabled = core::array::from_fn(|i| action_enabled(MENU_ACTIONS[i].0, files));
    if let Some(message) = window.component().sync_message(mode, enabled) {
        checked(window.update(message), "controls");
    }
}
fn palette_from_cfg(fcfg:&dwm_settings::FilesCfg)->(Palette,Color) {
    let pal = Palette {
        header_bg: col(fcfg.header_bg | 0xFF00_0000),
        status_bg: col(fcfg.status_bg | 0xFF00_0000),
        accent: col(fcfg.accent | 0xFF00_0000),
        label: col(fcfg.label | 0xFF00_0000),
        muted: col(fcfg.muted | 0xFF00_0000),
        sel_bg: col(fcfg.sel_bg),
    };
    let clear_bg = col((fcfg.bg_alpha << 24) | (fcfg.bg & 0x00FF_FFFF));
    (pal,clear_bg)
}
#[inline(never)]
fn open_browser() -> dunit::Result<(Window, Files)> {
    // 0) Load this app's config (apps/gui_files.toml). A missing/garbage file
    // yields the built-in baseline. The resolved values below actually drive the
    // color scheme, icon theme and background transparency (config→behavior).
    let fcfg = {
        let (theme, _) = dunit::ui::load_theme("")?;
        dwm_settings::FilesCfg::load_from_theme("gui_files", dunit::ui::shell_palette(&theme.tokens))
    };
    log(&alloc::format!(
        "gui_files: cfg from_file={} icon_theme={} bg={:#010X} accent={:#010X} bg_alpha={}",
        fcfg.from_file as u32,
        if fcfg.icon_theme.as_str().is_empty() {
            "<desktop>"
        } else {
            fcfg.icon_theme.as_str()
        },
        fcfg.bg,
        fcfg.accent,
        fcfg.bg_alpha,
    ));

    // Resolve the color scheme. Chrome colors are forced opaque; the base clear
    // carries the configured `bg_alpha` (a value < 255 makes the window
    // translucent, so ImportBuffer must advertise ARGB rather than XRGB).
    let (pal,clear_bg)=palette_from_cfg(&fcfg);
    let fmt = if fcfg.bg_alpha < 255 {
        PixelFormat::Argb8888
    } else {
        PixelFormat::Xrgb8888
    };
    let mut files = Files::new(pal, clear_bg);
    let args = dunit::args::args()?;
    let mut open_item: Option<String> = None;
    let mut initial_path: Option<&str> = None;
    let mut i = 1usize;
    while i < args.len() {
        if args[i] == "--open-item" && i + 1 < args.len() {
            open_item = Some(args[i + 1].clone());
            i += 2;
        } else {
            if initial_path.is_none() {
                initial_path = Some(args[i].as_str());
            }
            i += 1;
        }
    }
    if let Some(path) = initial_path {
        match dunit::transfer::File::open(path, true)
            .or_else(|error| {
                if matches!(error.0, dunit::errno::EPERM | dunit::errno::EACCES) {
                    dunit::transfer::File::open(path, false)
                } else {
                    Err(error)
                }
            })
            .and_then(|file| files.open_initial(file))
        {
            Ok(()) => {}
            Err(error) => files.error("Initial path", error),
        }
    }
    if let Some(target_name) = open_item {
        if let Some(idx) = files.items.iter().position(|it| it.name == target_name) {
            files.open(idx);
        }
    } else if dunit::fs::metadata("/m9_files_open_image").is_ok() {
        if let Ok(dir_file) = dunit::transfer::File::open("/assets/images", false) {
            if files.open_initial(dir_file).is_ok() {
                if let Some(idx) = files.items.iter().position(|it| it.name == "logo.bmp") {
                    files.open(idx);
                }
            }
        }
    }
    let window = ComponentWindow::open_themed_format(
        W, H,
        Controls { mode: Mode::Browse, enabled: [false; 8], pending: None },
        "", fmt, Some(browser_style),
    )?;
    let cfg = dwm_settings::FilesCfg::load_from_theme("gui_files",
        dunit::ui::shell_palette(window.theme_tokens().unwrap()));
    (files.pal,files.clear_bg) = palette_from_cfg(&cfg);
    Ok((window, files))
}
fn browser_style(_: &dunit::ui::Theme) -> dunit::ui::AppThemeStyle {
    dunit::ui::AppThemeStyle {
        overlay: "Stack#browser { width: fill; height: fill; background: #00000000; } Stack#files { width: fill; height: fill; background: #00000000; } Input#name { height: 30; }".into(),
        background: Some(Color::rgba(0,0,0,0)), font: None,
    }
}
#[inline(never)]
fn configured_icon_theme() -> String {
    let cfg = dwm_settings::FilesCfg::load("gui_files");
    let theme = if cfg.icon_theme.as_str().is_empty() {
        dwm_settings::load().desktop.icon_theme
    } else {
        cfg.icon_theme
    };
    String::from(theme.as_str())
}
#[inline(never)]
fn canvas_resources() -> dunit::Result<(Font, Icons)> {
    let theme = configured_icon_theme();
    let font = load_font()?;
    let icons = Icons::load(theme.as_str());
    Ok((font, icons))
}
fn can_prefetch(pending_repaint: bool, batch: usize, mode: &Mode, controls: &Mode) -> bool {
    if !pending_repaint || batch >= 64 {
        return false;
    }
    match mode {
        Mode::Text { rename: desired, .. } => {
            matches!(controls, Mode::Text { rename: active, .. } if active == desired)
        }
        Mode::Location { filter:desired,.. } => matches!(controls,Mode::Location{filter:active,..} if desired==active),
        _ => true,
    }
}

fn browser_command(window:&mut Window,chrome:&mut Chrome,files:&mut Files,transfers:&mut file_transfer::Transfers,mode:&mut Mode,action:BrowserCommand){
    if transfers.busy(){files.status="Finish the current file transfer first".into();return;}
    transfers.cancel_candidate();
    if !matches!(action,BrowserCommand::ToggleMenu(_)){chrome.dismiss_menu();}
    match action{
        BrowserCommand::Locate=>{if !files.restricted(){*mode=Mode::Location{filter:false,text:files.path.clone()};}}
        BrowserCommand::Filter=>*mode=Mode::Location{filter:true,text:files.filter.clone()},
        BrowserCommand::NewFolder=>{if files.can_write(){*mode=Mode::Text{rename:false,text:String::new()};}}
        BrowserCommand::Copy=>{if files.can_export(false){transfers.publish(window,files,false);}}
        BrowserCommand::Cut=>{if files.can_export(true){transfers.publish(window,files,true);}}
        BrowserCommand::Paste=>{if files.can_write(){transfers.paste(window,files);}}
        BrowserCommand::Rename=>{if action_enabled(Action::Rename,files){
            *mode=Mode::Text{rename:true,text:files.single_index().map(|idx|files.items[idx].name.clone()).unwrap_or_default()};
        }}
        BrowserCommand::Delete=>{if action_enabled(Action::Delete,files){*mode=Mode::Confirm;}}
        action=>chrome.apply(files,action),
    }
}

#[cfg(not(test))]
#[dunit::main]
fn main() -> dunit::Result<()> {
    let (mut font, mut icons) = canvas_resources()?;
    let (mut window, mut files) = open_browser()?;
    let mut mode = if files.preview.is_some(){Mode::Preview}else{Mode::Browse};
    let mut chrome=Chrome::new();
    chrome.discover_places();
    paint(&mut window, &mut files, &mut chrome, &font, &icons, &mode);
    log("gui_files: surface presented OK");
    let mut transfers = file_transfer::Transfers::start();
    checked(
        checked(window.transfers(), "opener client")
            .register_opener(dunit::transfer::Offer {
                formats: alloc::vec![dunit::transfer::Format::Files],
                actions: 1,
                preferred: dunit::transfer::Action::Copy,
            })
            .map_err(|e| dunit::Error(e.0)),
        "register opener",
    );
    let mut queued_event = None;
    let mut pending_repaint = false;
    let mut batch = 0;
    let mut theme_generation = window.theme_generation();
    loop {
        checked(
            transfers.sync(&mut window, &mode, &files),
            "drop target registration",
        );
        let event = if let Some(event) = queued_event.take() {
            Some(event)
        } else {
            checked(
                window.next_event(dunit::time::Duration::from_millis(if transfers.copying() {
                    0
                } else {
                    40
                })),
                "window event",
            )
        };
        let mut dirty = false;
        if window.theme_generation() != theme_generation {
            theme_generation = window.theme_generation();
            let cfg = dwm_settings::FilesCfg::load_from_theme("gui_files",
                dunit::ui::shell_palette(window.theme_tokens().unwrap()));
            let (palette, background) = palette_from_cfg(&cfg);
            chrome.apply_palette(&mut files, palette, background);
            // Keep the existing document/resources if a custom canvas font cannot be loaded.
            if let Ok((new_font, new_icons)) = canvas_resources() {
                font = new_font;
                icons = new_icons;
            }
            dirty = true;
        }
        match event {
            Some(WindowEvent::CloseRequested) => break,
            Some(WindowEvent::Resized { .. }) => {
                transfers.cancel_candidate();
                dirty = true;
                log("gui_files: reconfigured OK");
            }
            Some(WindowEvent::Transfer(mut event)) => {
                if event.message.kind == dunit::transfer::Kind::OpenData {
                    let result = event
                        .payload
                        .take()
                        .ok_or(dunit::transfer::Error(dunit::errno::EINVAL))
                        .and_then(|payload| files.open_received(payload.files));
                    let status = if result.is_ok() {
                        dunit::transfer::Status::Ok
                    } else {
                        dunit::transfer::Status::Failed
                    };
                    if let Err(error) = result {
                        files.error("Open document", error);
                    }
                    checked(
                        checked(window.transfers(), "opener client")
                            .complete(event.message.transfer, status)
                            .map_err(|e| dunit::Error(e.0)),
                        "complete open",
                    );
                    mode = if files.preview.is_some() {
                        Mode::Preview
                    } else {
                        Mode::Browse
                    };
                    dirty = true;
                }
                let status = files.status.clone();
                let generation = files.generation;
                let repaint = !matches!(
                    event.message.kind,
                    dunit::transfer::Kind::DragMotion
                        | dunit::transfer::Kind::DragEnter
                        | dunit::transfer::Kind::DragLeave
                );
                checked(
                    transfers.event(&mut window, &mut files, event),
                    "transfer event",
                );
                dirty |= repaint || status != files.status || generation != files.generation;
            }
            Some(WindowEvent::Input(input)) => {
                let kind = input.kind;
                let (x, y) = (input.x, input.y);
                let mods = input.y as u8;
                let ascii = input.value as u8;
                if kind == IN_FOCUS_IN || kind == IN_FOCUS_OUT {
                    transfers.focus(kind == IN_FOCUS_IN);
                    if kind==IN_FOCUS_OUT{dirty|=chrome.pointer_leave();dirty|=chrome.dismiss_menu();}
                } else if kind == IN_LEAVE {
                    transfers.cancel_candidate();
                    dirty|=chrome.pointer_leave();
                } else if kind == IN_SCROLL && matches!(mode, Mode::Preview) {
                    if let Some(preview) = &mut files.preview {
                        preview.row = (preview.row as i64 + i64::from(input.x))
                            .clamp(0, preview.text.lines().count().saturating_sub(1) as i64)
                            as usize;
                    }
                    dirty = true;
                } else if kind == IN_SCROLL && matches!(mode, Mode::Browse) {
                    files.scroll(input.x);
                    dirty = true;
                } else if kind == IN_MOVE && matches!(mode, Mode::Browse) {
                    dirty|=chrome.pointer_move(x,y);
                    if let Some(command)=chrome.move_zoom(&files,x){
                        browser_command(&mut window,&mut chrome,&mut files,&mut transfers,&mut mode,command);dirty=true;
                    }else{transfers.motion(&mut window, &mut files, x, y);}
                } else if kind == IN_UP
                    && input.pointer_button() == 0
                    && matches!(mode, Mode::Browse)
                {
                    if chrome.finish_zoom(){dirty=true;transfers.cancel_candidate();}
                    else if let Some((was_selected, index)) = transfers.release() {
                        if was_selected
                            && files.selection.selected.len() == 1
                            && input.pointer_modifiers() == 0
                        {
                            files.open(index);
                            dirty = true;
                        }
                    }
                } else if kind == IN_DOWN {
                    if matches!(mode, Mode::Browse)
                        && (input.pointer_button() == 1 || window.popup_state().is_none())
                    {
                        if input.pointer_button() == 1 {
                            let dismissed=chrome.dismiss_menu();
                            if let Some(Hit::Item(index)) = (!dismissed).then(||hit_cell(&files,x,y)).flatten() {
                                if !files.selected(index) {
                                    files.choose(index, 0);
                                }
                            }
                            dirty = true;
                        } else if input.pointer_button() == 0 {
                            let command=chrome.begin_zoom(&files,x,y).or_else(||chrome.hit(&files,&font,x,y));
                            if let Some(command)=command {
                                browser_command(&mut window,&mut chrome,&mut files,&mut transfers,&mut mode,command);
                                dirty=true;
                            } else if chrome.contains_list(&files,x,y) {
                            match hit_cell(&files, x, y) {
                                Some(Hit::Item(index)) => {
                                    let was_selected = files.selected(index);
                                    let modifiers = input.pointer_modifiers();
                                    if !was_selected || modifiers != 0 {
                                        files.choose(index, modifiers);
                                    }
                                    transfers.press(
                                        &files,
                                        index,
                                        x,
                                        y,
                                        was_selected && modifiers == 0,
                                    );
                                    dirty = true;
                                }
                                None => {
                                    files.clear_selection();
                                    dirty = true;
                                }
                            }
                            }
                        }
                    }
                } else if kind == IN_KEY {
                    let mut transition = None;
                    match &mut mode {
                        Mode::Text { .. } | Mode::Location { .. } => {}
                        Mode::Preview => {
                            if ascii == KEY_ESC {
                                files.preview = None;
                                transition = Some(Mode::Browse);
                            } else if mods & dunit::window::KEYMOD_CTRL != 0 && input.x == 0x2e {
                                transfers.publish_preview(&mut window, &mut files);
                                dirty = true;
                            }
                        }
                        Mode::Confirm => {}
                        Mode::Browse => {
                            let ctrl = mods & dunit::window::KEYMOD_CTRL != 0;
                            if ctrl
                                && mods
                                    & !(dunit::window::KEYMOD_CTRL | dunit::window::KEYMOD_SHIFT)
                                    == 0
                            {
                                match input.x {
                                    0x2e => transfers.publish(&mut window, &mut files, false),
                                    0x2d => transfers.publish(&mut window, &mut files, true),
                                    0x2f => transfers.paste(&mut window, &mut files),
                                    0x1e => files.select_all(),
                                    0x26 => browser_command(&mut window,&mut chrome,&mut files,&mut transfers,&mut mode,BrowserCommand::Locate),
                                    0x21 => browser_command(&mut window,&mut chrome,&mut files,&mut transfers,&mut mode,BrowserCommand::Filter),
                                    0x14 => browser_command(&mut window,&mut chrome,&mut files,&mut transfers,&mut mode,BrowserCommand::NewTab),
                                    0x11 => browser_command(&mut window,&mut chrome,&mut files,&mut transfers,&mut mode,BrowserCommand::CloseTab),
                                    0x23 => browser_command(&mut window,&mut chrome,&mut files,&mut transfers,&mut mode,BrowserCommand::ToggleHidden),
                                    0x31 if mods & dunit::window::KEYMOD_SHIFT !=0 => browser_command(&mut window,&mut chrome,&mut files,&mut transfers,&mut mode,BrowserCommand::NewFolder),
                                    0x49 => browser_command(&mut window,&mut chrome,&mut files,&mut transfers,&mut mode,BrowserCommand::CycleTab(false)),
                                    0x51 => browser_command(&mut window,&mut chrome,&mut files,&mut transfers,&mut mode,BrowserCommand::CycleTab(true)),
                                    0x0d|0x4e => {let level=files.zoom.saturating_add(1);browser_command(&mut window,&mut chrome,&mut files,&mut transfers,&mut mode,BrowserCommand::ZoomSet(level));}
                                    0x0c|0x4a => {let level=files.zoom.saturating_sub(1);browser_command(&mut window,&mut chrome,&mut files,&mut transfers,&mut mode,BrowserCommand::ZoomSet(level));}
                                    0x0f => browser_command(&mut window,&mut chrome,&mut files,&mut transfers,&mut mode,BrowserCommand::FocusOther),
                                    _ => {}
                                }
                                dirty = true;
                            } else if mods & dunit::window::KEYMOD_ALT !=0 && matches!(input.x,0x4b|0x4d|0x48){
                                let cmd=if input.x==0x4b{BrowserCommand::Back}else if input.x==0x4d{BrowserCommand::Forward}else{BrowserCommand::Up};
                                browser_command(&mut window,&mut chrome,&mut files,&mut transfers,&mut mode,cmd);
                                dirty=true;
                            } else if input.x==0x3f {
                                browser_command(&mut window,&mut chrome,&mut files,&mut transfers,&mut mode,BrowserCommand::Refresh);
                                dirty=true;
                            } else if input.x==0x3c && action_enabled(Action::Rename,&files){
                                transition=Some(Mode::Text{rename:true,text:files.single_index().map(|idx|files.items[idx].name.clone()).unwrap_or_default()});
                            } else if input.x==0x53 && action_enabled(Action::Delete,&files){
                                transition=Some(Mode::Confirm);
                            } else if ascii == KEY_ESC {
                                if !chrome.dismiss_menu() && !checked(
                                    transfers.cancel_operation(&mut window, &mut files),
                                    "cancel transfer",
                                ) {
                                    files.clear_selection();
                                }
                                dirty = true;
                            } else if matches!(
                                input.x,
                                0x47 | 0x4f | 0x48 | 0x50 | 0x4b | 0x4d | 0x49 | 0x51
                            ) && !files.items.is_empty()
                            {
                                let old = files.current_index().unwrap_or(0) as i64;
                                let cols = i64::from(files.cols());
                                let next = match input.x {
                                    0x47 => 0,
                                    0x4f => files.items.len() as i64 - 1,
                                    0x48 => old - cols,
                                    0x50 => old + cols,
                                    0x4b => old - 1,
                                    0x4d => old + 1,
                                    0x49 => old - cols * i64::from(files.rows()),
                                    _ => old + cols * i64::from(files.rows()),
                                };
                                files.choose(
                                    next.clamp(0, files.items.len() as i64 - 1) as usize,
                                    mods,
                                );
                                dirty = true;
                            } else if ascii == KEY_ENTER_LF || ascii == KEY_ENTER_CR {
                                if let Some(index) = files.current_index() {
                                    files.open(index);
                                    dirty = true;
                                }
                            }
                        }
                    }
                    if let Some(next) = transition {
                        mode = next;
                        dirty = true;
                    }
                }
            }
            _ => {}
        }
        if let Some(message) = window.component().pending.clone() {
            if let Mode::Text { text, .. } | Mode::Location {text,..} = &mut mode {
                if let Mode::Text { text: proposed, .. } | Mode::Location{text:proposed,..} = &window.component().mode {
                    *text = proposed.clone();
                }
            }
            match message {
                Message::Action(action) if action_enabled(action, &files) => match action {
                    Action::OpenViewer => {
                        if let Some(i) = files.single_index() {
                            if !files.open_with_app(i, false) {
                                files.open(i);
                            }
                        }
                    }
                    Action::EditFile => {
                        if let Some(i) = files.single_index() {
                            if !files.open_with_app(i, true) {
                                files.open(i);
                            }
                        }
                    }
                    Action::NewFolder => {
                        mode = Mode::Text {
                            rename: false,
                            text: String::new(),
                        }
                    }
                    Action::Rename => {
                        mode = Mode::Text {
                            rename: true,
                            text: files
                                .single_index()
                                .map(|i| files.items[i].name.clone())
                                .unwrap_or_default(),
                        }
                    }
                    Action::Delete => mode = Mode::Confirm,
                    Action::Copy => transfers.publish(&mut window, &mut files, false),
                    Action::Cut => transfers.publish(&mut window, &mut files, true),
                    Action::Paste => transfers.paste(&mut window, &mut files),
                },
                Message::Confirm => match &mode {
                    Mode::Text { rename, text } => {
                        if if *rename {
                            files.rename_selected(text)
                        } else {
                            files.make_dir(text)
                        } {
                            mode = Mode::Browse;
                        }
                    }
                    Mode::Location {filter,text}=>{
                        if *filter {files.filter=text.clone();files.apply_view();files.scroll_row=0;}
                        else {files.navigate(text);}
                        mode=Mode::Browse;
                    }
                    Mode::Confirm => {
                        files.delete_selected();
                        mode = Mode::Browse;
                    }
                    _ => {}
                },
                Message::Cancel => mode = Mode::Browse,
                _ => {}
            }
            checked(window.update(Message::Consumed), "consume action");
            dirty = true;
        } else if let (Mode::Text { text, .. } | Mode::Location {text,..}, Mode::Text { text: proposed, .. } | Mode::Location{text:proposed,..}) =
            (&mut mode, &window.component().mode)
        {
            *text = proposed.clone();
        }
        if files.preview.is_some() && matches!(mode, Mode::Browse) {
            mode = Mode::Preview;
        }
        dirty |= checked(transfers.service(&mut window, &mut files), "copy service");
        pending_repaint |= dirty;
        // Even a zero-timeout read dispatches input to the current view.
        // Sync a newly opened filename editor before taking its first key.
        if can_prefetch(pending_repaint, batch, &mode, &window.component().mode) {
            if let Some(event) = checked(
                window.next_event(dunit::time::Duration::from_millis(0)),
                "queued window event",
            ) {
                queued_event = Some(event);
                batch += 1;
                continue;
            }
        }
        if pending_repaint {
            paint(&mut window, &mut files, &mut chrome, &font, &icons, &mode);
            pending_repaint = false;
        }
        batch = 0;
    }
    window.close()
}

#[cfg(test)]
mod tests {
    use super::*;
    use dunit::text_clipboard::Command;
    use dunit::ui::{Application, Key, PopupCommand};

    #[test]
    fn compact_rename_drop_geometry() {
        let config=dwm_settings::validate_document(include_str!("../../../../assets/dwm/default.toml")).unwrap();
        let profile=dwm_settings::appearance::profile(include_str!("../../../../assets/dwm/sdk/dark.dss"),&config);
        let theme=dunit::ui::Theme::parse_shell(&profile,include_str!("../../../../assets/dwm/sdk/shell.dss"),
            include_str!("../../../../assets/dwm/sdk/base.dss"),
            "Stack#browser { width: fill; height: fill; background: #00000000; } Stack#files { width: fill; height: fill; background: #00000000; } Input#name { height: 30; }").unwrap();
        let font=dunit::ui::Font::parse(include_bytes!("../../../../assets/fonts/DejaVuSans.ttf").to_vec()).unwrap();
        let mut render=Renderer::new(font,theme.cascade,Color::rgba(0,0,0,0));
        let app=Application::new(Controls{
            mode:Mode::Text{rename:true,text:".anchor".into()},
            enabled:[true;8],pending:None,
        }).unwrap();
        render.render_application(&app,500,600).unwrap();
        assert_eq!(render.hit_key(110.,300.),Some("name"),"{:?}",render.widget_rect("name"));
    }

    #[test]
    fn queued_rename_select_all_is_visible_to_copy() {
        let enabled = [true; 8];
        let mut app = Application::new(Controls {
            mode: Mode::Browse,
            enabled,
            pending: None,
        })
        .unwrap();
        assert!(app.open_context_menu("browser", None));
        app.popup_command(PopupCommand::Home).unwrap();
        for _ in 0..3 {
            app.popup_command(PopupCommand::Down).unwrap();
        }
        assert!(app.key(Key::plain(' ')).unwrap());
        assert!(matches!(
            app.component().pending.as_ref(),
            Some(Message::Action(Action::Rename))
        ));
        let mode = Mode::Text {
            rename: true,
            text: String::from("matrix-fixture"),
        };
        app.update(Message::Consumed).unwrap();

        // Ctrl+A is already queued. With the old prefetch condition it reaches
        // Browse; the following Sync focuses the editor but cannot replay A.
        let prefetch = can_prefetch(true, 0, &mode, &app.component().mode);
        if !prefetch {
            app.update(Message::Sync(mode.clone(), enabled)).unwrap();
        }
        let select_all = Key::from_native(0x1e, 1, dunit::window::KEYMOD_CTRL).unwrap();
        app.key(select_all).unwrap();
        if prefetch {
            app.update(Message::Sync(mode, enabled)).unwrap();
        }

        // At Ctrl+C, assert the real SDK input context, not a clipboard read.
        assert_eq!(Command::from_scancode(0x2e), Some(Command::Copy));
        let input = app.input_context().expect("filename input focused");
        assert_eq!(input.key, "name");
        assert!(!input.editor().selection().is_empty());
    }

    #[test]
    fn unchanged_canvas_repaint_preserves_deferred_filename_drop() {
        let mode = Mode::Text { rename: true, text: String::new() };
        let enabled = [true; 8];
        let mut app = Application::new(Controls {
            mode: mode.clone(),
            enabled,
            pending: None,
        }).unwrap();
        // The SDK captures this context on DragDrop; Data may arrive after
        // Files paints its canvas rather than in the same IPC batch.
        let context = app.text_drop_context("name", 0).unwrap();
        if let Some(message) = app.component().sync_message(&mode, enabled) {
            app.update(message).unwrap();
        }
        assert!(app.input_context_current(&context));
        assert!(app.insert_at_context(&context, "browser").unwrap());
        assert_eq!(app.input_context().unwrap().editor().text(), "browser");
        assert!(matches!(&app.component().mode, Mode::Text {text,..} if text == "browser"));

        // A genuine model transition must still invalidate stale data.
        let context = app.text_drop_context("name", 0).unwrap();
        let message = app.component().sync_message(&Mode::Browse, enabled).unwrap();
        app.update(message).unwrap();
        assert!(!app.input_context_current(&context));
        assert!(!app.insert_at_context(&context, "stale").unwrap());
    }

    #[test]
    fn prefetch_only_stops_for_an_unsynced_filename_editor() {
        let rename = Mode::Text {
            rename: true,
            text: String::from("fixture"),
        };
        let edited = Mode::Text {
            rename: true,
            text: String::from("edited"),
        };
        let new_folder = Mode::Text {
            rename: false,
            text: String::new(),
        };
        assert!(!can_prefetch(true, 0, &rename, &Mode::Browse));
        assert!(!can_prefetch(true, 0, &new_folder, &Mode::Browse));
        assert!(!can_prefetch(true, 0, &new_folder, &rename));
        assert!(can_prefetch(true, 63, &rename, &edited));
        assert!(can_prefetch(true, 0, &new_folder, &new_folder));
        assert!(can_prefetch(true, 0, &Mode::Confirm, &Mode::Browse));
        assert!(can_prefetch(true, 0, &Mode::Browse, &rename));
        assert!(!can_prefetch(false, 0, &rename, &rename));
        assert!(!can_prefetch(true, 64, &rename, &rename));
    }
}
