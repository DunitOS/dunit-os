//! Macintosh-inspired native retained SDK view. The model still owns all
//! settings, validation, source-preserving saves and desktop reload requests.
use super::*;
use alloc::{format, string::ToString};
use core::fmt::Write;
use dunit::ui::{Align, Attrs, InputOptions, SelectOption, Sizing, SliderOptions};

#[derive(Clone)]
pub(super) struct ThemePreview {
    pub candidate: alloc::boxed::Box<Settings>,
    pub artwork: Option<settings_art::Art>,
}
impl ThemePreview {
    #[inline(never)]
    pub(super) fn new(candidate: &Settings, previous: Option<&Self>) -> Self {
        // Only a previously successful raster with exactly the same resolved
        // scalar inputs is reusable. Explicit refreshes pass no previous card
        // so changed resources at a stable path are re-read.
        let artwork = previous
            .filter(|old| old.candidate.same_values(candidate))
            .and_then(|old| old.artwork.clone())
            .or_else(|| settings_art::preview(candidate));
        Self { candidate: alloc::boxed::Box::new(*candidate), artwork }
    }

    pub(super) fn matches_current(&self, current: &Settings) -> bool {
        self.candidate.same_values(current)
    }
}
const MAX_STYLED_COLORS:usize=512;

fn color_class(color:u32)->String{format!("tone-{:08X}",color)}
fn color_hex(color:u32)->String{if color>>24==255{format!("#{:06X}",color&0xffffff)}else{format!("#{:08X}",color)}}
fn rgba_hex(color:u32)->String{format!("#{:08X}",color.rotate_left(8))}
/// Real palette and configured theme preview colors, frozen in the window's
/// checked app stylesheet. A changed palette can still be selected by its
/// actual HEX value; previews for newly discovered colors become available on
/// reopening rather than displaying a fabricated approximation.
pub(super) fn prepare_style(app:&mut App)->String{
    let mut colors=Vec::new();
    for color in app.palette.iter().copied()
        .chain((0..NCOLORS).map(|i|color_get(&app.s.theme,i)))
        .chain(app.theme_previews.iter().flatten().flat_map(|preview|(0..NCOLORS).map(|i|color_get(&preview.candidate.theme,i)))){
        if colors.len()<MAX_STYLED_COLORS && !colors.contains(&color){colors.push(color);}
    }
    app.style_colors=colors;
    let mut sheet=String::from(include_str!("settings.dss"));
    for &color in &app.style_colors{
        let name=color_class(color);let rgba=rgba_hex(color);
        let _=writeln!(sheet,"Text.{name}, Row.{name}, Column.{name}, Button.{name} {{ background: {rgba}; }}");
    }
    sheet
}
fn fixed(w:f32,h:f32)->Attrs{Attrs{width:Sizing::Px(w),height:Sizing::Px(h),..Default::default()}}
fn flexible()->Attrs{Attrs{width:Sizing::Grow(1.),height:Sizing::Grow(1.),..Default::default()}}
fn grow_width()->Attrs{Attrs{width:Sizing::Grow(1.),..Default::default()}}
#[inline(never)]
fn row(key:impl Into<String>,children:Vec<View<Message>>)->View<Message>{
    View::row(key,children).class("setting-row").layout(Attrs{
        width:Sizing::Grow(1.),height:Sizing::Px(32.),cross_align:Align::Center,spacing:8.,..Default::default()
    })
}
#[inline(never)]
fn text(key:impl Into<String>,value:impl Into<String>)->View<Message>{
    View::text(key,value).class("setting-label")
}
#[inline(never)]
fn value(key:impl Into<String>,value:impl Into<String>)->View<Message>{
    View::text(key,value).class("setting-value")
}
#[inline(never)]
fn hint(key:impl Into<String>,value:impl Into<String>)->View<Message>{View::text(key,value).class("hint")}
#[inline(never)]
fn line(key:impl Into<String>)->View<Message>{View::row(key,Vec::new()).class("separator-row")}
#[inline(never)]
fn card(key:impl Into<String>,children:Vec<View<Message>>)->View<Message>{
    View::column(key,children).class("card").layout(grow_width())
}
#[inline(never)]
fn heading(key:impl Into<String>,label:impl Into<String>)->View<Message>{View::text(key,label).class("section-title")}
#[inline(never)]
fn step(key:impl Into<String>,label:&str,action_value:Action)->View<Message>{
    action(key,label,action_value).class("step")
}
#[inline(never)]
fn left_label(key:impl Into<String>,label:impl Into<String>)->View<Message>{text(key,label).layout(grow_width())}
#[inline(never)]
fn right_value(key:impl Into<String>,val:impl Into<String>,w:f32)->View<Message>{value(key,val).layout(fixed(w,26.))}

const GROUPS:&[(&str,&[usize])]=&[
    ("Personalize",&[0,5]),
    ("Desktop",&[2,3,1]),
    ("Interface",&[6,7,8,9,10]),
    ("Automation",&[4,11,12]),
];
const KEYWORDS:[&str;13]=[
    "theme themes preset light dark nord mac os color colour accent palette swatch title bar border desktop background gradient blur window menu task button minimize maximize",
    "animations animation motion effects transitions background blur gradient round rounded window content corner radius shadow duration widget glass opacity",
    "desktop dock panel height title bar geometry width layout size position",
    "display displays screen monitor resolution mode boot width height",
    "lua script scripts layout runner timeout window policy automation",
    "theme presets macos light mojave dark nord green tea frost symbolic palette overlay import full desktop",
    "panels panel dock components source settings separator clock launcher menu",
    "typography font text desktop sdk palette source styling icons wallpaper",
    "widgets widget desktop cards source",
    "keyboard keys bindings keybindings shortcuts hotkey source",
    "window rules window management source application",
    "lua event hook script animation source",
    "desktop profile profiles system user persist import full document source",
];
pub(super) fn matches_page(index:usize,query:&str)->bool{
    let q=query.trim().to_lowercase();
    if q.is_empty(){return true;}
    let haystack=format!("{} {}",PAGES[index].to_lowercase(),KEYWORDS[index]);
    q.split_whitespace().all(|word|haystack.contains(word))
}
#[inline(never)]
fn nav_item(app:&App,index:usize)->View<Message>{
    let selected=app.page==index;
    let icon=if let Some(art)=app.icons.get(index).and_then(Option::as_ref){
        View::image(format!("navicon{index}"),PAGES[index],art.clone()).layout(fixed(24.,24.))
    }else{
        // A missing theme resource stays blank, never a fabricated symbol.
        View::text(format!("navicon{index}"),"").layout(fixed(24.,24.)).tooltip("Icon unavailable")
    };
    let row=View::row(format!("navrow{index}"),alloc::vec![
        icon,
        View::text(format!("navcaption{index}"),PAGES[index]).class("nav-caption").class(if selected{"nav-caption-selected"}else{"nav-caption-normal"}).layout(grow_width()),
    ]).class("nav-row").class(if selected{"nav-selected"}else{"nav-normal"}).layout(Attrs{
        width:Sizing::Grow(1.),height:Sizing::Px(30.),cross_align:Align::Center,..Default::default()
    });
    let click=action(format!("page{index}"),PAGES[index],Action::SelectPage(index)).class("nav-hit").tooltip(PAGES[index]).layout(flexible());
    View::stack(format!("navtile{index}"),alloc::vec![row,click]).class("nav-item").layout(Attrs{height:Sizing::Px(30.),width:Sizing::Grow(1.),..Default::default()})
}
#[inline(never)]
fn sidebar(app:&App)->View<Message>{
    let mut nav=Vec::new();
    let searching=!app.search.trim().is_empty();
    if searching{
        nav.push(View::text("search-results","Search results").class("nav-section"));
        for i in 0..PAGES.len(){if matches_page(i,&app.search){nav.push(nav_item(app,i));}}
        if nav.len()==1{nav.push(hint("no-search-results","No matching settings."));}
    }else{
        for(group,indices)in GROUPS{
            nav.push(View::text(format!("group{}",indices[0]),*group).class("nav-section"));
            for &index in *indices{nav.push(nav_item(app,index));}
        }
    }
    let mut search=alloc::vec![
        View::input("search","Search settings",app.search.clone(),Message::Search,InputOptions{placeholder:"Search".into(),max_chars:80,..Default::default()}).layout(grow_width())
    ];
    if searching{search.push(View::button("clearsearch","×",Message::Search(String::new())).class("search-clear").tooltip("Clear search"));}
    View::column("sidebar",alloc::vec![
        View::row("search-row",search).layout(Attrs{width:Sizing::Grow(1.),height:Sizing::Px(29.),..Default::default()}),
        View::scroll("navigation","Settings categories",alloc::vec![View::column("pages",nav)]).layout(flexible())
    ]).layout(Attrs{width:Sizing::Px(237.),height:Sizing::Grow(1.),..Default::default()})
}
fn theme_name(path:&str)->String{
    let name=path.rsplit('/').next().unwrap_or(path).trim_end_matches(".toml");
    match name{
        "macos-light"=>"Light".into(),
        "mojave-dark"=>"Dark".into(),
        "nord"=>"Nord".into(),
        "green-tea"=>"Green Tea".into(),
        "Dunit-Frost"=>"Frost".into(),
        "symbolic-dark"=>"Symbolic Dark".into(),
        "iceland-desktop"=>"Iceland".into(),
        _=>name.replace('-', " "),
    }
}
fn apply_tone(v:View<Message>,color:u32)->View<Message>{v.class(color_class(color))}
#[inline(never)]
fn preview_graphic(app:&App,index:usize,label:&str,selected:bool)->View<Message>{
    let preview=app.theme_previews.get(index).and_then(Option::as_ref);
    if let Some(art)=preview.and_then(|p|p.artwork.as_ref()){
        View::image(format!("pvscene{index}"),format!("Rendered {label} desktop configuration"),art.clone())
            .class("preview-scene").class(if selected{"preview-selected"}else{"preview-idle"})
            .layout(fixed(settings_art::PREVIEW_W as f32,settings_art::PREVIEW_H as f32))
    }else{
        View::column(format!("pvscene{index}"),alloc::vec![hint(format!("pv-unavailable{index}"),if preview.is_some(){"Preview unavailable"}else{"Invalid theme"})]).class("preview-scene")
    }
}
#[inline(never)]
fn preview_label(index:usize,label:&str)->View<Message>{
    let label=View::text(format!("pvname{index}"),label).class("preview-name");
    View::row(format!("pvlabelrow{index}"),alloc::vec![label]).class("preview-label-row").layout(Attrs{width:Sizing::Grow(1.),height:Sizing::Px(15.),main_align:Align::Center,..Default::default()})
}
#[inline(never)]
fn preview_visual(app:&App,index:usize,label:&str,selected:bool)->View<Message>{
    let mut parts=Vec::new();
    parts.push(preview_graphic(app,index,label,selected));
    parts.push(preview_label(index,label));
    View::column(format!("pvcontents{index}"),parts).class("preview-contents").layout(flexible())
}
#[inline(never)]
fn preview_button(app:&App,index:usize,label:&str,selected:bool)->View<Message>{
    let full = app.theme_full_desktop.get(index).copied().unwrap_or(false);
    action(format!("overlay{index}"),label,if full { Action::ImportDesktop(index) } else { Action::ImportTheme(index) }).class("preview-hit")
        .class(if selected{"preview-picked"}else{"preview-idle"})
        .disabled(app.theme_previews.get(index).and_then(Option::as_ref).is_none())
        .tooltip(app.themes[index].clone()).layout(flexible())
}
#[inline(never)]
fn preview_card(app:&App,index:usize)->View<Message>{
    let label=theme_name(&app.themes[index]);
    let selected=theme_selected(app,index);
    let mut children=Vec::new();
    children.push(preview_visual(app,index,&label,selected));
    children.push(preview_button(app,index,&label,selected));
    View::stack(format!("preview{index}"),children).class("theme-tile").layout(fixed(112.,85.))
}
fn theme_selected(app:&App,index:usize)->bool{
    if app.theme_full_desktop.get(index).copied().unwrap_or(false) {
        app.theme_full_active.get(index).copied().unwrap_or(false)
    } else {
        app.theme_previews.get(index).and_then(Option::as_ref).is_some_and(|p|p.matches_current(&app.s))
    }
}
fn preferred_themes(app:&App)->Vec<usize>{
    let mut out=Vec::new();
    for name in ["macos-light.toml","mojave-dark.toml","nord.toml"]{
        if let Some(i)=app.themes.iter().position(|p|p.rsplit('/').next()==Some(name)){
            if app.theme_previews.get(i).is_some_and(Option::is_some){out.push(i);}
        }
    }
    for i in 0..app.themes.len(){
        if out.len()>=3{break;}
        if !out.contains(&i)&&!app.theme_full_desktop.get(i).copied().unwrap_or(false)&&app.theme_previews.get(i).is_some_and(Option::is_some){out.push(i);}
    }
    out
}
fn accent_indices(app:&App)->Vec<usize>{
    // Suggest representative hues *from the configured editable palette*.
    // The full dropdown below retains every original palette choice.
    const TARGETS:[u32;8]=[0x168afa,0x9656d3,0xf578b7,0xff5655,0xf7973f,0xecc546,0x55b578,0x888888];
    let mut picks=Vec::new();
    for target in TARGETS{
        let distance=|color:u32|{
            [0,8,16].iter().map(|shift|{
                let a=((color>>shift)&255)as i32;let b=((target>>shift)&255)as i32;
                (a-b)*(a-b)
            }).sum::<i32>()
        };
        if let Some((i,_))=app.palette.iter().enumerate().filter(|(i,c)|!picks.contains(i)&&app.style_colors.contains(c)).min_by_key(|(_,c)|distance(**c)){
            picks.push(i);
        }
    }
    let active=app.color_idx[8];
    if !picks.contains(&active)&&app.palette.get(active).is_some_and(|color|app.style_colors.contains(color)){
        if picks.len()==8{picks.pop();}picks.push(active);
    }
    picks
}
#[inline(never)]
fn accent_chips(app:&App)->View<Message>{
    let chips=accent_indices(app).into_iter().map(|index|{
        let color=app.palette[index];
        apply_tone(action(format!("accent{index}"),color_hex(color),Action::ColorChoose(8,index))
            .class("accent-chip").class(if app.color_idx[8]==index{"accent-picked"}else{"accent-unpicked"})
            .layout(fixed(17.,17.)).tooltip(color_hex(color)),color)
    }).collect();
    View::row("accentchips",chips).class("swatch-row").layout(Attrs{height:Sizing::Px(28.),cross_align:Align::Center,spacing:4.,..Default::default()})
}
#[inline(never)]
fn color_select(app:&App,i:usize)->View<Message>{
    let current=app.color_idx[i].to_string();
    let options=app.palette.iter().enumerate().map(|(index,color)|SelectOption::new(index.to_string(),color_hex(*color))).collect();
    View::<String>::select(format!("colorvalue{i}"),COLOR_LABELS[i],Some(&current),options,|key|key)
        .map_messages(move |key|Message::Action(Action::ColorChoose(i,key.parse().unwrap_or(usize::MAX))))
        .class("compact-select").layout(fixed(112.,28.))
}
#[inline(never)]
fn color_row(app:&App,i:usize)->View<Message>{
    let color=color_get(&app.s.theme,i);
    let swatch=View::text(format!("swatch{i}"),"").class("swatch-box").layout(fixed(22.,22.));
    let swatch=if app.style_colors.contains(&color){apply_tone(swatch,color)}else{swatch.disabled(true).tooltip("Color swatch available after reopening")};
    row(format!("colorrow{i}"),alloc::vec![
        left_label(format!("colorlabel{i}"),COLOR_LABELS[i]),
        swatch,step(format!("prev{i}"),"‹",Action::ColorPrev(i)),
        color_select(app,i),step(format!("next{i}"),"›",Action::ColorNext(i)),
    ])
}
#[inline(never)]
fn toggle_row(key:impl Into<String>,switch_key:impl Into<String>,label:&str,checked:bool,a:Action)->View<Message>{
    let key=key.into();
    row(key.clone(),alloc::vec![
        left_label(format!("{key}-label"),label),
        View::switch(switch_key,label,checked,Message::Action(a)).class("compact-switch").layout(fixed(45.,29.)),
    ])
}
#[inline(never)]
fn int_row(app:&App,i:usize)->View<Message>{
    let spec=&INT_SPECS[i];let current=int_get(&app.s,i);
    // Keep an out-of-range value accurately visible; changing the native
    // slider or stepper still applies the existing validated range.
    let min=spec.min.min(current) as i64;let max=spec.max.max(current) as i64;
    let slider=View::<i64>::slider(format!("geometryslider{i}"),spec.label,i64::from(current),SliderOptions::new(min,max,1),|n|n)
        .map_messages(move |n|Message::Action(Action::IntSet(i,n as i32))).class("compact-slider").layout(fixed(130.,27.));
    row(format!("geometryrow{i}"),alloc::vec![
        left_label(format!("geometrylabel{i}"),spec.label),slider,
        step(format!("less{i}"),"−",Action::IntDelta(i,-spec.step)),
        right_value(format!("number{i}"),current.to_string(),43.),
        step(format!("more{i}"),"+",Action::IntDelta(i,spec.step)),
    ])
}
#[inline(never)]
fn advanced_colors(app:&App)->Vec<View<Message>> {
    let mut colors=Vec::new();
    colors.push(heading("custom-colors-heading","Window and desktop colors"));
    for i in 0..NCOLORS{colors.push(line(format!("color-divider{i}")));colors.push(color_row(app,i));}
    let mut fields=Vec::new();
    fields.push(card("all-colors",colors));
    fields
}
// Keep the full desktop preview in Themes. The compact Appearance shortcut
// avoids a fourth deeply nested view on the small native application stack.
#[inline(never)]
fn iceland_profile_row(app:&App,i:usize)->View<Message>{
    let selected=theme_selected(app,i);
    let mut fields=Vec::new();
    fields.push(left_label("desktop-profile-name",if selected { "Iceland · Active desktop profile" } else { "Iceland · Desktop with widgets" }));
    fields.push(action("desktop-profile-apply",if selected { "Active" } else { "Apply Profile" },Action::ImportDesktop(i))
        .class(if selected { "primary" } else { "ordinary" })
        .disabled(selected || !app.theme_full_desktop.get(i).copied().unwrap_or(false)));
    row("desktop-profile-preview",fields)
}
#[inline(never)]
fn appearance(app:&App)->Vec<View<Message>>{
    if app.advanced_colors{return advanced_colors(app);}
    let mut children=Vec::new();
    let themes=preferred_themes(app);
    let mut style_rows=Vec::new();
    if !themes.is_empty(){
        let mut tiles=Vec::new();
        tiles.push(left_label("appearancetype","Appearance"));
        for i in themes{tiles.push(preview_card(app,i));}
        style_rows.push(View::row("appearancecards",tiles).class("theme-row").layout(Attrs{width:Sizing::Grow(1.),height:Sizing::Px(87.),cross_align:Align::Center,spacing:4.,..Default::default()}));
    }else{style_rows.push(hint("no-theme-previews",app.themes_listing_status));}
    style_rows.push(line("appearance-line"));
    let mut accent=Vec::new();
    accent.push(left_label("accent-label","Accent color"));accent.push(accent_chips(app));accent.push(color_select(app,8));
    style_rows.push(row("accentpick",accent));
    style_rows.push(line("selection-line"));
    style_rows.push(color_row(app,12));
    style_rows.push(line("themes-line"));
    style_rows.push(row("all-themes-row",alloc::vec![
        left_label("theme-choice-label","Installed themes"),
        action("all-themes","All Themes…",Action::SelectPage(5)),
    ]));
    if let Some(i)=app.themes.iter().position(|path| BUNDLED_THEME_PROFILES.contains(&path.as_str())) {
        style_rows.push(line("desktop-profile-divider"));
        style_rows.push(iceland_profile_row(app,i));
    }
    children.push(card("appearance-card",style_rows));
    let mut fx=Vec::new();
    fx.push(toggle_row("appearanceblur","quick-effect0","Background blur",app.s.effects.blur,Action::Toggle(0)));
    fx.push(line("quick-effect-divider"));
    fx.push(toggle_row("appearancegradient","quick-effect1","Gradient fills",app.s.effects.gradient,Action::Toggle(1)));
    fx.push(line("quick-motion-divider"));
    fx.push(toggle_row("appearanceanim","quick-effect2","Animations",app.s.effects.anim,Action::Toggle(2)));
    children.push(card("quick-effects",fx));
    let mut options=Vec::new();
    options.push(int_row(app,3));
    options.push(line("radius-line"));
    options.push(int_row(app,4));
    options.push(line("shadow-line"));
    options.push(row("advanced-color-link",alloc::vec![left_label("advanced-colors-label","Advanced window and desktop colors"),action("advanced-colors","›",Action::AdvancedColors(true)).tooltip("Edit all 17 colors").class("disclosure")]));
    children.push(card("window-appearance",options));
    children
}
#[inline(never)]
fn motion(app:&App)->Vec<View<Message>>{
    let mut toggles=Vec::new();
    for(i,label)in TOGGLE_LABELS.iter().take(3).enumerate(){
        if i>0{toggles.push(line(format!("effect-divider{i}")));}
        toggles.push(toggle_row(format!("effectrow{i}"),format!("effect{i}"),label,toggle_get(&app.s.effects,i),Action::Toggle(i)));
    }
    let mut geometry=alloc::vec![heading("motion-geometry-heading","Window effects")];
    for i in 3..6{if i>3{geometry.push(line(format!("geometry-divider{i}")));}geometry.push(int_row(app,i));}
    let mut glass=Vec::new();
    glass.push(heading("glass-heading","Rounded windows & glass"));
    glass.push(toggle_row("effectrow3","effect3",TOGGLE_LABELS[3],app.s.effects.round_window_content,Action::Toggle(3)));
    for i in 6..NINTS {
        glass.push(line(format!("geometry-divider{i}")));
        glass.push(int_row(app,i));
    }
    glass.push(hint("glass-help","Use −1 to inherit the main corner radius. Glass edge opacity 0 disables the highlight."));
    let mut cards=Vec::new();
    cards.push(card("effect-toggles",toggles));
    cards.push(card("motion-geometry",geometry));
    cards.push(card("glass-controls",glass));
    cards
}
#[inline(never)]
fn desktop_geometry(app:&App)->Vec<View<Message>>{
    let mut settings=alloc::vec![heading("geometry-heading","Panel and window geometry")];
    for i in 0..3{if i>0{settings.push(line(format!("geometry-divider{i}")));}settings.push(int_row(app,i));}
    alloc::vec![card("geometry-card",settings),hint("geometry-help","Panels, dock components and window rules are available in the advanced sections.")]
}
#[inline(never)]
fn displays(app:&App)->Vec<View<Message>>{
    let current=RES_PRESETS.iter().position(|&(w,h)|w==app.s.display.width&&h==app.s.display.height);
    let selected=current.map(|i|i.to_string());
    let label=if current.is_none(){format!("{} × {} (custom)",app.s.display.width,app.s.display.height)}else{"Desktop resolution".into()};
    let options=RES_PRESETS.iter().enumerate().map(|(i,&(w,h))|SelectOption::new(i.to_string(),if i==0{"Keep boot mode".into()}else{format!("{w} × {h}")})).collect();
    let select=View::<String>::select("resolutionvalue",label,selected.as_deref(),options,|k|k)
        .map_messages(|k|Message::Action(Action::ResSelect(k.parse().unwrap_or(usize::MAX))))
        .class("compact-select").layout(fixed(160.,28.));
    alloc::vec![card("display-card",alloc::vec![
        row("resolution",alloc::vec![left_label("resolutionlabel","Desktop resolution"),step("resprev","‹",Action::ResPrev),select,step("resnext","›",Action::ResNext)]),
        line("resolution-separator"),
        hint("resolutionhint","On supported display backends the desktop rebuilds buffers after a mode change. Fixed boot framebuffers may retain their original resolution.")
    ])]
}
#[inline(never)]
fn script_layout_row(app:&App)->View<Message>{
    let current=app.script_layouts.iter().position(|path|path==app.s.scripts.layout.as_str());
    let choice=current.map(|i|i.to_string());
    let current_name=app.s.scripts.layout.as_str().rsplit('/').next().unwrap_or("");
    let select=if app.script_layouts.is_empty(){
        right_value("layoutvalue",current_name,150.)
    }else{
        let options=app.script_layouts.iter().enumerate().map(|(i,path)|SelectOption::new(i.to_string(),path.rsplit('/').next().unwrap_or(path))).collect();
        View::<String>::select("layoutvalue",current_name,choice.as_deref(),options,|k|k)
            .map_messages(|k|Message::Action(Action::ScriptSelect(k.parse().unwrap_or(usize::MAX))))
            .class("compact-select").layout(fixed(150.,28.))
    };
    let mut fields=Vec::new();
    fields.push(left_label("layoutlabel","Layout script"));
    fields.push(step("layoutprev","‹",Action::ScriptLayout(-1)).disabled(app.script_layouts.is_empty()));
    fields.push(select);
    fields.push(step("layoutnext","›",Action::ScriptLayout(1)).disabled(app.script_layouts.is_empty()));
    row("layout",fields)
}
#[inline(never)]
fn script_timeout_row(app:&App)->View<Message>{
    let t=i64::from(app.s.scripts.timeout_ms);
    let mut fields=Vec::new();
    fields.push(left_label("timeoutlabel","Runner timeout (ms)"));
    fields.push(View::<i64>::slider("timeoutslider","Runner timeout (ms)",t,SliderOptions::new(50.min(t),5000.max(t),1),|n|n)
        .map_messages(|n|Message::Action(Action::ScriptTimeoutSet(n.max(0)as u32))).class("compact-slider").layout(fixed(130.,27.)));
    fields.push(step("timeoutless","−",Action::ScriptTimeout(-50)));
    fields.push(right_value("timeoutvalue",app.s.scripts.timeout_ms.to_string(),49.));
    fields.push(step("timeoutmore","+",Action::ScriptTimeout(50)));
    row("timeout",fields)
}
#[inline(never)]
fn lua_layout(app:&App)->Vec<View<Message>>{
    let mut rows=Vec::new();
    rows.push(toggle_row("scripts-toggle-row","scriptsenabled","Lua window policy",app.s.scripts.enabled,Action::ScriptsToggle));
    rows.push(line("script-divider1"));
    rows.push(script_layout_row(app));
    rows.push(hint("scriptsdirectory",app.scripts_directory.clone()));
    rows.push(hint("scriptsstatus",app.scripts_listing_status));
    rows.push(line("script-divider2"));
    rows.push(script_timeout_row(app));
    rows.push(line("script-divider3"));
    rows.push(text("runnerlabel","Runner (read-only)"));
    rows.push(hint("runner",app.s.scripts.runner.as_str()));
    alloc::vec![card("scripts-card",rows)]
}
#[inline(never)]
fn themes(app:&App)->Vec<View<Message>>{
    let mut rows=alloc::vec![heading("theme-library-title","Installed theme documents"),hint("themesdirectory",app.s.desktop.themes.as_str()),hint("themesstatus",app.themes_listing_status)];
    for(i,path)in app.themes.iter().enumerate(){
        let valid=app.theme_previews.get(i).is_some_and(Option::is_some);
        let full=app.theme_full_desktop.get(i).copied().unwrap_or(false);
        rows.push(line(format!("theme-divider{i}")));
        rows.push(View::row(format!("theme{i}"),alloc::vec![
            preview_card(app,i),
            View::column(format!("theme-description{i}"),alloc::vec![text(format!("theme-name{i}"),path.rsplit('/').next().unwrap_or(path)),hint(format!("theme-type{i}"),if full { if theme_selected(app,i) { "Active desktop profile" } else { "Complete desktop profile" } } else if valid{"Theme overlay"}else{"Invalid theme document"})]).layout(grow_width()),
            action(format!("import{i}"),"Full Desktop…",Action::ImportDesktop(i)).disabled(!full).tooltip(if full{"Validate and import a complete desktop document"}else{"Requires a complete desktop document with an application registry"}),
        ]).layout(Attrs{height:Sizing::Px(91.),width:Sizing::Grow(1.),cross_align:Align::Center,spacing:10.,..Default::default()}));
    }
    alloc::vec![card("theme-library",rows)]
}
#[inline(never)]
fn profiles(app:&App)->Vec<View<Message>>{
    let mut rows=alloc::vec![
        heading("profile-title","Complete desktop profile"),
        hint("profilehint","Complete profiles replace panels, widgets, registry, rules and settings."),
        View::input("profilepath","Absolute profile path",app.profile_path.clone(),Message::Profile,InputOptions{placeholder:"/assets/dwm/profile.toml".into(),..Default::default()}),
        action("importprofile","Import Complete Desktop…",Action::ImportProfile).class("primary").disabled(app.profile_path.trim().is_empty()),
        line("profile-separator"),heading("profile-list-title","Available profiles")
    ];
    for(i,path)in app.profiles.iter().enumerate(){
        rows.push(row(format!("profile-row{i}"),alloc::vec![
            left_label(format!("profile-label{i}"),path.rsplit('/').next().unwrap_or(path)),
            action(format!("profile{i}"),if app.active_profile==*path{"Active"}else if app.profile_path==*path{"Selected"}else{"Select"},Action::SelectProfile(i)).class(if app.profile_path==*path||app.active_profile==*path{"primary"}else{"ordinary"}),
        ]));
    }
    alloc::vec![card("profiles-card",rows)]
}
#[inline(never)]
fn editor(app:&App,section:Section)->Vec<View<Message>>{
    let available=app.editor.is_some();
    let mut buttons=alloc::vec![
        action("apply","Apply",Action::SaveDocument).class("primary").disabled(!available),
        action("revert","Revert",Action::RevertDocument),
        action("insert","+ Line",Action::InsertLine).disabled(!available),
        action("delete","− Line",Action::DeleteLine).disabled(!app.editor.as_ref().is_some_and(|e|e.selected.is_some())),
    ];
    if !matches!(section,Section::Typography|Section::Scripts){buttons.push(action("table","+ Table",Action::NewTable).disabled(!available));}
    let mut rows=alloc::vec![
        hint("editor-help","Edit the source document. Apply validates the complete profile before saving."),
        View::row("documentactions",buttons).class("editor-actions")
    ];
    if let Some(editor)=&app.editor{
        let indices=editor.rows(section);let pages=indices.len().saturating_sub(1)/12+1;
        let page=app.editor_page.min(pages-1);
        rows.push(row("pagination",alloc::vec![
            step("pageprev","‹",Action::EditorPage(-1)).disabled(page==0),
            left_label("pagenumber",format!("Page {}/{} · {}",page+1,pages,if editor.dirty{"Unsaved draft"}else{"Saved document"})),
            step("pagenext","›",Action::EditorPage(1)).disabled(page+1==pages),
        ]));
        for &index in indices.iter().skip(page*12).take(12){
            rows.push(View::input(format!("line{index}"),format!("Line {}",index+1),editor.lines[index].clone(),LineMessage::Edit,
                InputOptions{max_chars:document_editor::MAX_BYTES,..Default::default()})
                .on_capture(select_line)
                .map_messages(move |msg|match msg{LineMessage::Edit(text)=>Message::Line(index,text),LineMessage::Select=>Message::SelectLine(index)})
                .class("editor-line"));
        }
        if indices.is_empty(){rows.push(hint("empty","No tables configured. Add a table, then add its fields as lines."));}
    }
    alloc::vec![card("source-editor",rows)]
}
#[inline(never)]
fn page_fields(app:&App)->Vec<View<Message>>{
    match app.page{
        0=>appearance(app),1=>motion(app),2=>desktop_geometry(app),3=>displays(app),
        4=>lua_layout(app),5=>themes(app),12=>profiles(app),
        _=>app.editor_section().map(|s|editor(app,s)).unwrap_or_default(),
    }
}
#[inline(never)]
fn content_view(app:&App)->View<Message>{
    // Finish building the page on an ordinary Vec before allocating the
    // enclosing large View return values; rendering never needs stack arrays
    // containing all children of a page.
    let fields=page_fields(app);
    let mut parts=Vec::new();
    parts.push(View::column("form",fields));
    View::scroll(format!("content{}",app.page),"Settings content",parts).class("settings-content")
        .scroll_axes(dunit::ui::ScrollAxes::Both).layout(flexible())
}
#[inline(never)]
fn status_view(app:&App)->View<Message>{
    let status=if app.document_error.is_empty(){app.status}else{&app.document_error};
    let mut parts=Vec::new();
    parts.push(View::text("status",status).class(if app.error{"error"}else{"status"}).tooltip(status));
    View::scroll("status-scroll","Settings status",parts).class("status-area").scroll_axes(dunit::ui::ScrollAxes::Horizontal)
}
#[inline(never)]
fn page_header(app:&App)->View<Message>{
    let mut title=Vec::new();
    if app.page==0&&app.advanced_colors{
        title.push(action("back-appearance","‹",Action::AdvancedColors(false)).class("disclosure").tooltip("Back to Appearance"));
        title.push(View::text("heading","Advanced colors"));
    }else{title.push(View::text("heading",PAGES[app.page]));}
    View::row("page-head",title)
}
#[inline(never)]
fn detail_view(app:&App)->View<Message>{
    let mut detail=Vec::new();
    detail.push(page_header(app));
    detail.push(content_view(app));
    detail.push(status_view(app));
    View::column("detail",detail).layout(flexible())
}
#[inline(never)]
pub(super) fn view(app:&App)->View<Message>{
    let mut parts=Vec::new();
    parts.push(sidebar(app));
    parts.push(View::row("sidebar-divider",Vec::new()).layout(Attrs{width:Sizing::Px(1.),height:Sizing::Grow(1.),..Default::default()}));
    parts.push(detail_view(app));
    let body=View::row("body",parts).layout(flexible());
    View::column("settings",alloc::vec![body]).layout(flexible())
}
