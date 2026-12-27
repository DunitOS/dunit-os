//! One authenticated GUI transport, multiple top-level and optionally related surfaces.
//! This is an opt-in alternative to the single-window SDK. No INP1/XFR1,
//! relative pointer mode, or unverified global placement.
use super::*;
use alloc::string::String;

const REQUIRED:u64=FEATURE_MULTI_SURFACE_V1|FEATURE_SCREEN_INFO_V1;
const MAX_SURFACES:usize=4;
const DRAIN_LIMIT:usize=32;

/// An opaque, non-reused object identifier in this connection.
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub struct SurfaceId(u64);
impl SurfaceId {
    pub fn raw(self)->u64 {self.0}
}

/// An anchored related surface. A popup has no decorations and
/// receives advisory scoped close on outside dismissal. A transient has
/// decorations. Explicit modal roles require a negotiated modal profile;
/// they block the owning window group or the authenticated application respectively.
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum RelatedRole { Popup, Transient, WindowModal, ApplicationModal }

/// The wire event retains its surface identity. Screen geometry is a separate
/// connection event. Resize is acknowledged before delivery to the consumer.
#[derive(Debug)]
pub enum MultiEvent {
    Screen(ScreenInfo),
    Resized{surface:SurfaceId,width:u32,height:u32},
    Surface{surface:SurfaceId,event:Event},
}
/// Publish outcome: a new image of the acknowledged size is required after a
/// concurrent configure. If the attach cannot be legally committed, retire
/// that surface and its live descendants (not unrelated siblings) through
/// child-first cleanup barriers. Call surface_id to reconcile descendants.
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum PresentOutcome { Presented, NeedsResize, Retired }

struct Surface {
    id:SurfaceId,
    parent:Option<SurfaceId>,
    width:u32,
    height:u32,
    configure:u64,
    current:Option<Buffer>,
    geometry:Option<SurfaceGeometry>,
}

pub struct MultiWindowConnection {
    // Reuse the already audited authenticated process inbox, serial stream,
    // CAP1 transport and exact buffer-release queue. Never call Window's
    // single-surface API or populate its single-surface record.
    wire:Window,
    surfaces:Vec<Surface>,
}

impl MultiWindowConnection {
    pub fn connect(format:PixelFormat)->Result<Self> {
        Self::connect_options(format,0)
    }
    /// Offer related surfaces, while allowing a multi+screen-only server.
    /// Inspect supports_related before choosing a related-surface UI.
    pub fn connect_with_related(format:PixelFormat)->Result<Self> {
        Self::connect_options(format,FEATURE_RELATED_SURFACE_V1)
    }
    /// Offer modal and related profiles; the old multi+screen contract
    /// remains mandatory and callers explicitly inspect supports_modal.
    pub fn connect_with_modal(format:PixelFormat)->Result<Self> {
        Self::connect_options(format,FEATURE_RELATED_SURFACE_V1|FEATURE_MODAL_SURFACE_V1)
    }
    /// Offer optional scoped inline text clipboard together with related and
    /// modal support. Existing multi+screen is still mandatory.
    pub fn connect_with_clipboard(format:PixelFormat)->Result<Self>{
        Self::connect_options(format,FEATURE_RELATED_SURFACE_V1|FEATURE_MODAL_SURFACE_V1|FEATURE_SCOPED_TEXT_CLIPBOARD_V1)
    }
    fn connect_options(format:PixelFormat, optional:u64)->Result<Self> {
        let offered=REQUIRED|optional|if format==PixelFormat::Argb8888{FEATURE_ARGB8888}else{0};
        let connection=Window::connect_required(offered,REQUIRED,format)?;
        if connection.screen_info().is_none() {
            return Err(Error(libdunit::EOPNOTSUPP));
        }
        Ok(Self{wire:connection.window,surfaces:Vec::new()})
    }
    pub fn screen_info(&self)->Option<ScreenInfo>{self.wire.screen_info()}
    pub fn supports_related(&self)->bool{self.wire.features&FEATURE_RELATED_SURFACE_V1!=0}
    pub fn supports_modal(&self)->bool{self.supports_related()&&self.wire.features&FEATURE_MODAL_SURFACE_V1!=0}
    pub fn supports_clipboard(&self)->bool{self.wire.features&FEATURE_SCOPED_TEXT_CLIPBOARD_V1!=0}
    pub fn negotiated_features(&self)->u64{self.wire.features}
    pub fn surface_id(&self,id:u64)->Option<SurfaceId>{
        self.surfaces.iter().find(|s|s.id.0==id).map(|s|s.id)
    }
    fn index(&self,id:SurfaceId)->Result<usize>{
        self.surfaces.iter().position(|s|s.id==id).ok_or(Error(libdunit::EINVAL))
    }
    pub fn size(&self,id:SurfaceId)->Result<(u32,u32)>{
        let s=&self.surfaces[self.index(id)?];Ok((s.width,s.height))
    }
    pub fn geometry(&self,id:SurfaceId)->Result<Option<SurfaceGeometry>>{
        Ok(self.surfaces[self.index(id)?].geometry)
    }
    fn object(&mut self)->Result<u64>{
        let id=self.wire.next_object;
        self.wire.next_object=id.checked_add(1).filter(|n|*n<=u32::MAX as u64).ok_or(Error(libdunit::EFBIG))?;
        Ok(id)
    }
    fn healthy(&self)->Result<()> {
        if self.wire.failed{Err(Error(libdunit::EPIPE))}else{Ok(())}
    }
    fn request(&mut self,object:u64,req:Request)->Result<u64>{
        self.healthy()?;
        let serial=self.wire.send(object,req)?;
        self.wire.until(|h,e|h.object==object&&matches!(e,Event::Result{request} if *request==serial))?;
        Ok(serial)
    }
    fn is_bad_serial(&self,id:SurfaceId)->bool {
        self.wire.protocol_error==Some((id.0,self.wire.serial,ErrorCode::BadSerial.code(),0))
    }
    fn latest_configure(&mut self,id:SurfaceId)->Option<(Header,Event)> {
        let mut latest:Option<(Header,Event)>=None;
        self.wire.pending.retain(|(h,e)|{
            if h.object!=id.0||!matches!(e,Event::Configure{..}){return true;}
            if latest.as_ref().is_none_or(|(old,_)|h.serial>old.serial){latest=Some((*h,e.clone()));}
            false
        });
        latest
    }
    fn apply_configure(&mut self,id:SurfaceId,mut packet:(Header,Event))->Result<(u32,u32)> {
        for _ in 0..MAX_RETRIES {
            let (header,event)=packet;
            let Event::Configure{width,height,scale,..}=event else{return Err(Error(libdunit::EIO));};
            if header.object!=id.0 || scale!=1 {return Err(Error(libdunit::EOPNOTSUPP));}
            buffer_bytes(width,height)?;
            match self.request(id.0,Request::AckConfigure{configure:header.serial}) {
                Ok(_)=>{
                    let i=self.index(id)?;
                    let s=&mut self.surfaces[i];
                    s.width=width;s.height=height;s.configure=header.serial;
                    return Ok((width,height));
                }
                Err(e) if self.is_bad_serial(id)=>{
                    packet=self.latest_configure(id).ok_or(e)?;
                }
                Err(e)=>return Err(e),
            }
        }
        Err(Error(libdunit::EAGAIN))
    }
    /// Drain ready packets before importing a new image. Preserve every
    /// sibling-scoped event in the existing bounded queue.
    fn drain_ready(&mut self)->Result<()> {
        for _ in 0..DRAIN_LIMIT {
            let Some(packet)=self.wire.packet(Instant::now()?,Duration::ZERO,None)? else{break;};
            if self.wire.pending.len()==MAX_DEFERRED{return Err(Error(libdunit::ENOBUFS));}
            self.wire.pending.push_back(packet);
        }
        Ok(())
    }
    pub fn create_top_level(&mut self,width:u32,height:u32)->Result<SurfaceId>{
        self.create(width,height,None,Request::CreateSurface{role:ROLE_TOPLEVEL,width,height,format:self.wire.format.raw()})
    }
    /// Create an anchored child of a live surface in this connection. The
    /// signed origin is parent-content-local; the server reports actual
    /// (possibly constrained) placement via SurfaceGeometry.
    pub fn create_related(&mut self,parent:SurfaceId,role:RelatedRole,x:i32,y:i32,width:u32,height:u32)->Result<SurfaceId>{
        self.healthy()?;
        if !self.supports_related(){return Err(Error(libdunit::EOPNOTSUPP));}
        self.index(parent)?;
        let limit=SCREEN_DIM_MAX as i32;
        if !(-limit..=limit).contains(&x)||!(-limit..=limit).contains(&y){return Err(Error(libdunit::EINVAL));}
        let role=match role{
            RelatedRole::Popup=>ROLE_POPUP,RelatedRole::Transient=>ROLE_TRANSIENT,
            RelatedRole::WindowModal if self.supports_modal()=>ROLE_WINDOW_MODAL,
            RelatedRole::ApplicationModal if self.supports_modal()=>ROLE_APPLICATION_MODAL,
            _=>return Err(Error(libdunit::EOPNOTSUPP)),
        };
        self.create(width,height,Some(parent),Request::CreateRelatedSurface{role,parent:parent.raw(),width,height,format:self.wire.format.raw(),x,y})
    }
    fn create(&mut self,width:u32,height:u32,parent:Option<SurfaceId>,request:Request)->Result<SurfaceId>{
        self.healthy()?;
        buffer_bytes(width,height)?;
        if self.surfaces.len()>=MAX_SURFACES{return Err(Error(libdunit::ENOSPC));}
        let id=SurfaceId(self.object()?);
        self.request(id.0,request)?;
        self.surfaces.push(Surface{id,parent,width,height,configure:0,current:None,geometry:None});
        let initial=self.wire.until(|h,e|h.object==id.0&&matches!(e,Event::Configure{..}));
        let result=initial.and_then(|packet|self.apply_configure(id,packet).map(|_|()));
        if let Err(e)=result {
            if self.destroy(id).is_err(){self.wire.failed=true;}
            return Err(e);
        }
        Ok(id)
    }
    pub fn set_title(&mut self,id:SurfaceId,title:&str)->Result<()>{
        self.index(id)?;
        if title.len()>160||title.contains('\0'){return Err(Error(libdunit::EINVAL));}
        self.request(id.0,Request::SetTitle(String::from(title))).map(|_|())
    }
    /// Publish at most 192 UTF-8 bytes from the current keyboard-focused
    /// mapped surface. Empty clears the scoped selection. No legacy bridge.
    pub fn set_clipboard_text(&mut self,id:SurfaceId,text:&str)->Result<()>{
        self.clipboard_ready(id)?;
        if text.len()>MAX_CLIPBOARD_TEXT_BYTES{return Err(Error(libdunit::EFBIG));}
        if text.contains('\0'){return Err(Error(libdunit::EINVAL));}
        let serial=self.wire.send(id.0,Request::SetClipboardText(String::from(text)))?;
        let result=self.wire.until(|h,e|h.object==id.0&&matches!(e,Event::Result{request} if *request==serial)).map(|_|());
        self.clipboard_result(id,serial,result)
    }
    /// Read the current scoped-only text selection for the exact focused
    /// surface. No broadcast, host synchronization or deferred transfer.
    pub fn clipboard_text(&mut self,id:SurfaceId)->Result<Option<String>>{
        self.clipboard_ready(id)?;
        let serial=self.wire.send(id.0,Request::GetClipboardText)?;
        let result=self.wire.until(|h,e|h.object==id.0&&matches!(e,Event::ClipboardText{request,..} if *request==serial))
            .and_then(|(_,e)|match e{Event::ClipboardText{text,..}=>Ok(text),_=>Err(Error(libdunit::EIO))});
        self.clipboard_result(id,serial,result)
    }
    fn clipboard_ready(&self,id:SurfaceId)->Result<()>{
        self.healthy()?;
        if !self.supports_clipboard(){return Err(Error(libdunit::EOPNOTSUPP));}
        if self.surfaces[self.index(id)?].current.is_none(){return Err(Error(libdunit::EBUSY));}
        Ok(())
    }
    fn clipboard_result<T>(&mut self,id:SurfaceId,serial:u64,result:Result<T>)->Result<T>{
        if result.is_err(){
            for (code,errno) in [(ErrorCode::AccessDenied,libdunit::EACCES),(ErrorCode::Unsupported,libdunit::EOPNOTSUPP)]{
                if self.wire.protocol_error==Some((id.0,serial,code.code(),0)){return Err(Error(errno));}
            }
            // An unrecognized or missing reply cannot safely be retried on
            // this synchronous stream; never expose stale clipboard data.
            self.wire.failed=true;
        }
        result
    }
    fn retire(&mut self,buffer:Buffer,release:bool)->Result<()>{
        if release{self.wire.await_release(&buffer)?;}
        self.request(buffer.object,Request::DestroyBuffer)?;
        Ok(())
    }
    /// Destroy only this surface. Existing siblings and transport survive.
    /// Returns EBUSY without a wire request if a live child remains.
    /// The reference model emits release/leave before the result barrier.
    pub fn destroy(&mut self,id:SurfaceId)->Result<()> {
        self.healthy()?;
        let i=self.index(id)?;
        if self.surfaces.iter().any(|s|s.parent==Some(id)){return Err(Error(libdunit::EBUSY));}
        self.request(id.0,Request::DestroySurface)?;
        let surface=self.surfaces.remove(i);
        self.wire.pending.retain(|(h,_)|h.object!=id.0);
        if let Some(buffer)=surface.current {
            if let Err(e)=self.retire(buffer,true){self.wire.failed=true;return Err(e);}
        }
        Ok(())
    }
    fn retire_pending(&mut self,id:SurfaceId,buffer:Buffer)->Result<()>{
        // An accepted attach with no successful commit has release token 0.
        // Destroy first so the compositor's cleanup barrier retires it.
        self.destroy_tree(id)?;
        self.retire(buffer,true)
    }
    fn destroy_tree(&mut self,id:SurfaceId)->Result<()> {
        // Only used for a failed pending resize transaction. Children are
        // retired first, never crossing another top-level tree.
        while let Some(child)=self.surfaces.iter().find(|s|s.parent==Some(id)).map(|s|s.id) {
            self.destroy_tree(child)?;
        }
        self.destroy(id)
    }
    /// Copy a complete caller-owned image into fresh private storage. Scope
    /// configure, attach, callback and release to the selected surface/object.
    pub fn present_pixels(&mut self,id:SurfaceId,width:u32,height:u32,stride:usize,source:&[u32])->Result<PresentOutcome>{
        self.healthy()?;
        let i=self.index(id)?;
        if let Some(parent)=self.surfaces[i].parent {
            if self.surfaces[self.index(parent)?].current.is_none() {
                // Commit of a related image requires a mapped parent.
                return Err(Error(libdunit::EBUSY));
            }
        }
        buffer_bytes(width,height)?;
        let w=width as usize;let h=height as usize;
        let needed=(h-1).checked_mul(stride).and_then(|n|n.checked_add(w)).ok_or(Error(libdunit::EINVAL))?;
        if stride<w||stride>DIM_MAX as usize||source.len()<needed{return Err(Error(libdunit::EINVAL));}
        let result=self.present_inner(id,width,height,stride,source);
        // No guessed success after an unknown transport/transaction outcome.
        if result.is_err(){self.wire.failed=true;}
        result
    }
    fn present_inner(&mut self,id:SurfaceId,width:u32,height:u32,stride:usize,source:&[u32])->Result<PresentOutcome>{
        self.index(id)?;
        self.drain_ready()?;
        if let Some(packet)=self.latest_configure(id){self.apply_configure(id,packet)?;}
        if self.size(id)?!=(width,height){return Ok(PresentOutcome::NeedsResize);}
        let mut buffer=Buffer::new(width,height,self.object()?)?;
        let w=width as usize;let h=height as usize;
        // SAFETY: fresh private mapped storage, exact buffer_bytes length,
        // never imported or published yet. Caller source cannot alias it.
        let pixels=unsafe{core::slice::from_raw_parts_mut(buffer.address as *mut u32,buffer.bytes/4)};
        for y in 0..h{pixels[y*w..(y+1)*w].copy_from_slice(&source[y*stride..y*stride+w]);}
        let import=self.wire.send_import(&buffer)?;
        self.wire.until(|h,e|h.object==buffer.object&&matches!(e,Event::Result{request} if *request==import))?;
        if let Some(packet)=self.latest_configure(id) {
            self.apply_configure(id,packet)?;
            if self.size(id)?!=(width,height){
                self.retire(buffer,false)?;
                return Ok(PresentOutcome::NeedsResize);
            }
        }
        self.request(id.0,Request::AttachBuffer{buffer:buffer.object,damage:alloc::vec![]})?;
        let mut committed=None;
        for _ in 0..MAX_RETRIES {
            let configure=self.surfaces[self.index(id)?].configure;
            match self.request(id.0,Request::Commit{configure,frame_callback:1}) {
                Ok(serial)=>{committed=Some(serial);break;}
                Err(e) if self.is_bad_serial(id)=>{
                    let packet=self.latest_configure(id).ok_or(e)?;
                    self.apply_configure(id,packet)?;
                    if self.size(id)?!=(width,height){
                        self.retire_pending(id,buffer)?;
                        return Ok(PresentOutcome::Retired);
                    }
                }
                Err(e)=>return Err(e),
            }
        }
        let commit=match committed {
            Some(commit)=>commit,
            None=>{
                self.retire_pending(id,buffer)?;
                return Ok(PresentOutcome::Retired);
            }
        };
        buffer.commit=commit;
        let (_,done)=self.wire.until(|h,e|h.object==id.0&&matches!(e,Event::FrameDone{commit:c,..} if *c==commit))?;
        if !matches!(done,Event::FrameDone{status:0,..}) {return Err(Error(libdunit::EIO));}
        let i=self.index(id)?;
        if let Some(old)=self.surfaces[i].current.replace(buffer){self.retire(old,true)?;}
        Ok(PresentOutcome::Presented)
    }
    pub fn next_event(&mut self,timeout:Duration)->Result<Option<MultiEvent>>{
        self.healthy()?;
        let result=self.next_inner(timeout);
        if result.is_err(){self.wire.failed=true;}
        result
    }
    fn next_inner(&mut self,timeout:Duration)->Result<Option<MultiEvent>>{
        let packet=match self.wire.pending.pop_front(){
            Some(packet)=>Some(packet),
            None=>self.wire.packet(Instant::now()?,timeout,None)?,
        };
        let Some((header,event))=packet else{return Ok(None);};
        if let Event::ScreenInfo(info)=event{
            return if header.object==0{Ok(Some(MultiEvent::Screen(info)))}else{Err(Error(libdunit::EIO))};
        }
        let id=self.surface_id(header.object).ok_or(Error(libdunit::EIO))?;
        if matches!(event,Event::Configure{..}) {
            let packet=self.latest_configure(id).unwrap_or((header,event));
            let (width,height)=self.apply_configure(id,packet)?;
            return Ok(Some(MultiEvent::Resized{surface:id,width,height}));
        }
        if let Event::SurfaceGeometry(info)=event{
            let i=self.index(id)?;
            self.surfaces[i].geometry=Some(info);
        }
        if !matches!(event,Event::SurfaceGeometry(_)|Event::RequestClose|Event::PointerEnter{..}|Event::PointerLeave|Event::PointerMotion{..}|Event::PointerButton{..}|Event::PointerAxis{..}|Event::KeyEnter{..}|Event::KeyLeave|Event::Key{..}|Event::TextInput{..}) {
            return Err(Error(libdunit::EIO));
        }
        Ok(Some(MultiEvent::Surface{surface:id,event}))
    }
    /// Explicit whole-session disconnect. No reconnect is manufactured; the
    /// existing SDK process-owner guard remains consumed.
    pub fn disconnect(mut self)->Result<()>{
        self.healthy()?;
        self.request(0,Request::Disconnect)?;
        self.wire.peer=0;
        Ok(())
    }
}
