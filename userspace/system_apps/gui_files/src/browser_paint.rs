//! Original compact graphical treatment using the existing native canvas.
//! Colors and file icons come from the configured app/desktop theme.
use super::*;

fn translucent(c:Color,a:u8)->Color{Color::rgba(c.r,c.g,c.b,a)}
fn line(s:&mut Surface,mut x:i32,mut y:i32,x1:i32,y1:i32,c:Color){
    let dx=(x1-x).abs();let sx=if x<x1{1}else{-1};
    let dy=-(y1-y).abs();let sy=if y<y1{1}else{-1};let mut err=dx+dy;
    loop{Rect::new(x,y,1,1).fill(s,c);if x==x1&&y==y1{break;}
        let e=2*err;if e>=dy{err+=dy;x+=sx;}if e<=dx{err+=dx;y+=sy;}
    }
}
/// Small original 16-pixel monochrome toolbar/Places symbols. Drawing
/// primitives are local app geometry, not embedded screenshots or KDE assets.
fn glyph(s:&mut Surface,x:i32,y:i32,kind:Glyph,c:Color){
    let rect=|s:&mut Surface,a,b,w,h|Rect::new(x+a,y+b,w,h).stroke(s,c);
    let fill=|s:&mut Surface,a,b,w,h|Rect::new(x+a,y+b,w,h).fill(s,c);
    let l=|s:&mut Surface,a,b,d,e|line(s,x+a,y+b,x+d,y+e,c);
    match kind{
        Glyph::Back=>{l(s,10,3,5,8);l(s,5,8,10,13);}
        Glyph::Forward|Glyph::Chevron=>{l(s,5,3,10,8);l(s,10,8,5,13);}
        Glyph::Up=>{l(s,3,8,8,3);l(s,8,3,13,8);l(s,8,3,8,13);}
        Glyph::Grid=>{for i in [3,9]{for j in [3,9]{rect(s,i,j,4,4);}}}
        Glyph::Compact=>{for i in [3,9]{fill(s,i,4,4,2);fill(s,i,8,4,2);fill(s,i,12,4,1);}}
        Glyph::Details=>{for j in [4,8,12]{fill(s,2,j,2,2);fill(s,6,j,8,1);}}
        Glyph::Split=>{rect(s,2,3,12,10);l(s,8,3,8,12);}
        Glyph::Search=>{l(s,5,2,9,2);l(s,3,4,3,8);l(s,5,10,9,10);l(s,11,4,11,8);
            l(s,3,4,5,2);l(s,9,2,11,4);l(s,11,8,9,10);l(s,5,10,3,8);l(s,10,9,14,13);}
        Glyph::Menu=>{for j in [4,7,10]{fill(s,2,j,12,1);}}
        Glyph::Root=>{l(s,2,7,8,2);l(s,8,2,14,7);rect(s,4,7,8,7);rect(s,7,10,3,4);}
        Glyph::Storage=>{rect(s,2,5,12,8);l(s,2,9,13,9);fill(s,11,11,2,1);}
        Glyph::App=>{rect(s,2,3,12,10);fill(s,3,5,10,1);fill(s,5,8,2,2);fill(s,9,8,2,2);}
        Glyph::System=>{rect(s,2,3,12,10);for j in [5,8,11]{fill(s,4,j,7,1);}}
        Glyph::Assets=>{rect(s,2,3,12,10);l(s,3,11,7,7);l(s,7,7,10,10);l(s,10,10,13,6);fill(s,10,5,2,2);}
        Glyph::Temp=>{rect(s,4,2,8,12);l(s,5,4,11,4);l(s,5,12,11,12);l(s,5,4,11,12);l(s,11,4,5,12);}
        Glyph::Device=>{rect(s,3,3,9,9);fill(s,5,5,5,5);for v in [4,7,10]{fill(s,v,1,1,2);fill(s,v,12,1,3);}}
        Glyph::Plus=>{l(s,3,8,13,8);l(s,8,3,8,13);}
        Glyph::Cross=>{l(s,4,4,12,12);l(s,12,4,4,12);}
        Glyph::Sort=>{l(s,4,12,4,4);l(s,2,6,4,4);l(s,6,6,4,4);l(s,11,4,11,12);l(s,9,10,11,12);l(s,13,10,11,12);}
        Glyph::Check=>{l(s,3,8,6,11);l(s,6,11,13,4);}
        Glyph::Edit=>{l(s,4,12,12,4);l(s,3,11,11,3);l(s,3,11,3,13);l(s,3,13,5,13);l(s,10,3,12,5);}
        Glyph::Folder=>{l(s,2,5,2,3);l(s,2,3,7,3);l(s,7,3,9,5);rect(s,2,5,12,9);}
    }
}
fn file_icon(s:&mut Surface,icons:&Icons,kind:IconKind,x:i32,y:i32,size:usize,p:Palette){
    if let Some(rgba)=icons.get(kind,size){s.blit_image(x,y,rgba,size,size);}
    else if kind==IconKind::Folder{
        // Legible fallback for a genuinely absent icon in the selected theme.
        let z=size as i32;
        Rect::new(x+z/10,y+z/4,z*4/5,z*3/5).fill(s,p.accent);
        Rect::new(x+z/10,y+z/7,z/3,z/5).fill(s,p.accent);
    }else{
        let z=size as i32;
        Rect::new(x+z/5,y+z/8,z*3/5,z*3/4).stroke(s,p.muted);
        for i in [3,4,5]{Rect::new(x+z/3,y+z*i/8,z/3,1).fill(s,p.muted);}
    }
}
fn centered(s:&mut Surface,font:&Font,rect:Rect,baseline:i32,text:&str,px:f32,c:Color){
    let text=fit_label(font,text,px,(rect.w-6).max(0)as f32);
    let width=font.text_width(&text,px)as i32;
    draw_text(s,font,rect.x+(rect.w-width)/2,baseline,px,&text,c);
}
impl Chrome{
    pub fn render(&self,pixels:&mut[u32],w:u32,h:u32,font:&Font,f:&Files,icons:&Icons,mode:&Mode){
        let mut s=Surface::new(pixels,w as usize,h as usize);s.clear(f.clear_bg);
        if matches!(mode,Mode::Preview){super::super::render_preview(&mut s,font,f,w as i32,h as i32);return;}
        let p=f.pal;let l=self.layout;
        l.toolbar.fill(&mut s,p.header_bg);
        Rect::new(0,l.toolbar.h-1,l.toolbar.w,1).fill(&mut s,translucent(p.muted,42));
        self.paint_toolbar(&mut s,font,f);
        self.paint_places(&mut s,font,f);
        self.paint_tabs(&mut s,font,f);
        let right=self.current().right_active;
        self.paint_pane(&mut s,font,f,icons,l.pane(right),true);
        if l.right.w>0{
            if let Some(other)=self.current().other.as_ref(){self.paint_pane(&mut s,font,other,icons,l.pane(!right),false);}
        }
        self.paint_info(&mut s,font,f,icons);
        self.paint_status(&mut s,font,f);
        if matches!(mode,Mode::Browse){self.paint_menu(&mut s,font,f);}
    }
    fn paint_toolbar(&self,s:&mut Surface,font:&Font,f:&Files){
        let p=f.pal;let l=self.layout;
        for b in self.toolbar_buttons(f){
            if b.enabled&&self.hovered(b.rect){b.rect.fill(s,translucent(p.muted,35));}
            if b.checked{b.rect.fill(s,p.sel_bg);}
            let fg=if b.enabled{p.label}else{translucent(p.muted,145)};
            let ix=if b.label.is_empty(){b.rect.x+(b.rect.w-16)/2}else{b.rect.x+5};
            glyph(s,ix,b.rect.y+6,b.icon,fg);
            if !b.label.is_empty(){
                let available=b.rect.w-24-if b.arrow{11}else{0};
                draw_text(s,font,b.rect.x+23,b.rect.y+18,12.,&fit_label(font,b.label,12.,available as f32),fg);
            }
            if b.arrow{line(s,b.rect.x+b.rect.w-10,b.rect.y+12,b.rect.x+b.rect.w-7,b.rect.y+15,fg);
                line(s,b.rect.x+b.rect.w-7,b.rect.y+15,b.rect.x+b.rect.w-4,b.rect.y+12,fg);}
        }
        if l.location.w>25{
            let loc=l.location;
            Rect::new(loc.x-3,8,1,21).fill(s,translucent(p.muted,45));
            s.with_clip(loc.sdk(),|s|{
                for(r,txt,_)in self.crumbs(f,font){
                    if !f.restricted()&&self.hovered(r){r.fill(s,translucent(p.muted,35));}
                    draw_text(s,font,r.x+5,r.y+17,13.,&fit_label(font,&txt,13.,(r.w-10).max(8)as f32),p.label);
                    if r.x+r.w+10<loc.x+loc.w-23{glyph(s,r.x+r.w-1,r.y+4,Glyph::Chevron,p.muted);}
                }
                if !f.restricted(){glyph(s,loc.x+loc.w-19,10,Glyph::Edit,p.muted);}
            });
        }
    }
    fn paint_places(&self,s:&mut Surface,font:&Font,f:&Files){
        let p=f.pal;let pane=self.layout.places;
        if pane.w<=0{return;}
        pane.fill(s,p.header_bg);
        Rect::new(pane.x+pane.w-1,pane.y,1,pane.h).fill(s,translucent(p.muted,55));
        for(group,r,place)in self.place_rows(){
            if let Some(group)=group{draw_text(s,font,r.x+3,r.y+13,11.,group,p.muted);}
            if let Some(place)=place{
                let selected=f.path==place.path;
                if selected{r.fill(s,p.sel_bg);Rect::new(r.x,r.y,2,r.h).fill(s,p.accent);}
                else if !f.restricted()&&self.hovered(r){r.fill(s,translucent(p.muted,28));}
                let c=if !f.restricted(){p.label}else{p.muted};
                glyph(s,r.x+7,r.y+4,place.icon,c);
                draw_text(s,font,r.x+29,r.y+16,12.,place.label,c);
            }
        }
        if f.restricted()&&pane.h>55{draw_text(s,font,10,pane.y+pane.h-12,11.,"Received scope",p.muted);}
    }
    fn paint_tabs(&self,s:&mut Surface,font:&Font,f:&Files){
        let pane=self.layout.tabs;if pane.h<=0{return;}
        let p=f.pal;pane.fill(s,p.header_bg);
        let tw=self.tab_width();
        for(idx,tab)in self.tabs.iter().enumerate(){
            let active=idx==self.active;
            let r=Rect::new(pane.x+4+idx as i32*tw,pane.y+1,tw-2,pane.h-2);
            if active{r.fill(s,f.clear_bg);Rect::new(r.x,r.y,r.w,2).fill(s,p.accent);}
            else if self.hovered(r){r.fill(s,translucent(p.muted,30));}
            Rect::new(r.x+r.w,r.y+5,1,r.h-10).fill(s,translucent(p.muted,35));
            let path=if active{&f.path}else{tab.parked.as_ref().map(|p|&p.path).unwrap_or(&f.path)};
            glyph(s,r.x+7,r.y+5,Glyph::Folder,if active{p.label}else{p.muted});
            draw_text(s,font,r.x+27,r.y+17,12.,&fit_label(font,Self::label(path),12.,(r.w-53).max(10)as f32),if active{p.label}else{p.muted});
            if active{glyph(s,r.x+r.w-20,r.y+5,Glyph::Cross,p.muted);}
        }
        glyph(s,pane.x+4+self.tabs.len()as i32*tw+7,pane.y+6,Glyph::Plus,p.muted);
    }
    fn paint_pane(&self,s:&mut Surface,font:&Font,f:&Files,icons:&Icons,pane:Rect,active:bool){
        if pane.w<=0||pane.h<=0{return;}
        let p=f.pal;
        s.with_clip(pane.sdk(),|s|{
            // Split views expose their own path label, as in Dolphin.
            if self.layout.split{
                if active{Rect::new(pane.x,pane.y,2,pane.h).fill(s,p.accent);}
                Rect::new(pane.x+1,pane.y,pane.w-1,24).fill(s,p.header_bg);
                draw_text(s,font,pane.x+11,pane.y+16,12.,&fit_label(font,&f.path,12.,(pane.w-22).max(12)as f32),p.label);
            }
            let v=f.viewport;
            if f.view==ViewKind::Details{
                let y=v.y-ROW_H-3;
                Rect::new(pane.x,y,pane.w,ROW_H+1).fill(s,p.header_bg);
                Rect::new(pane.x,y+ROW_H,pane.w,1).fill(s,translucent(p.muted,45));
                for(offset,label,sort)in[(11,"Name",SortKind::Name),(pane.w*56/100,"Size",SortKind::Size),(pane.w*75/100,"Type",SortKind::Kind)]{
                    let text=if f.sort==sort{format!("{label} {}",if f.descending{"↓"}else{"↑"})}else{String::from(label)};
                    draw_text(s,font,pane.x+offset,y+17,12.,&text,p.label);
                }
            }
            s.with_clip(v.sdk(),|s|{
                let cols=f.cols()as usize;let start=f.scroll_row*cols;
                let count=f.items.len();
                for index in start..count.min(start+f.cap()){
                    let vis=index-start;let row=(vis/cols)as i32;let col=(vis%cols)as i32;
                    let item=&f.items[index];let selected=f.selected(index);
                    let x=v.x+col*f.cell_width();let y=v.y+row*f.cell_height();
                    let tile=Rect::new(x+2,y+2,f.cell_width()-4,f.cell_height()-3);
                    if selected{
                        tile.fill(s,p.sel_bg);
                        if active{Rect::new(tile.x,tile.y,2,tile.h).fill(s,p.accent);}
                    }else if f.view==ViewKind::Details&&row%2==1{
                        tile.fill(s,translucent(p.muted,12));
                    }
                    match f.view{
                        ViewKind::Details=>{
                            file_icon(s,icons,item.kind,x+7,y+5,16,p);
                            draw_text(s,font,x+29,y+17,12.,&fit_label(font,&item.name,12.,(pane.w*56/100-42).max(10)as f32),p.label);
                            let size=item.bytes.map(format_size).unwrap_or_else(||String::from("—"));
                            draw_text(s,font,pane.x+pane.w*56/100,y+17,12.,&size,p.muted);
                            draw_text(s,font,pane.x+pane.w*75/100,y+17,12.,item.kind.label(),p.muted);
                        }
                        ViewKind::Compact=>{
                            file_icon(s,icons,item.kind,x+7,y+5,16,p);
                            draw_text(s,font,x+28,y+17,12.,&fit_label(font,&item.name,12.,(tile.w-30).max(10)as f32),p.label);
                        }
                        ViewKind::Icons=>{
                            let size=f.icon_px();
                            file_icon(s,icons,item.kind,x+(f.cell_width()-size as i32)/2,y+5,size,p);
                            centered(s,font,tile,y+size as i32+22,&item.name,12.,p.label);
                        }
                    }
                }
                if f.items.is_empty(){centered(s,font,v,v.y+29,if f.filter.is_empty(){"Folder is empty"}else{"No files match the filter"},13.,p.muted);}
            });
            let rows=f.items.len().div_ceil(f.cols()as usize);
            if rows>f.rows()as usize&&f.viewport.h>0{
                let track=Rect::new(pane.x+pane.w-6,v.y,4,v.h);
                track.fill(s,translucent(p.muted,24));
                let height=(track.h*f.rows()/(rows as i32)).max(12).min(track.h);
                let range=(rows-f.rows()as usize).max(1);
                let top=track.y+(track.h-height)*f.scroll_row.min(range)as i32/(range as i32);
                Rect::new(track.x,top,track.w,height).fill(s,translucent(p.muted,180));
            }
        });
    }
    fn paint_info(&self,s:&mut Surface,font:&Font,f:&Files,icons:&Icons){
        let r=self.layout.info;if r.w<=0{return;}
        let p=f.pal;r.fill(s,p.header_bg);
        Rect::new(r.x,r.y,1,r.h).fill(s,translucent(p.muted,55));
        let item=f.single_index().and_then(|i|f.items.get(i));
        let k=item.map(|i|i.kind).unwrap_or(IconKind::Folder);
        let size=96;
        file_icon(s,icons,k,r.x+(r.w-size as i32)/2,r.y+18,size,p);
        let title=item.map(|i|i.name.as_str()).unwrap_or_else(||Self::label(&f.path));
        centered(s,font,r,r.y+135,title,14.,p.label);
        Rect::new(r.x+12,r.y+148,r.w-24,1).fill(s,translucent(p.muted,55));
        let mut metadata=alloc::vec![("Type",String::from(k.label()))];
        if let Some(bytes)=item.and_then(|i|i.bytes){metadata.push(("Size",format_size(bytes)));}
        metadata.push(("Location",if let Some(item)=item.filter(|_|!f.restricted()){f.child_path(&item.name)}else{f.path.clone()}));
        if item.is_none(){metadata.push(("Items",format!("{}",f.items.len())));}
        let mut y=r.y+172;
        for(key,value)in metadata{
            if y+16>=r.y+r.h{break;}
            draw_text(s,font,r.x+15,y,11.,key,p.muted);
            draw_text(s,font,r.x+83,y,12.,&fit_label(font,&value,12.,(r.w-90).max(14)as f32),p.label);
            y+=24;
        }
    }
    fn paint_status(&self,s:&mut Surface,font:&Font,f:&Files){
        let r=self.layout.status;let p=f.pal;
        r.fill(s,p.status_bg);Rect::new(0,r.y,r.w,1).fill(s,translucent(p.muted,55));
        let folders=f.items.iter().filter(|i|i.is_dir()).count();
        let size=f.items.iter().filter(|i|!i.is_dir()).try_fold(0u64,|sum,i|sum.checked_add(i.bytes?));
        let mut text=if !f.status.is_empty(){f.status.clone()}
            else if !f.selection.selected.is_empty(){format!("{} selected",f.selection.selected.len())}
            else{
                let files=f.items.len()-folders;
                let mut t=format!("{} {}, {} {}",folders,if folders==1{"folder"}else{"folders"},
                    files,if files==1{"file"}else{"files"});
                if let Some(bytes)=size{if bytes>0{t.push_str(&format!(" ({})",format_size(bytes)));}}
                t
            };
        if !f.filter.is_empty(){text.push_str(&format!("  ·  Filter: {}",f.filter));}
        let z=self.zoom_rect(f);let max=(if z.w>0{z.x}else{r.w})-self.layout.places.w-18;
        draw_text(s,font,self.layout.places.w+8,r.y+16,11.,&fit_label(font,&text,11.,max.max(20)as f32),p.label);
        if z.w<=0{return;}
        draw_text(s,font,z.x,z.y+12,11.,"Zoom",p.muted);
        line(s,z.x+41,z.y+8,z.x+48,z.y+8,p.label);
        let start=z.x+59;let end=z.x+z.w-23;let cy=z.y+8;
        Rect::new(start,cy-1,end-start,3).fill(s,translucent(p.muted,100));
        let knob=start+(end-start)*f.zoom as i32/(ICON_LEVELS.len()-1)as i32;
        Rect::new(start,cy-1,(knob-start).max(1),3).fill(s,p.accent);
        for(row,width)in[3,7,9,9,9,9,9,7,3].iter().enumerate(){
            Rect::new(knob-*width/2,cy-4+row as i32,*width,1).fill(s,p.label);
        }
        glyph(s,end+7,z.y+1,Glyph::Plus,p.label);
    }
    fn paint_menu(&self,s:&mut Surface,font:&Font,f:&Files){
        let Some(kind)=self.menu else{return;};let rows=self.menu_entries(f,kind);
        let r=self.menu_rect(kind,rows.len());let p=f.pal;
        Rect::new(r.x+2,r.y+3,r.w,r.h).fill(s,Color::rgba(0,0,0,75));
        r.fill(s,p.header_bg);r.stroke(s,translucent(p.muted,110));
        s.with_clip(r.sdk(),|s|{
            for(i,row)in rows.iter().enumerate(){
                let item=Rect::new(r.x+4,r.y+4+i as i32*24,r.w-8,24);
                if row.enabled&&self.hovered(item){item.fill(s,p.sel_bg);}
                let c=if row.enabled{p.label}else{translucent(p.muted,155)};
                if row.checked{glyph(s,item.x+4,item.y+4,Glyph::Check,p.accent);} else if matches!(row.command,Command::ToggleMenu(MenuKind::Sort)){glyph(s,item.x+4,item.y+4,Glyph::Sort,c);}
                draw_text(s,font,item.x+25,item.y+16,12.,&fit_label(font,&row.label,12.,(item.w-34).max(10)as f32),c);
                if row.submenu{glyph(s,item.x+item.w-17,item.y+4,Glyph::Chevron,c);}
            }
        });
    }
}
