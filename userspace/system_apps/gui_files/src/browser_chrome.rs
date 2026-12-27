//! Window-local browser policy and geometry. Native canvas paint and hit tests
//! use these same rectangles; no Qt, new ABI, or compositor policy is needed.
use super::*;
use alloc::format;
#[path = "browser_paint.rs"]
mod paint;

pub const ROW_H: i32 = 26;
const TOOL_H: i32 = 37;
const MODE_W: i32 = 174;
const TAB_H: i32 = 29;
const PANEL: i32 = 186;
const INFO: i32 = 208;
const SPLIT_MIN: i32 = 690;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ViewKind { Icons, Compact, Details }
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SortKind { Name, Size, Kind }
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Rect { pub x: i32, pub y: i32, pub w: i32, pub h: i32 }
impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self { Self{x,y,w,h} }
    pub fn contains(self,x:i32,y:i32)->bool{
        self.w>0 && self.h>0 && x>=self.x && y>=self.y && x<self.x+self.w && y<self.y+self.h
    }
    fn sdk(self)->dunit::ui::Rect{
        dunit::ui::Rect{x:self.x as f32,y:self.y as f32,w:self.w as f32,h:self.h as f32}
    }
    fn fill(self,s:&mut Surface,c:Color){
        s.fill_rect(self.x as f32,self.y as f32,self.w as f32,self.h as f32,c)
    }
    fn stroke(self,s:&mut Surface,c:Color){
        s.stroke_rect(self.x as f32,self.y as f32,self.w as f32,self.h as f32,1.,c)
    }
}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub struct Layout{
    toolbar:Rect,location:Rect,tabs:Rect,places:Rect,info:Rect,
    left:Rect,right:Rect,status:Rect,split:bool,wide_mode:bool,
}
impl Layout {
    pub fn new(w:i32,h:i32,split:bool,info:bool,tabs:usize)->Self{
        let w=w.max(0);let h=h.max(0);
        let wide=w>=680;
        let mode_width=if wide{MODE_W}else{30};
        let nav_width=4+3*27+mode_width;
        let right_width=if wide{132}else{86};
        let tab_h=if tabs>1{TAB_H}else{0};
        let y=TOOL_H+tab_h;
        let bottom=(h-STATUS_H).max(y);
        let places=if w>=600{PANEL}else{0};
        let infow=if info && w>=820 && !split{INFO}else{0};
        let content=Rect::new(places,y,w-places-infow,bottom-y);
        let(left,right)=if split && w>=SPLIT_MIN{
            let half=(content.w-1)/2;
            (Rect::new(places,y,half,content.h),
             Rect::new(places+half+1,y,content.w-half-1,content.h))
        }else{(content,Rect::default())};
        Self{
            toolbar:Rect::new(0,0,w,TOOL_H.min(h)),
            location:Rect::new(nav_width+8,0,(w-nav_width-right_width-12).max(0),TOOL_H),
            tabs:Rect::new(places,TOOL_H,w-places,tab_h),
            places:Rect::new(0,TOOL_H,places,(bottom-TOOL_H).max(0)),
            info:Rect::new(w-infow,y,infow,content.h),
            left,right,status:Rect::new(0,(h-STATUS_H).max(0),w,h.min(STATUS_H)),
            split:right.w>0,wide_mode:wide,
        }
    }
    fn pane(self,right:bool)->Rect{if right && self.right.w>0{self.right}else{self.left}}
}

#[derive(Clone,Copy)]
enum Glyph{Back,Forward,Up,Grid,Compact,Details,Split,Search,Menu,Chevron,Root,Storage,App,System,Assets,Temp,Device,Plus,Cross,Sort,Check,Edit,Folder}
#[derive(Clone,Copy)]
struct Place { group:&'static str, label:&'static str, path:&'static str, icon:Glyph }
const PLACES:[Place;7]=[
    Place{group:"Places",label:"Root",path:"/",icon:Glyph::Root},
    Place{group:"Places",label:"Data",path:"/persist",icon:Glyph::Storage},
    Place{group:"System",label:"Applications",path:"/app",icon:Glyph::App},
    Place{group:"System",label:"System",path:"/system",icon:Glyph::System},
    Place{group:"System",label:"Assets",path:"/assets",icon:Glyph::Assets},
    Place{group:"System",label:"Temporary",path:"/tmp",icon:Glyph::Temp},
    Place{group:"Devices",label:"Devices",path:"/dev",icon:Glyph::Device},
];
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum MenuKind{View,Control,Sort,Places}
#[derive(Clone,Debug,Eq,PartialEq)]
pub enum Command{
    Back,Forward,Up,Refresh,Locate,Filter,Icons,Compact,Details,ToggleSplit,
    ToggleInfo,NewTab,CloseTab,SelectTab(usize),CycleTab(bool),FocusOther,Path(String),
    NewFolder,Copy,Cut,Paste,Rename,Delete,Sort(SortKind),ToggleHidden,
    ToggleMenu(MenuKind),DismissMenu,ZoomSet(usize),
}
struct Tab{ parked:Option<Files>,other:Option<Files>,right_active:bool }
impl Tab{fn new()->Self{Self{parked:None,other:None,right_active:false}}}
struct Button { rect:Rect,icon:Glyph,label:&'static str,command:Command,enabled:bool,checked:bool,arrow:bool }
struct MenuEntry { label:String,command:Command,enabled:bool,checked:bool,submenu:bool }
impl MenuEntry{
    fn new(label:impl Into<String>,command:Command,enabled:bool,checked:bool)->Self{
        Self{label:label.into(),command,enabled,checked,submenu:false}
    }
    fn submenu(mut self)->Self{self.submenu=true;self}
}
pub struct Chrome{
    tabs:Vec<Tab>,active:usize,pub info:bool,layout:Layout,
    available:[bool;PLACES.len()],menu:Option<MenuKind>,pointer:Option<(i32,i32)>,
    zoom_drag:bool,
}
impl Chrome{
    pub fn new()->Self{
        Self{tabs:alloc::vec![Tab::new()],active:0,info:false,
            layout:Layout::new(W as i32,H as i32,false,false,1),
            available:[false;PLACES.len()],menu:None,pointer:None,zoom_drag:false}
    }
    /// Only actual local VFS directories become places. In particular /persist
    /// is called Data, never a physical drive or a claim of free capacity.
    pub fn discover_places(&mut self){
        for (i,p) in PLACES.iter().enumerate(){
            self.available[i]=dunit::fs::metadata(p.path).is_ok_and(|s|s.file_type==dunit::fs::FileType::Directory);
        }
    }
    fn current(&self)->&Tab{&self.tabs[self.active]}
    fn current_mut(&mut self)->&mut Tab{&mut self.tabs[self.active]}
    fn label(path:&str)->&str{
        PLACES.iter().find(|p|p.path==path).map(|p|p.label)
          .unwrap_or_else(||path.rsplit('/').next().filter(|x|!x.is_empty()).unwrap_or(path))
    }
    fn fork(files:&Files)->Files{
        let mut f=Files::new(files.pal,files.clear_bg);
        f.view=files.view;f.zoom=files.zoom;f.show_hidden=files.show_hidden;
        f.sort=files.sort;f.descending=files.descending;
        if !files.restricted(){f.navigate(&files.path);}
        f
    }
    pub(super) fn apply_palette(&mut self, files: &mut Files, palette: Palette, background: Color) {
        files.pal = palette;
        files.clear_bg = background;
        for tab in &mut self.tabs {
            if let Some(parked) = tab.parked.as_mut() {
                parked.pal = palette;
                parked.clear_bg = background;
            }
            if let Some(other) = tab.other.as_mut() {
                other.pal = palette;
                other.clear_bg = background;
            }
        }
    }
    pub fn split(&self)->bool{self.current().other.is_some()}
    pub fn dismiss_menu(&mut self)->bool{self.menu.take().is_some()}
    pub fn update_layout(&mut self,f:&mut Files,w:i32,h:i32){
        self.layout=Layout::new(w,h,self.split(),self.info,self.tabs.len());
        let right=self.current().right_active;
        set_viewport(f,self.layout.pane(right),self.layout.split);
        if self.layout.right.w>0{
            let r=self.layout.pane(!right);
            if let Some(other)=self.current_mut().other.as_mut(){set_viewport(other,r,true);}
        }
    }
    fn swap_tab(&mut self,f:&mut Files,idx:usize){
        if idx==self.active || idx>=self.tabs.len(){return;}
        if let Some(mut target)=self.tabs[idx].parked.take(){
            core::mem::swap(f,&mut target);
            self.current_mut().parked=Some(target);
            self.active=idx;
        }
    }
    /// The caller serializes these operations with pending broker requests.
    /// No tab or pane is created from received-capability paths.
    pub fn apply(&mut self,f:&mut Files,command:Command){
        if let Command::ToggleMenu(kind)=command{
            self.menu=if self.menu==Some(kind){None}else{Some(kind)};return;
        }
        self.menu=None;
        match command{
            Command::Back=>f.history(false),Command::Forward=>f.history(true),
            Command::Up=>f.go_parent(),
            Command::Refresh=>{f.status.clear();f.reload();}
            Command::Path(path)=>f.navigate(&path),
            Command::Icons|Command::Compact|Command::Details=>{
                f.view=match command{Command::Icons=>ViewKind::Icons,Command::Compact=>ViewKind::Compact,_=>ViewKind::Details};
                f.scroll_row=0;
            }
            Command::ZoomSet(level)=>{f.zoom=level.min(ICON_LEVELS.len()-1);}
            Command::Sort(sort)=>{
                if f.sort==sort{f.descending=!f.descending;}else{f.sort=sort;f.descending=false;}
                f.apply_view();
            }
            Command::ToggleHidden=>{f.show_hidden=!f.show_hidden;f.apply_view();}
            Command::ToggleInfo=>self.info=!self.info,
            Command::NewTab=>{
                if !f.restricted()&&self.tabs.len()<8{
                    let mut new=Self::fork(f);
                    core::mem::swap(f,&mut new);self.current_mut().parked=Some(new);
                    self.tabs.push(Tab::new());self.active=self.tabs.len()-1;
                }
            }
            Command::SelectTab(idx)=>self.swap_tab(f,idx),
            Command::CycleTab(forward)=>{
                let n=self.tabs.len();
                self.swap_tab(f,if forward{(self.active+1)%n}else{(self.active+n-1)%n});
            }
            Command::CloseTab=>{
                if self.tabs.len()>1{
                    let prev=self.active;let next=if prev==0{1}else{prev-1};
                    self.swap_tab(f,next);self.tabs.remove(prev);
                    if self.active>prev{self.active-=1;}
                }
            }
            Command::ToggleSplit=>{
                if self.split(){
                    self.current_mut().other=None;self.current_mut().right_active=false;
                }else if !f.restricted(){self.current_mut().other=Some(Self::fork(f));}
            }
            Command::FocusOther=>{
                let tab=self.current_mut();
                if let Some(other)=tab.other.as_mut(){
                    core::mem::swap(f,other);tab.right_active=!tab.right_active;
                }
            }
            Command::DismissMenu=>{}
            // Native entry point owns modal dialogs and broker-backed operations.
            Command::Locate|Command::Filter|Command::NewFolder|Command::Copy|
            Command::Cut|Command::Paste|Command::Rename|Command::Delete|Command::ToggleMenu(_)=>{}
        }
        let w=self.layout.toolbar.w;let h=self.layout.status.y+self.layout.status.h;
        self.update_layout(f,w,h);f.reveal_current();
    }
    fn toolbar_buttons(&self,f:&Files)->Vec<Button>{
        let mut out=Vec::new();
        for (i,icon,cmd,enabled) in [
            (0,Glyph::Back,Command::Back,f.can_back()),(1,Glyph::Forward,Command::Forward,f.can_forward()),
            (2,Glyph::Up,Command::Up,f.has_parent())]{
            out.push(Button{rect:Rect::new(4+i*27,4,26,29),icon,label:"",command:cmd,enabled,checked:false,arrow:false});
        }
        let mode_w=if self.layout.wide_mode{MODE_W}else{30};
        let mode_icon=match f.view{ViewKind::Icons=>Glyph::Grid,ViewKind::Compact=>Glyph::Compact,ViewKind::Details=>Glyph::Details};
        out.push(Button{rect:Rect::new(85,4,mode_w,29),icon:mode_icon,label:if self.layout.wide_mode{"Change View Mode"}else{""},
            command:Command::ToggleMenu(MenuKind::View),enabled:true,checked:self.menu==Some(MenuKind::View),arrow:self.layout.wide_mode});
        let w=self.layout.toolbar.w;
        let split_w=if self.layout.wide_mode{60}else{28};
        let split_x=(w-2*29-split_w-6).max(0);
        out.push(Button{rect:Rect::new(split_x,4,split_w,29),icon:Glyph::Split,label:if self.layout.wide_mode{"Split"}else{""},
            command:Command::ToggleSplit,enabled:self.split()||(!f.restricted()&&w>=SPLIT_MIN),checked:self.split(),arrow:false});
        out.push(Button{rect:Rect::new(w-2*29-4,4,28,29),icon:Glyph::Search,label:"",command:Command::Filter,enabled:true,checked:!f.filter.is_empty(),arrow:false});
        out.push(Button{rect:Rect::new(w-29-3,4,29,29),icon:Glyph::Menu,label:"",command:Command::ToggleMenu(MenuKind::Control),enabled:true,
            checked:matches!(self.menu,Some(MenuKind::Control|MenuKind::Sort|MenuKind::Places)),arrow:false});
        // At tiny resize bounds, hide left optional controls if right controls
        // would overlap; the control menu remains the complete action surface.
        out.retain(|b|b.rect.x>=0&&b.rect.x+b.rect.w<=w&&(!(b.rect.x<85+mode_w&&b.rect.x+b.rect.w>split_x)||b.rect.x>=split_x));
        out
    }
    fn crumbs(&self,f:&Files,font:&Font)->Vec<(Rect,String,Command)>{
        let loc=self.layout.location;
        if loc.w<30{return Vec::new();}
        if f.restricted(){return alloc::vec![(loc,f.path.clone(),Command::DismissMenu)];}
        let mut parts:Vec<(String,String)>=alloc::vec![("Root".into(),"/".into())];
        let mut path=String::from("/");
        for part in f.path.split('/').filter(|p|!p.is_empty()){
            if path!="/"{path.push('/');}path.push_str(part);
            parts.push((Self::label(&path).into(),path.clone()));
        }
        let end=loc.x+loc.w-23;
        let mut x=loc.x+6;let mut result=Vec::new();
        let needed=parts.iter().map(|(label,_)|(font.text_width(label,13.) as i32+12).clamp(35,150)+12).sum::<i32>();
        let narrow=needed>loc.w-25&&parts.len()>1;
        if narrow{
            let(label,path)=parts.pop().unwrap();
            let width=(end-x).max(0);
            result.push((Rect::new(x,6,width,25),format!("… / {}",label),Command::Path(path)));
        }else{
            for(label,path) in parts{
                let width=(font.text_width(&label,13.)as i32+12).clamp(35,150).min(end-x);
                if width<12{break;}
                result.push((Rect::new(x,6,width,25),label,Command::Path(path)));x+=width+12;
            }
        }
        result
    }
    fn tab_width(&self)->i32{((self.layout.tabs.w-40)/self.tabs.len()as i32).clamp(60,200)}
    fn place_rows(&self)->Vec<(Option<&'static str>,Rect,Option<Place>)>{
        let p=self.layout.places;
        if p.w<=0{return Vec::new();}
        let mut rows=Vec::new();let mut y=p.y+6;let mut group="";
        for(i,place)in PLACES.iter().enumerate(){
            if !self.available[i]{continue;}
            if place.group!=group{
                if !group.is_empty(){y+=8;}group=place.group;
                if y+18>p.y+p.h{break;}
                rows.push((Some(group),Rect::new(6,y,p.w-12,18),None));y+=19;
            }
            if y+24>p.y+p.h{break;}
            rows.push((None,Rect::new(3,y,p.w-6,24),Some(*place)));y+=24;
        }
        rows
    }
    fn menu_entries(&self,f:&Files,kind:MenuKind)->Vec<MenuEntry>{
        let entry=MenuEntry::new;
        match kind{
            MenuKind::View=>alloc::vec![
                entry("Icons",Command::Icons,true,f.view==ViewKind::Icons),
                entry("Compact",Command::Compact,true,f.view==ViewKind::Compact),
                entry("Details",Command::Details,true,f.view==ViewKind::Details),
                entry("Sort By",Command::ToggleMenu(MenuKind::Sort),true,false).submenu(),
                entry("Show Hidden Files",Command::ToggleHidden,true,f.show_hidden)],
            MenuKind::Sort=>alloc::vec![
                entry("Name",Command::Sort(SortKind::Name),true,f.sort==SortKind::Name),
                entry("Size",Command::Sort(SortKind::Size),true,f.sort==SortKind::Size),
                entry("Type",Command::Sort(SortKind::Kind),true,f.sort==SortKind::Kind)],
            MenuKind::Places=>PLACES.iter().enumerate().filter(|(i,_)|self.available[*i])
                .map(|(_,p)|entry(p.label,Command::Path(p.path.into()),!f.restricted(),f.path==p.path)).collect(),
            MenuKind::Control=>alloc::vec![
                entry("New Tab                    Ctrl+T",Command::NewTab,!f.restricted()&&self.tabs.len()<8,false),
                entry("Close Tab                  Ctrl+W",Command::CloseTab,self.tabs.len()>1,false),
                entry("Places",Command::ToggleMenu(MenuKind::Places),!f.restricted(),false).submenu(),
                entry("Edit Location              Ctrl+L",Command::Locate,!f.restricted(),false),
                entry("Refresh                         F5",Command::Refresh,true,false),
                entry("Sort By",Command::ToggleMenu(MenuKind::Sort),true,false).submenu(),
                entry("Show Hidden Files      Ctrl+H",Command::ToggleHidden,true,f.show_hidden),
                entry("Information Panel",Command::ToggleInfo,!self.split()&&self.layout.toolbar.w>=820,self.info),
                entry("New Folder",Command::NewFolder,f.can_write(),false),
                entry("Copy                          Ctrl+C",Command::Copy,f.can_export(false),false),
                entry("Cut                            Ctrl+X",Command::Cut,f.can_export(true),false),
                entry("Paste                         Ctrl+V",Command::Paste,f.can_write(),false),
                entry("Rename                         F2",Command::Rename,f.can_write()&&f.single_index().is_some(),false),
                entry("Delete",Command::Delete,f.can_write()&&!f.selection.selected.is_empty(),false)],
        }
    }
    fn menu_rect(&self,kind:MenuKind,entries:usize)->Rect{
        let width=(if kind==MenuKind::Control{238}else{178}).min(self.layout.toolbar.w.max(0));
        let x=if kind==MenuKind::View{85.min((self.layout.toolbar.w-width).max(0))}else{(self.layout.toolbar.w-width-5).max(0)};
        let height=(entries as i32*24+8).min((self.layout.status.y-TOOL_H).max(0));
        Rect::new(x,TOOL_H,width,height)
    }
    fn zoom_rect(&self,f:&Files)->Rect{
        let s=self.layout.status;
        if f.view!=ViewKind::Icons||s.w<420{return Rect::default();}
        Rect::new(s.w-198,s.y+3,186,s.h-6)
    }
    fn zoom_level(&self,f:&Files,x:i32)->usize{
        let r=self.zoom_rect(f);let start=r.x+59;let end=r.x+r.w-23;
        if x<=start-8{return f.zoom.saturating_sub(1);}
        if x>=end+8{return(f.zoom+1).min(ICON_LEVELS.len()-1);}
        let range=(end-start).max(1);
        (((x-start).clamp(0,range) as usize*(ICON_LEVELS.len()-1)+range as usize/2)/range as usize).min(ICON_LEVELS.len()-1)
    }
    pub fn begin_zoom(&mut self,f:&Files,x:i32,y:i32)->Option<Command>{
        let r=self.zoom_rect(f);
        if r.contains(x,y)&&x>=r.x+36&&self.menu.is_none(){
            self.zoom_drag=true;return Some(Command::ZoomSet(self.zoom_level(f,x)));
        }
        None
    }
    pub fn move_zoom(&self,f:&Files,x:i32)->Option<Command>{
        self.zoom_drag.then(||Command::ZoomSet(self.zoom_level(f,x)))
    }
    pub fn finish_zoom(&mut self)->bool{core::mem::take(&mut self.zoom_drag)}
    pub fn pointer_move(&mut self,x:i32,y:i32)->bool{
        let interactive=|x,y|self.layout.toolbar.contains(x,y)||self.layout.places.contains(x,y)||
            self.layout.tabs.contains(x,y)||self.layout.status.contains(x,y)||self.menu.is_some();
        let changed=self.pointer!=Some((x,y));
        let dirty=changed&&(interactive(x,y)||self.pointer.is_some_and(|(x,y)|interactive(x,y)));
        self.pointer=Some((x,y));dirty
    }
    pub fn pointer_leave(&mut self)->bool{
        self.finish_zoom();self.pointer.take().is_some()
    }
    fn hovered(&self,r:Rect)->bool{self.pointer.is_some_and(|(x,y)|r.contains(x,y))}
    pub fn hit(&self,f:&Files,font:&Font,x:i32,y:i32)->Option<Command>{
        if let Some(kind)=self.menu{
            // The currently open menu owns its pointer region and absorbs one
            // outside click. Do not select or mutate an underlying file.
            let rows=self.menu_entries(f,kind);let r=self.menu_rect(kind,rows.len());
            if r.contains(x,y){
                if y>=r.y+4{
                    let i=((y-r.y-4)/24)as usize;
                    if let Some(row)=rows.get(i){return Some(if row.enabled{row.command.clone()}else{Command::DismissMenu});}
                }
            }
            return Some(Command::DismissMenu);
        }
        if self.layout.toolbar.contains(x,y){
            for b in self.toolbar_buttons(f){if b.rect.contains(x,y){return b.enabled.then_some(b.command);}}
            if self.layout.location.contains(x,y)&&!f.restricted(){
                for(r,_,cmd)in self.crumbs(f,font){if r.contains(x,y){return Some(cmd);}}
                return Some(Command::Locate);
            }
            return None;
        }
        if self.layout.tabs.contains(x,y){
            let t=self.tab_width();let start=self.layout.tabs.x+4;let end=start+self.tabs.len()as i32*t;
            if x>=end&&x<end+30{return Some(Command::NewTab);}
            if x>=start&&x<end{
                let idx=((x-start)/t)as usize;
                if idx==self.active&&x-start-idx as i32*t>=t-25{return Some(Command::CloseTab);}
                return Some(Command::SelectTab(idx));
            }
        }
        if self.layout.places.contains(x,y)&&!f.restricted(){
            for(_,r,place)in self.place_rows(){if r.contains(x,y){return place.map(|p|Command::Path(p.path.into()));}}
        }
        let right=self.current().right_active;
        if self.layout.right.w>0&&self.layout.pane(!right).contains(x,y){return Some(Command::FocusOther);}
        let pane=self.layout.pane(right);
        if f.view==ViewKind::Details&&pane.contains(x,y)&&y>=f.viewport.y-ROW_H&&y<f.viewport.y{
            return Some(Command::Sort(if x>=pane.x+pane.w*75/100{SortKind::Kind}
                  else if x>=pane.x+pane.w*56/100{SortKind::Size}else{SortKind::Name}));
        }
        None
    }
    pub fn contains_list(&self,f:&Files,x:i32,y:i32)->bool{self.menu.is_none()&&f.viewport.contains(x,y)}
}
fn set_viewport(f:&mut Files,r:Rect,split:bool){
    let header=if split{25}else{0}+if f.view==ViewKind::Details{ROW_H}else{0};
    let inset=if f.view==ViewKind::Icons{8}else{4};
    f.viewport=Rect::new(r.x+inset,r.y+header+4,(r.w-2*inset-6).max(0),(r.h-header-7).max(0));
    f.w=r.w;f.h=r.h;f.clamp_scroll();
}
pub fn format_size(n:u64)->String{
    for(unit,divisor)in[("GiB",1024_u64.pow(3)),("MiB",1024_u64.pow(2)),("KiB",1024)]{
        if n>=divisor{return format!("{}.{:01} {}",n/divisor,(n%divisor)*10/divisor,unit);}
    }
    format!("{} B",n)
}

#[cfg(test)]
#[path = "browser_tests.rs"]
mod tests;
