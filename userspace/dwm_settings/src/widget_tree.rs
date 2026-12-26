//! Original Dunit desktop widget document and geometry contract.
//! No I/O, interpreter, process execution or network access. The caller
//! supplies the existing desktop action allowlist and owns resource loading.
extern crate alloc;
use alloc::{string::String, vec, vec::Vec};

pub const MAX_DOCUMENT: usize = 32 * 1024;
pub const MAX_NODES: usize = 64;
pub const MAX_STATES: usize = 16;
pub const MAX_DEPTH: usize = 8;
pub const MAX_IMAGES: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind { Row, Column, Grid, Stack, Text, Image, Button, Check, Slider, Progress, Ring, Calendar, Clock }
impl Kind {
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "row" => Self::Row, "column" => Self::Column, "grid" => Self::Grid,
            "stack" => Self::Stack, "text" => Self::Text, "image" => Self::Image, "button" => Self::Button,
            "check" => Self::Check, "ring" => Self::Ring, "calendar" => Self::Calendar, "clock" => Self::Clock,
            "slider" => Self::Slider, "progress" => Self::Progress, _ => return None,
        })
    }
    fn container(self) -> bool { matches!(self, Self::Row | Self::Column | Self::Grid | Self::Stack) }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source { Literal, MemoryPercent, ProcessCount, UptimeSeconds, Date, Time, Weekday, State(usize), LuaText }
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action { None, Desktop(String), SetState(usize, i32), ToggleState(usize) }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct State { pub id: String, pub min: i32, pub max: i32, pub value: i32 }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align { Start, Center, End }
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Anchor { TopLeft, TopRight, BottomLeft, BottomRight, Center }
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum ImageFit { Contain, Cover }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub id: String,
    pub kind: Kind,
    pub children: Vec<usize>,
    pub columns: u32,
    pub gap: i32,
    pub padding: i32,
    /// Main-axis fixed size in parent Row/Column. Zero shares free space.
    pub size: i32,
    pub weight: u32,
    pub text: String,
    pub source: Source,
    pub image: String,
    pub action: Action,
    pub min: i32,
    pub max: i32,
    pub value: i32,
    pub class: String,
    pub color: Option<u32>,
    pub font_px: u32,
    pub align: Align,
    pub timezone_minutes: i32,
    pub monday_first: bool,
    pub numbered: bool,
    pub image_fit: ImageFit,
}
impl Node {
    fn new(id: &str) -> Self {
        Self { id: id.into(), kind: Kind::Text, children: Vec::new(), columns:2,
            gap:6, padding:0, size:0, weight:1, text:String::new(),
            source:Source::Literal, image:String::new(), action:Action::None,
            min:0, max:100, value:0, class:String::new(), color:None, font_px:0, align:Align::Start, timezone_minutes:0, monday_first:true, numbered:false, image_fit:ImageFit::Contain }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WidgetSpec {
    pub id: String,
    pub enabled: bool,
    pub x: i32, pub y: i32, pub width: i32, pub height: i32,
    pub refresh_ms: u32,
    pub anchor: Anchor,
    pub root: usize,
    pub nodes: Vec<Node>,
    pub states: Vec<State>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Error { pub line: usize, pub reason: &'static str }
impl core::fmt::Display for Error {
    fn fmt(&self, out: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(out, "widget line {}: {}", self.line, self.reason)
    }
}
type Parsed<T> = Result<T, &'static str>;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect { pub x: i32, pub y: i32, pub w: i32, pub h: i32 }
impl Rect {
    pub fn contains(self, x:i32,y:i32) -> bool {
        self.w > 0 && self.h > 0 && x >= self.x && y >= self.y &&
            x < self.x.saturating_add(self.w) && y < self.y.saturating_add(self.h)
    }
    fn inset(self, padding: i32) -> Self {
        let p = padding.max(0).min(self.w.min(self.h).max(0) / 2);
        Self { x:self.x.saturating_add(p), y:self.y.saturating_add(p),
            w:(self.w - p*2).max(0), h:(self.h-p*2).max(0) }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placed { pub node: usize, pub rect: Rect }

fn ident(s:&str)->bool {
    !s.is_empty() && s.len()<=64 && s.bytes().all(|c| c.is_ascii_alphanumeric() || c==b'_' || c==b'-')
}
fn scalar(s:&str, limit:usize)->Parsed<&str> {
    let v=s.strip_prefix('"').and_then(|v|v.strip_suffix('"')).ok_or("expected quoted string")?;
    if v.len()>limit || v.contains('"') || v.contains('\\') || v.chars().any(char::is_control) { return Err("unsupported string or length"); }
    Ok(v)
}
fn number(s:&str,min:i32,max:i32)->Parsed<i32> {
    let digits=s.strip_prefix('+').or_else(||s.strip_prefix('-')).unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b|b.is_ascii_digit())
        || (digits.len()>1 && digits.starts_with('0')) {return Err("expected canonical decimal integer");}
    let n=s.parse::<i32>().map_err(|_|"expected integer")?;
    if !(min..=max).contains(&n) { return Err("integer outside accepted range"); }
    Ok(n)
}
fn ids(s:&str)->Parsed<Vec<String>> {
    let inner=s.strip_prefix('[').and_then(|s|s.strip_suffix(']')).ok_or("expected ID array")?.trim();
    if inner.is_empty(){return Ok(Vec::new());}
    let mut ids=Vec::new();
    for raw in inner.split(',') {
        let id=scalar(raw.trim(),64)?;
        if !ident(id) || ids.iter().any(|x|x==id) || ids.len()>=MAX_NODES {return Err("invalid or duplicate child id");}
        ids.push(id.into());
    }
    Ok(ids)
}
fn comment(s:&str)->&str {
    let mut quoted=false;
    for (i,c) in s.char_indices() {
        if c=='"'{quoted=!quoted;}
        if c=='#' && !quoted{return &s[..i];}
    }
    s
}
fn bool_value(s:&str)->Parsed<bool>{match s{"true"=>Ok(true),"false"=>Ok(false),_=>Err("expected boolean")}}
fn color(s:&str)->Parsed<u32> {
    let v=scalar(s,9)?.strip_prefix('#').ok_or("expected #RRGGBB or #AARRGGBB")?;
    if !matches!(v.len(),6|8) || !v.bytes().all(|b|b.is_ascii_hexdigit()){return Err("expected #RRGGBB or #AARRGGBB");}
    let n=u32::from_str_radix(v,16).map_err(|_|"invalid color")?;
    Ok(if v.len()==6{n|0xff00_0000}else{n})
}
fn image_path(s:&str)->bool {
    s.starts_with("/assets/") && s.len()<=128 && !s.chars().any(char::is_control)
        && !s.split('/').skip(1).any(|p|p.is_empty() || p=="." || p=="..")
        && (s.ends_with(".svg") || s.ends_with(".rgba") || s.ends_with(".bmp"))
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Section { None, Widget, Node(usize), State(usize) }
struct RawNode {
    node: Node, line: usize, fields: Vec<String>,
    children:Vec<String>, source:String, action:String,
}
impl RawNode {
    fn field(&mut self, key:&str, text:&str)->Parsed<()> {
        if self.fields.iter().any(|s|s==key) { return Err("duplicate node field"); }
        let n=&mut self.node;
        match key {
            "kind"=>n.kind=Kind::parse(scalar(text,16)?).ok_or("unknown node kind")?,
            "children"=>self.children=ids(text)?,
            "columns"=>n.columns=number(text,1,16)? as u32,
            "gap"=>n.gap=number(text,0,64)?,
            "padding"=>n.padding=number(text,0,64)?,
            "size"=>n.size=number(text,0,1024)?,
            "weight"=>n.weight=number(text,1,100)? as u32,
            "text"=>n.text=scalar(text,256)?.into(),
            "source"=>self.source=scalar(text,80)?.into(),
            "image"=>{let path=scalar(text,128)?;if !image_path(path){return Err("image requires a normalized /assets/ path and supported format");}n.image=path.into();}
            "action"=>self.action=scalar(text,128)?.into(),
            "min"=>n.min=number(text,-1_000_000,1_000_000)?,
            "max"=>n.max=number(text,-1_000_000,1_000_000)?,
            "value"=>n.value=number(text,-1_000_000,1_000_000)?,
            "class"=>{let v=scalar(text,128)?;if !v.split_whitespace().all(ident){return Err("invalid style class");}n.class=v.into();}
            "color"=>n.color=Some(color(text)?),
            "font_px"=>n.font_px=number(text,0,96)? as u32,
            "align"=>n.align=match scalar(text,8)?{"start"=>Align::Start,"center"=>Align::Center,"end"=>Align::End,_=>return Err("unknown text alignment")},
            "timezone_minutes"=>n.timezone_minutes=number(text,-720,840)?,
            "monday_first"=>n.monday_first=bool_value(text)?,
            "numbered"=>n.numbered=bool_value(text)?,
            "fit"=>n.image_fit=match scalar(text,8)?{"contain"=>ImageFit::Contain,"cover"=>ImageFit::Cover,_=>return Err("unknown image fit")},
            _=>return Err("unknown node field"),
        }
        self.fields.push(key.into());
        Ok(())
    }
    fn has(&self,k:&str)->bool{self.fields.iter().any(|x|x==k)}
}
/// Version discriminator for catalog loading. A legacy document without
/// [widget].version remains legacy; a present malformed, duplicate or unknown
/// version is an error, never a fallback to the legacy parser.
pub fn document_version(text:&str)->Result<Option<u32>,Error>{
    if text.len()>MAX_DOCUMENT{return Err(Error{line:0,reason:"widget exceeds document budget"});}
    let mut in_widget=false;
    let mut seen=false;
    let mut version=None;
    for (i,line) in text.lines().enumerate(){
        let at=i+1;let line=comment(line).trim();
        if line.starts_with('['){
            in_widget=line=="[widget]";
            if in_widget {
                if seen{return Err(Error{line:at,reason:"duplicate widget section"});}
                seen=true;
            }
        } else if in_widget {
            if let Some((key,value))=line.split_once('='){
                if key.trim()=="version"{
                    if version.is_some(){return Err(Error{line:at,reason:"duplicate widget version"});}
                    let number=number(value.trim(),2,2).map_err(|reason|Error{line:at,reason})?;
                    version=Some(number as u32);
                }
            }
        }
    }
    Ok(version)
}
impl WidgetSpec {
    /// Resolve a checked complete candidate. The owner passes policy::action
    /// (or an equally restrictive caller allowlist) for desktop commands.
    pub fn parse(id:&str,text:&str,allow_action:impl Fn(&str)->bool)->Result<Self,Error>{
        let fail=|line,reason|Error{line,reason};
        if !ident(id) { return Err(fail(0,"invalid widget id")); }
        if text.len()>MAX_DOCUMENT{return Err(fail(0,"widget exceeds document budget"));}
        let mut out=Self{id:id.into(),enabled:true,x:0,y:0,width:320,height:180,
            refresh_ms:1000,anchor:Anchor::TopLeft,root:0,nodes:Vec::new(),states:Vec::new()};
        let mut section=Section::None;
        let mut widget_fields=Vec::<String>::new();
        let mut version=false;
        let mut seen_widget=false;
        let mut root_id=String::new();
        let mut raw=Vec::<RawNode>::new();
        let mut state_fields=Vec::<Vec<String>>::new();
        let mut state_lines=Vec::<usize>::new();
        for (i,line) in text.lines().enumerate() {
            let at=i+1;let line=comment(line).trim();if line.is_empty(){continue;}
            if line.starts_with('[') {
                let name=line.strip_prefix('[').and_then(|s|s.strip_suffix(']')).ok_or(fail(at,"invalid section header"))?;
                if name=="widget" {
                    if seen_widget {return Err(fail(at,"duplicate widget section"));}
                    seen_widget=true;section=Section::Widget; continue;
                }
                let (group,name)=name.split_once('.').ok_or(fail(at,"unknown section"))?;
                if !ident(name){return Err(fail(at,"invalid section id"));}
                match group {
                    "nodes"=>{
                        if raw.len()>=MAX_NODES || raw.iter().any(|n|n.node.id==name) {return Err(fail(at,"duplicate node or node budget exceeded"));}
                        section=Section::Node(raw.len());
                        raw.push(RawNode{node:Node::new(name),line:at,fields:Vec::new(),children:Vec::new(),source:String::new(),action:String::new()});
                    }
                    "states"=>{
                        if out.states.len()>=MAX_STATES || out.states.iter().any(|s|s.id==name){return Err(fail(at,"duplicate state or state budget exceeded"));}
                        section=Section::State(out.states.len());
                        out.states.push(State{id:name.into(),min:0,max:100,value:0});
                        state_lines.push(at);state_fields.push(Vec::new());
                    }
                    _=>return Err(fail(at,"unknown section")),
                }
                continue;
            }
            let (key,value)=line.split_once('=').ok_or(fail(at,"expected field = value"))?;
            let key=key.trim();let value=value.trim();
            let checked=(||->Parsed<()>{
                match section {
                    Section::None=>return Err("field outside section"),
                    Section::Widget=>{
                        if widget_fields.iter().any(|x|x==key){return Err("duplicate widget field");}
                        match key {
                            "version"=>{number(value,2,2)?;version=true;}
                            "root"=>{let v=scalar(value,64)?;if !ident(v){return Err("invalid root id");}root_id=v.into();}
                            "enabled"=>out.enabled=bool_value(value)?,
                            "anchor"=>out.anchor=match scalar(value,16)?{"top-left"=>Anchor::TopLeft,"top-right"=>Anchor::TopRight,"bottom-left"=>Anchor::BottomLeft,"bottom-right"=>Anchor::BottomRight,"center"=>Anchor::Center,_=>return Err("unknown widget anchor")},
                            "x"=>out.x=number(value,0,16384)?,
                            "y"=>out.y=number(value,0,16384)?,
                            "width"=>out.width=number(value,24,1024)?,
                            "height"=>out.height=number(value,24,1024)?,
                            "refresh_ms"=>out.refresh_ms=number(value,100,3_600_000)? as u32,
                            _=>return Err("unknown widget field"),
                        }
                        widget_fields.push(key.into());
                    }
                    Section::Node(n)=>raw[n].field(key,value)?,
                    Section::State(n)=>{
                        if state_fields[n].iter().any(|v|v==key){return Err("duplicate state field");}
                        let value=number(value,-1_000_000,1_000_000)?;
                        match key {"initial"=>out.states[n].value=value,"min"=>out.states[n].min=value,"max"=>out.states[n].max=value,_=>return Err("unknown state field")}
                        state_fields[n].push(key.into());
                    }
                }
                Ok(())
            })();
            checked.map_err(|reason|fail(at,reason))?;
        }
        if !seen_widget || !version || root_id.is_empty() || raw.is_empty(){return Err(fail(0,"widget requires version=2, root and nodes"));}
        for (i,s) in out.states.iter().enumerate(){
            if s.min>=s.max || !(s.min..=s.max).contains(&s.value){return Err(fail(state_lines[i],"invalid state range or initial value"));}
        }
        let node_id=|id:&str|raw.iter().position(|n|n.node.id==id);
        let state_id=|id:&str|out.states.iter().position(|s|s.id==id);
        out.root=node_id(&root_id).ok_or(fail(0,"root node not found"))?;
        let mut owners=vec![0usize;raw.len()];
        let mut images=0usize;
        for r in &raw {
            let mut n=r.node.clone();
            let resolved=(||->Parsed<()> {
                if !r.has("kind"){return Err("node requires kind");}
                if n.kind.container(){
                    if r.children.is_empty(){return Err("container requires children");}
                    if r.has("columns") && n.kind!=Kind::Grid{return Err("only a grid accepts columns");}
                    for id in &r.children {
                        let child=node_id(id).ok_or("unknown child id")?;
                        owners[child]+=1;
                        if owners[child]>1{return Err("a node must have exactly one parent");}
                        n.children.push(child);
                    }
                } else if !r.children.is_empty() || r.has("columns") || r.has("gap") || r.has("padding") {
                    return Err("leaf cannot own layout children");
                }
                n.source=match r.source.as_str(){
                    ""|"literal"=>Source::Literal,
                    "memory_percent"=>Source::MemoryPercent,
                    "process_count"=>Source::ProcessCount,
                    "uptime_seconds"=>Source::UptimeSeconds,
                    "date"=>Source::Date, "time"=>Source::Time, "weekday"=>Source::Weekday,
                    "lua"=>Source::LuaText,
                    s=>Source::State(state_id(s.strip_prefix("state:").ok_or("unknown source")?).ok_or("unknown state source")?),
                };
                if n.source!=Source::Literal && !matches!(n.kind,Kind::Text|Kind::Progress|Kind::Slider|Kind::Ring|Kind::Check){return Err("this node cannot bind a data source");}
                if n.source==Source::LuaText && n.kind!=Kind::Text{return Err("Lua data is text only");}
                if matches!(n.source,Source::Date|Source::Time|Source::Weekday) && n.kind!=Kind::Text{return Err("formatted wall time requires text");}
                if r.has("timezone_minutes") && !matches!(n.kind,Kind::Calendar|Kind::Clock) && !matches!(n.source,Source::Date|Source::Time|Source::Weekday){return Err("timezone only applies to wall time");}
                if r.has("monday_first") && n.kind!=Kind::Calendar{return Err("week start only applies to calendar");}
                if r.has("numbered") && n.kind!=Kind::Clock{return Err("numbered only applies to clocks");}
                if r.has("fit") && n.kind!=Kind::Image{return Err("fit only applies to images");}
                if n.kind==Kind::Image {
                    if n.image.is_empty(){return Err("image requires resource path");}
                    images+=1;if images>MAX_IMAGES{return Err("widget image budget exceeded");}
                } else if !n.image.is_empty(){return Err("only image nodes accept resource path");}
                if n.kind==Kind::Slider {
                    let Source::State(index)=n.source else{return Err("slider requires a state source");};
                    if ["min","max","value"].iter().any(|key|r.has(key)){return Err("slider range comes from its state");}
                    let state=&out.states[index];n.min=state.min;n.max=state.max;n.value=state.value;
                } else if matches!(n.kind,Kind::Progress|Kind::Ring) {
                    if !r.has("min") && !r.has("max") {
                        if let Source::State(index)=n.source {n.min=out.states[index].min;n.max=out.states[index].max;}
                    }
                    if n.min>=n.max{return Err("invalid progress range");}
                    if n.source==Source::Literal && !(n.min..=n.max).contains(&n.value){return Err("progress value outside range");}
                    if n.source!=Source::Literal && r.has("value"){return Err("bound progress cannot declare literal value");}
                } else if ["min","max","value"].iter().any(|key|r.has(key)){return Err("only progress accepts literal range and value");}
                if n.kind==Kind::Check {
                    let Source::State(idx)=n.source else{return Err("check requires binary state");};
                    if !r.action.is_empty() || out.states[idx].min!=0 || out.states[idx].max!=1{return Err("check toggles its bound binary state");}
                    n.action=Action::ToggleState(idx);
                } else if n.kind==Kind::Button {
                    let a=r.action.as_str();
                    n.action=if let Some(spec)=a.strip_prefix("state:") {
                        let (id,value)=spec.split_once(':').ok_or("state action requires state:id:value")?;
                        let idx=state_id(id).ok_or("unknown action state")?;
                        Action::SetState(idx,number(value,out.states[idx].min,out.states[idx].max)?)
                    } else if let Some(id)=a.strip_prefix("toggle:") {
                        let idx=state_id(id).ok_or("unknown toggle state")?;
                        if out.states[idx].min!=0 || out.states[idx].max!=1{return Err("toggle requires state range 0..1");}
                        Action::ToggleState(idx)
                    } else if !a.is_empty() && allow_action(a){Action::Desktop(a.into())}
                    else {return Err("button requires an allowlisted action");};
                } else if !r.action.is_empty(){return Err("only buttons accept actions");}
                Ok(())
            })();
            resolved.map_err(|reason|fail(r.line,reason))?;
            out.nodes.push(n);
        }
        if owners[out.root]!=0 || owners.iter().enumerate().any(|(i,&n)|i!=out.root&&n!=1){
            return Err(fail(0,"tree requires one root and exactly one owner for every child"));
        }
        let mut visited=vec![false;out.nodes.len()];
        fn visit(nodes:&[Node],at:usize,seen:&mut[bool],depth:usize)->Parsed<()> {
            if depth>MAX_DEPTH || seen[at]{return Err("widget tree cycle or depth exceeded");}
            seen[at]=true;
            for &child in &nodes[at].children {visit(nodes,child,seen,depth+1)?;}
            Ok(())
        }
        visit(&out.nodes,out.root,&mut visited,1).map_err(|r|fail(0,r))?;
        if visited.iter().any(|&v|!v){return Err(fail(0,"unreachable widget node"));}
        Ok(out)
    }

    /// Compute the same bounded card placement used for hit testing and paint.
    pub fn card_rect(&self,area:Rect)->Rect {
        let w=self.width.min(area.w).max(0);
        let h=self.height.min(area.h).max(0);
        let mx=(area.w-w).max(0);
        let my=(area.h-h).max(0);
        let (x,y)=match self.anchor{
            Anchor::TopLeft=>(self.x,self.y),
            Anchor::TopRight=>(mx-self.x,self.y),
            Anchor::BottomLeft=>(self.x,my-self.y),
            Anchor::BottomRight=>(mx-self.x,my-self.y),
            Anchor::Center=>(mx/2+self.x,my/2+self.y),
        };
        Rect{x:area.x.saturating_add(x.clamp(0,mx)),y:area.y.saturating_add(y.clamp(0,my)),w,h}
    }

    /// The caller supplies the clipped card body. Every returned rectangle
    /// describes both the native paint and input cell. Geometry is bounded and
    /// independent of the source values; updates do not cause layout feedback.
    pub fn layout(&self,rect:Rect)->Vec<Placed>{
        let rect=Rect{w:rect.w.clamp(0,16384),h:rect.h.clamp(0,16384),..rect};
        let mut result=Vec::with_capacity(self.nodes.len());
        self.place(self.root,rect,&mut result);
        result
    }
    fn place(&self,idx:usize,rect:Rect,out:&mut Vec<Placed>){
        out.push(Placed{node:idx,rect});
        let n=&self.nodes[idx];
        if n.children.is_empty(){return;}
        let inner=rect.inset(n.padding);
        if n.kind==Kind::Stack {
            for &child in &n.children {self.place(child,inner,out);}
            return;
        }
        if n.kind==Kind::Grid {
            let cols=(n.columns as usize).min(n.children.len()).max(1);
            let rows=n.children.len().div_ceil(cols);
            for (i,&child) in n.children.iter().enumerate(){
                let (x,w)=slot(inner.w,i%cols,cols,n.gap);
                let (y,h)=slot(inner.h,i/cols,rows,n.gap);
                self.place(child,Rect{x:inner.x.saturating_add(x),y:inner.y.saturating_add(y),w,h},out);
            }
            return;
        }
        let horizontal=n.kind==Kind::Row;
        let span=if horizontal{inner.w}else{inner.h};
        let count=n.children.len() as i32;
        let gap=if count>1 {n.gap.min(span/(count-1))} else{0};
        let usable=span-gap*(count-1);
        let fixed:i64=n.children.iter().map(|&i|self.nodes[i].size.max(0) as i64).sum();
        let weight:i64=n.children.iter().map(|&i|{let c=&self.nodes[i];if c.size==0{c.weight as i64}else{0}}).sum();
        let fixed_avail=fixed.min(usable as i64);
        let flex_avail=usable as i64-fixed_avail;
        let mut fixed_done=0i64;let mut flex_done=0i64;let mut cursor=0i32;
        for &child in &n.children {
            let c=&self.nodes[child];
            let length=if c.size>0 {
                let start=fixed_done*fixed_avail/fixed.max(1);
                fixed_done+=c.size as i64;
                fixed_done*fixed_avail/fixed.max(1)-start
            } else {
                let start=flex_done*flex_avail/weight.max(1);
                flex_done+=c.weight as i64;
                flex_done*flex_avail/weight.max(1)-start
            } as i32;
            let r=if horizontal{Rect{x:inner.x.saturating_add(cursor),y:inner.y,w:length,h:inner.h}}
                else{Rect{x:inner.x,y:inner.y.saturating_add(cursor),w:inner.w,h:length}};
            self.place(child,r,out);
            cursor+=length+gap;
        }
    }
    /// Locally owned numeric state. Invalid indices return false and do not
    /// mutate anything; an interactive slider can saturate at the ends.
    pub fn set_state(&mut self,index:usize,value:i32)->bool{
        if let Some(state)=self.states.get_mut(index){state.value=value.clamp(state.min,state.max);true}else{false}
    }
}
fn slot(span:i32,index:usize,count:usize,gap:i32)->(i32,i32){
    let n=count.max(1) as i32;
    let i=index as i32;
    let gap=if n>1 {gap.min(span/(n-1))} else {0};
    let usable=span-gap*(n-1);
    let start=usable*i/n;
    let end=usable*(i+1)/n;
    (start+gap*i,end-start)
}

#[cfg(test)]
mod tests {
    use super::*;
    const DOC:&str=r#"
[widget]
version=2
root="root"
x=20
y=30
width=280
height=140
refresh_ms=500
[states.level]
min=0
max=100
initial=30
[nodes.root]
kind="column"
padding=5
gap=5
children=["title","body"]
[nodes.title]
kind="text"
text="Memory # actual"
source="memory_percent"
size=24
[nodes.body]
kind="grid"
columns=2
children=["level","bar","launch","reset"]
[nodes.level]
kind="slider"
source="state:level"
[nodes.bar]
kind="progress"
source="state:level"
[nodes.launch]
kind="button"
text="Settings"
action="launch:gui_settings"
[nodes.reset]
kind="button"
action="state:level:0"
text="Reset"
"#;
    fn parse(text:&str)->Result<WidgetSpec,Error>{WidgetSpec::parse("demo",text,|a|a=="launch:gui_settings")}
    #[test]fn composable_stack_anchor_and_checked_state(){
        let text=r#"
[widget]
version=2
root="root"
anchor="bottom-right"
x=8
y=12
width=160
height=180
[states.done]
min=0
max=1
initial=0
[nodes.root]
kind="stack"
padding=4
children=["photo","controls"]
[nodes.photo]
kind="image"
image="/assets/photo.bmp"
fit="cover"
[nodes.controls]
kind="column"
children=["clock","check"]
[nodes.clock]
kind="clock"
timezone_minutes=540
numbered=true
[nodes.check]
kind="check"
source="state:done"
text="Done"
"#;
        let spec=parse(text).unwrap();
        let card=spec.card_rect(Rect{x:10,y:20,w:400,h:300});
        assert_eq!(card,Rect{x:242,y:128,w:160,h:180});
        let p=spec.layout(card);
        assert_eq!(p[1].rect,p[2].rect);
        assert_eq!(p[3].rect.h+p[4].rect.h+6,p[2].rect.h);
        assert_eq!(spec.nodes[1].image_fit,ImageFit::Cover);
        assert_eq!(spec.nodes[4].action,Action::ToggleState(0));
        assert!(parse(&text.replace("max=1","max=2")).is_err());
        assert!(parse(&text.replace("timezone_minutes=540","timezone_minutes=900")).is_err());
        assert!(parse(&text.replace("kind=\"clock\"","kind=\"text\"")).is_err());
    }
    #[test]fn discriminates_legacy_and_never_falls_back_on_bad_version(){
        assert_eq!(document_version("[widget]\nstyle=\"analog\"\nsize=160").unwrap(),None);
        assert_eq!(document_version(DOC).unwrap(),Some(2));
        for malformed in ["[widget]\nversion=3","[widget]\nversion=\"2\"", "[widget]\nversion=2\nversion=2", "[widget]\nversion=2\n[widget]"] {
            assert!(document_version(malformed).is_err());
        }
    }
    #[test]fn checked_tree_and_state(){
        let mut w=parse(DOC).unwrap();
        assert_eq!(w.nodes.len(),7);assert_eq!(w.nodes[1].source,Source::MemoryPercent);
        assert_eq!(w.nodes[1].text,"Memory # actual");
        assert_eq!(w.nodes[3].source,Source::State(0));
        assert_eq!((w.nodes[3].min,w.nodes[3].max,w.nodes[3].value),(0,100,30));
        assert_eq!(w.nodes[5].action,Action::Desktop("launch:gui_settings".into()));
        assert_eq!(w.nodes[6].action,Action::SetState(0,0));
        assert!(w.set_state(0,200));assert_eq!(w.states[0].value,100);
        assert!(!w.set_state(99,0));
    }
    #[test]fn exact_bounded_nested_geometry(){
        let w=parse(DOC).unwrap();let r=Rect{x:20,y:30,w:280,h:140};
        let layout=w.layout(r);assert_eq!(layout.len(),7);
        let get=|idx|layout.iter().find(|p|p.node==idx).unwrap().rect;
        assert_eq!(get(1),Rect{x:25,y:35,w:270,h:24});
        assert_eq!(get(2),Rect{x:25,y:64,w:270,h:101});
        // All cells stay within parent and share exact hit-test boundaries.
        for r in [r,Rect{x:0,y:0,w:4,h:3},Rect{x:11,y:7,w:0,h:0}] {
            let layout=w.layout(r);
            for p in layout {
                assert!(p.rect.w>=0&&p.rect.h>=0);
                assert!(p.rect.x>=r.x&&p.rect.y>=r.y);
                assert!(p.rect.x+p.rect.w<=r.x+r.w&&p.rect.y+p.rect.h<=r.y+r.h);
            }
        }
        let a=get(3);let b=get(4);
        assert!(a.x+a.w<=b.x);
        assert!(a.contains(a.x,a.y));assert!(!a.contains(b.x,b.y));
    }
    #[test]fn unsafe_or_invalid_candidates_reject(){
        for changed in [
            DOC.replace("launch:gui_settings","shell:sh"),
            DOC.replace("launch:gui_settings","launch:unknown"),
            DOC.replace("state:level:0","state:level:200"),
            DOC.replace("state:level:0","toggle:level"),
            DOC.replace("source=\"state:level\"","source=\"state:missing\""),
            DOC.replace("source=\"state:level\"","source=\"lua\""),
            DOC.replace("children=[\"title\",\"body\"]","children=[\"title\",\"body\",\"title\"]"),
            DOC.replace("children=[\"title\",\"body\"]","children=[\"root\",\"body\"]"),
            DOC.replace("children=[\"title\",\"body\"]","children=[\"title\"]"),
            DOC.replace("refresh_ms=500","refresh_ms=1"),
            DOC.replace("width=280","width=0280"),
            DOC.replace("initial=30","initial=101"),
            DOC.replace("size=24","size=24\nsize=20"),
            DOC.replace("kind=\"slider\"","kind=\"slider\"\nmin=5"),
            DOC.replace("kind=\"button\"","kind=\"image\"\nimage=\"/persist/private.svg\""),
        ]{assert!(parse(&changed).is_err(),"accepted {changed}");}
    }
}
