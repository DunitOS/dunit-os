//! Shared CPU glass optics for the desktop compositor and native SDK.
//! The authored lens is a rounded bevel; Snell transmission through a
//! glass-air interface, Schlick Fresnel, bounded chromatic dispersion and
//! reflected surrounding light approximate the optical material without
//! pretending to be Apple's private renderer. All backdrop reads are from
//! an immutable padded snapshot.
use alloc::vec::Vec;
use crate::{raster::{rr_cov,RR_ALL,RR_TOP},blur::{box_h,box_v},Surface};
use dunit_style::{Color, shell::{GlassMaterial,GlassPreset}};
use dunit_ui::Rect as UiRect;
fn coverage(bg:u32,fg:u32,c:u32)->u32{
    if c==0{return bg;}if c>=255{return fg;}
    let back=(bg>>24)*(255-c);let front=(fg>>24)*c;let weight=back+front;
    if weight==0{return 0;}
    let ch=|s:u32|(((bg>>s)&255)*back+((fg>>s)&255)*front+weight/2)/weight;
    (((weight+127)/255)<<24)|(ch(16)<<16)|(ch(8)<<8)|ch(0)
}

type Rect=(i32,i32,i32,i32);
const Q:i32=256;
const MAX_SAMPLE_PIXELS:usize=4*1024*1024;

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct Material { pub strength:i32, pub width:i32, pub highlight:i32, pub preset:GlassPreset }
impl Material {
    pub fn new(strength:i32,width:i32,highlight:i32)->Self {
        Self{strength:strength.clamp(0,24),width:width.clamp(1,36),highlight:highlight.clamp(0,255),preset:GlassPreset::Manual}
    }
    pub fn from_style(glass:GlassMaterial)->Self {
        Self{preset:glass.preset,..Self::new(glass.refraction,glass.edge_width,glass.highlight)}
    }
    fn physical(self)->bool{matches!(self.preset,GlassPreset::Regular|GlassPreset::Clear)}
}

#[derive(Clone,Copy,Default)]
struct Ray{red:i32,green:i32,blue:i32,fresnel:i32}
/// Fixed-point rounded-bevel ray model. sin(theta_i) decreases from grazing
/// incidence at the rim to zero in the plane. Snell gives transmitted angle;
/// the ray's horizontal travel is thickness*tan(theta_i-theta_t).
const fn clamp(n:i32,lo:i32,hi:i32)->i32{if n<lo{lo}else if n>hi{hi}else{n}}
const fn bend(t:i32,cos:i32,ior:i32,strength:i32)->i32{
    let sin_t=t*Q/ior;
    let cos_t=(clamp(Q*Q-sin_t*sin_t,0,Q*Q) as u32).isqrt() as i32;
    let sin_delta=clamp(t*cos_t-cos*sin_t,0,Q*Q);
    let cos_delta=clamp(cos*cos_t+t*sin_t,1,2*Q*Q);
    // Calibrate displacement to the grazing angle; no sample exceeds the margin.
    let grazing_cos=(clamp(Q*Q-(Q*Q/ior)*(Q*Q/ior),0,Q*Q) as u32).isqrt() as i32;
    let grazing_sin=clamp(Q*Q/ior,1,Q);
    clamp((strength as i64*Q as i64*sin_delta as i64*grazing_sin as i64/
        (cos_delta as i64*clamp(grazing_cos,1,Q) as i64)) as i32,0,strength*Q)
}
const fn ray(t:i32,strength:i32)->Ray{
    let t=clamp(t,0,Q);
    let cos=((Q*Q-t*t) as u32).isqrt() as i32;
    let f0=10;
    let u=Q-cos;
    let mut pow5=u;let mut i=0;
    while i<4{pow5=pow5*u/Q;i+=1;}
    Ray{red:bend(t,cos,376,strength),green:bend(t,cos,381,strength),
        blue:bend(t,cos,387,strength),fresnel:f0+(Q-f0)*pow5/Q}
}
// All supported material strengths are immutable; the compositor and SDK
// reuse the same exact fixed-point optical coefficients without allocations.
static RAYS:[[Ray;257];25]={
    let mut a=[[Ray{red:0,green:0,blue:0,fresnel:0};257];25];
    let mut strength=0;
    while strength<25{
        let mut t=0;
        while t<257{a[strength][t]=ray(t as i32,strength as i32);t+=1;}
        strength+=1;
    }
    a
};
fn edge_rays(strength:i32)->Option<&'static [Ray;257]>{
    Some(&RAYS[strength.clamp(0,24) as usize])
}
fn mix_rgb(a:u32,b:u32,weight:i32)->u32{
    let w=weight.clamp(0,Q) as u32;
    let ch=|s:u32|(((a>>s)&255)*(256-w)+((b>>s)&255)*w+128)>>8;
    0xff000000|(ch(16)<<16)|(ch(8)<<8)|ch(0)
}
fn physical_color(src:&[u32],w:usize,h:usize,x:i32,y:i32,nx:i32,ny:i32,ray:Ray)->u32{
    let get=|d:i32|sample(src,w,h,x+d*nx/Q,y+d*ny/Q);
    let channel=|d:i32,shift:u32|sample_channel(src,w,h,x+d*nx/Q,y+d*ny/Q,shift);
    let transmitted=0xff000000|(channel(ray.red,16)<<16)|(channel(ray.green,8)<<8)|channel(ray.blue,0);
    // Reflected surrounding backdrop sampled toward the interior along
    // the opposite bevel direction. This is a bounded screen-space
    // environment approximation, not an imaginary rendered room.
    let reflected=get(-ray.green/2);
    mix_rgb(transmitted,reflected,ray.fresnel/3)
}

/// Signed distance to the edge, with radial normals in rounded corners.
fn normal(px:i32,py:i32,r:Rect,radius:i32,open_bottom:bool)->(i32,i32,i32) {
    let (x,y,w,h)=r;
    let u=(px-x)*Q+Q/2; let v=(py-y)*Q+Q/2;
    let (dx,sx)=if u <= w*Q-u {(u,-1)} else {(w*Q-u,1)};
    let (dy,sy)=if open_bottom || v <= h*Q-v {(v,-1)} else {(h*Q-v,1)};
    let rr=radius*Q;
    if dx<rr && dy<rr {
        let a=rr-dx; let b=rr-dy;
        let l=((a as u64)*(a as u64)+(b as u64)*(b as u64)).isqrt().max(1) as i32;
        let nx=(i64::from(a)*i64::from(Q)/i64::from(l)) as i32;
        let ny=(i64::from(b)*i64::from(Q)/i64::from(l)) as i32;
        ((rr-l).max(0), sx*nx, sy*ny)
    } else if dx<dy {(dx.max(0),sx*Q,0)}
    else {(dy.max(0),0,sy*Q)}
}
fn offset(depth:i32,nx:i32,ny:i32,width:i32,strength:i32)->(i32,i32) {
    let width=width*Q;
    if depth>=width || strength==0 {return (0,0);}
    let t=((width-depth)*Q/width).clamp(0,Q);
    let bend=strength*t*t/Q;
    (bend*nx/Q,bend*ny/Q)
}
fn sample(src:&[u32],w:usize,h:usize,x:i32,y:i32)->u32 {
    let x=x.clamp(0,(w as i32-1)*Q);
    let y=y.clamp(0,(h as i32-1)*Q);
    let (i,j)=((x/Q) as usize,(y/Q) as usize);
    let (fx,fy)=((x%Q) as u32,(y%Q) as u32);
    let i2=(i+1).min(w-1);let j2=(j+1).min(h-1);
    let p=[src[j*w+i],src[j*w+i2],src[j2*w+i],src[j2*w+i2]];
    let q=Q as u32;
    let f=[(q-fx)*(q-fy),fx*(q-fy),(q-fx)*fy,fx*fy];
    let ch=|s:u32| (p.iter().zip(f).map(|(p,a)|((p>>s)&255)*a).sum::<u32>()+32768)>>16;
    0xff000000|(ch(16)<<16)|(ch(8)<<8)|ch(0)
}
fn sample_channel(src:&[u32],w:usize,h:usize,x:i32,y:i32,shift:u32)->u32{
    let x=x.clamp(0,(w as i32-1)*Q);
    let y=y.clamp(0,(h as i32-1)*Q);
    let(i,j)=((x/Q) as usize,(y/Q) as usize);
    let(fx,fy)=((x%Q) as u32,(y%Q) as u32);
    let(i2,j2)=((i+1).min(w-1),(j+1).min(h-1));
    let c=|i:usize,j:usize|(src[j*w+i]>>shift)&255;
    let q=Q as u32;
    (c(i,j)*(q-fx)*(q-fy)+c(i2,j)*fx*(q-fy)+c(i,j2)*(q-fx)*fy+c(i2,j2)*fx*fy+32768)>>16
}
fn clipped(r:Rect,bw:usize,bh:usize)->Option<Rect> {
    let (x,y,w,h)=r;
    if w<=0||h<=0||bw==0||bh==0||bw>i32::MAX as usize||bh>i32::MAX as usize{return None;}
    if w>16384||h>16384||x.unsigned_abs()>32768||y.unsigned_abs()>32768{return None;}
    let x0=x.max(0);let y0=y.max(0);
    let x1=(x+w).min(bw as i32);let y1=(y+h).min(bh as i32);
    (x1>x0&&y1>y0).then_some((x0,y0,(x1-x0).max(0),(y1-y0).max(0)))
}
fn ensure(s:&mut Vec<u32>,n:usize)->bool {
    if n>s.len() {
        if s.try_reserve(n-s.len()).is_err(){return false;}
        s.resize(n,0);
    }
    true
}
/// Snapshot includes displacement and blur-kernel margins. Two reusable Vecs
/// capped to 32MiB total for this effect; callers fall back to classic blur.
/// Central rectangular spans use memcpy, only edge pixels need normal math.
pub fn refract(
    buf:&mut[u32],bw:usize,bh:usize,r:Rect,radius:i32,glass:Material,
    blur:i32,passes:i32,a:&mut Vec<u32>,b:&mut Vec<u32>,
)->bool {
    refract_region(buf,bw,bh,bw,(0,0,bw,bh),r,radius,glass,blur,passes,a,b,false,false)
}
/// A glass header joins the body along a straight lower edge. Only top
/// corners are rounded and the seam is not an optical bevel.
pub fn refract_open_bottom(
    buf:&mut[u32],bw:usize,bh:usize,r:Rect,radius:i32,glass:Material,
    blur:i32,passes:i32,a:&mut Vec<u32>,b:&mut Vec<u32>,
)->bool {
    refract_region(buf,bw,bh,bw,(0,0,bw,bh),r,radius,glass,blur,passes,a,b,false,true)
}
fn refract_region(buf:&mut[u32],bw:usize,bh:usize,stride:usize,clip:(usize,usize,usize,usize),r:Rect,radius:i32,glass:Material,
    blur:i32,passes:i32,a:&mut Vec<u32>,b:&mut Vec<u32>,preserve_alpha:bool,open_bottom:bool)->bool{
    if glass.strength==0 && (!glass.physical() || blur<=0 || passes<=0) {return false;}
    if stride<bw||stride.checked_mul(bh).is_none_or(|n|n>buf.len()){return false;}
    let Some((x0,y0,w,h))=clipped(r,bw,bh) else {return false;};
    let x1=(x0+w).min(clip.2 as i32);let y1=(y0+h).min(clip.3 as i32);
    let x0=x0.max(clip.0 as i32);let y0=y0.max(clip.1 as i32);
    let (w,h)=(x1-x0,y1-y0);if w<=0||h<=0{return false;}
    let rays=if glass.physical(){edge_rays(glass.strength)}else{None};
    let radius=radius.clamp(0,r.2.min(r.3)/2);
    let blur=blur.clamp(0,32);let passes=passes.clamp(0,4);
    let mut pad=glass.strength+blur*passes+1;
    let sx=(x0-pad).max(0);
    let ww=((x0+w+pad).min(bw as i32)-sx) as usize;
    let full_h=((y0+h+pad).min(bh as i32)-(y0-pad).max(0)) as usize;
    let max_rows=MAX_SAMPLE_PIXELS/ww;
    // Keep an untouched source halo for the next band; it must not read
    // already composited pixels. Up to 4K wide, even maximum optics fits.
    // On extreme-width images limit only the blur reach, not refraction.
    let mut blur=blur;
    if full_h>max_rows && 3*pad as usize+1>max_rows {
        let fit=max_rows.saturating_sub(1)/3;
        if fit<=glass.strength as usize+1 {return false;}
        if passes>0 {blur=blur.min((fit as i32-glass.strength-1)/passes);}
        pad=glass.strength+blur*passes+1;
    }
    let striped=full_h>max_rows;
    let halo=if striped {pad as usize}else{0};
    let band=if striped {max_rows-3*halo}else{h as usize};
    let scratch_rows=if striped {band+2*halo}else{full_h};
    let scratch=ww*scratch_rows;
    if !ensure(a,scratch)||!ensure(b,scratch+ww*halo){return false;}
    let (b,carry)=b.split_at_mut(scratch);
    let mut row=y0;
    while row<y0+h {
      let end=(row+band as i32).min(y0+h);
      let sy=(row-pad).max(0);
      let hh=((end+pad).min(bh as i32)-sy) as usize;
      let n=ww*hh;
      // Previous band saved original rows [sy,row) in carry before blur.
      let saved=if row>y0 {(row-sy) as usize}else{0};
      a[..saved*ww].copy_from_slice(&carry[..saved*ww]);
      for yy in saved..hh {
        let s=(sy as usize+yy)*stride+sx as usize;
        a[yy*ww..(yy+1)*ww].copy_from_slice(&buf[s..s+ww]);
      }
      if end<y0+h {
        let lo=(end-pad).max(0);
        let len=(end-lo) as usize*ww;
        let off=(lo-sy) as usize*ww;
        carry[..len].copy_from_slice(&a[off..off+len]);
      }
    if blur>0 {
        for _ in 0..passes {
            box_h(&a[..n],&mut b[..n],ww,hh,blur as usize);
            box_v(&b[..n],&mut a[..n],ww,hh,blur as usize);
        }
    }
    let ring=radius+glass.width;
    for py in row..end {
        let mid_y=py>=r.1+ring && (open_bottom || py<r.1+r.3-ring);
        let left=(r.0+ring).clamp(x0,x0+w);
        let right=(r.0+r.2-ring).clamp(left,x0+w);
        let di=py as usize*stride;
        let si=(py-sy) as usize*ww;
        if mid_y && right>left {
            let sl=(left-sx) as usize;
            let target=&mut buf[di+left as usize..di+right as usize];
            let source=&a[si+sl..si+sl+(right-left)as usize];
            if preserve_alpha {for (dst,&src) in target.iter_mut().zip(source){*dst=(*dst&0xff000000)|(src&0xffffff);}}
            else{target.copy_from_slice(source);}
        }
        let (l,rgt)=if mid_y {(left,right)}else{(x0+w,x0+w)};
        for px in (x0..l).chain(rgt..x0+w) {
            let cov=rr_cov(px,py,r.0,r.1,r.2,r.3,radius,if open_bottom{RR_TOP}else{RR_ALL});
            if cov==0{continue;}
            let (depth,nx,ny)=normal(px,py,r,radius,open_bottom);
            let color=if let Some(rays)=&rays {
                let t=((glass.width*Q-depth)*Q/(glass.width*Q)).clamp(0,Q);
                if t==0{a[si+(px-sx) as usize]}else{
                    physical_color(&a[..n],ww,hh,(px-sx)*Q,(py-sy)*Q,nx,ny,rays[t as usize])
                }
            }else{
                let (ox,oy)=offset(depth,nx,ny,glass.width,glass.strength);
                if ox==0&&oy==0 {a[si+(px-sx) as usize]}
                else {sample(&a[..n],ww,hh,(px-sx)*Q+ox,(py-sy)*Q+oy)}
            };
            let i=di+px as usize;
            let color=if preserve_alpha{(buf[i]&0xff000000)|(color&0xffffff)}else{color};
            buf[i]=coverage(buf[i],color,cov);
        }
    }
      row=end;
    }
    true
}
/// Render directional Fresnel-like rim after tint, before content; top/left
/// catch the light; lower/right has a darker inner contour and weaker glint.
pub fn glint(buf:&mut[u32],bw:usize,bh:usize,r:Rect,radius:i32,glass:Material) {
    glint_region(buf,bw,bh,bw,(0,0,bw,bh),r,radius,glass,None,false)
}
/// Draw the top and side optical rim, but no lower rim at a joined header.
pub fn glint_open_bottom(buf:&mut[u32],bw:usize,bh:usize,r:Rect,radius:i32,glass:Material) {
    glint_region(buf,bw,bh,bw,(0,0,bw,bh),r,radius,glass,None,true)
}
fn glint_region(buf:&mut[u32],bw:usize,bh:usize,stride:usize,clip:(usize,usize,usize,usize),r:Rect,radius:i32,glass:Material,pointer:Option<(i32,i32)>,open_bottom:bool){
    if glass.highlight==0||stride<bw||stride.checked_mul(bh).is_none_or(|n|n>buf.len()){return;}
    let Some((x,y,w,h))=clipped(r,bw,bh) else{return;};
    let x1=(x+w).min(clip.2 as i32);let y1=(y+h).min(clip.3 as i32);
    let x=x.max(clip.0 as i32);let y=y.max(clip.1 as i32);
    let(w,h)=(x1-x,y1-y);if w<=0||h<=0{return;}
    let rays=if glass.physical(){edge_rays(glass.strength)}else{None};
    let radius=radius.clamp(0,r.2.min(r.3)/2);
    let width=(glass.width/3).clamp(2,7);
    let reach=radius+width;
    for py in y..y+h {
        let center=py>=r.1+reach&&(open_bottom||py<r.1+r.3-reach);
        let l=if center {(r.0+reach).clamp(x,x+w)}else{x+w};
        let rr=if center {(r.0+r.2-reach).clamp(l,x+w)}else{x+w};
        for px in (x..l).chain(rr..x+w) {
            let cov=rr_cov(px,py,r.0,r.1,r.2,r.3,radius,if open_bottom{RR_TOP}else{RR_ALL});
            if cov==0{continue;}
            let (depth,nx,ny)=normal(px,py,r,radius,open_bottom);
            if depth>=width*Q{continue;}
            let t=((width*Q-depth)/width).clamp(0,Q);
            let light=(-(nx+ny)/2).clamp(-Q,Q);
            let power=if light>=0 {64+(light*3/4)}else{32+(-light/3)};
            let line=if depth<Q{Q-depth}else{0};
            let i=py as usize*stride+px as usize;
            let (amount,col)=if let Some(rays)=&rays{
                let bevel=((glass.width*Q-depth)*Q/(glass.width*Q)).clamp(0,Q);
                let f=rays[bevel as usize].fresnel;
                let highlight=(t*t/Q)*f/Q;
                let directional=(110+light/3).clamp(22,195);
                let pointer_glow=pointer.map_or(0,|(x,y)|{
                    let dx=(i64::from(px)-i64::from(x)).clamp(-160,160);let dy=(i64::from(py)-i64::from(y)).clamp(-160,160);
                    (160-(dx*dx+dy*dy).min(25600) as i32/160).max(0)
                });
                let amount=((highlight*directional/Q+line/8+pointer_glow*t/Q)*glass.highlight/Q).clamp(0,255);
                let tint=if light< -96 && depth>Q {0xff283344}else{mix_rgb(buf[i],0xfff4f8ff,210)};
                (amount,tint)
            }else{
                (((t*t*power/Q/Q+line/4)*glass.highlight/256).clamp(0,255),
                    if light<0 && depth>Q/2 {0xff121924}else{0xfff8fbff})
            };
            let alpha=cov*amount as u32/255;
            buf[i]=coverage(buf[i],col,alpha);
        }
    }
}

/// Recompute the same optical highlight with an optional real pointer
/// position; only the narrow rim is affected.
pub fn glint_interactive(buf:&mut[u32],bw:usize,bh:usize,r:Rect,radius:i32,glass:Material,pointer:Option<(i32,i32)>){
    glint_region(buf,bw,bh,bw,(0,0,bw,bh),r,radius,glass,pointer,false)
}
/// Read a bounded set of samples from the live backdrop for adaptive default
/// tint. For light ink, darken bright scenes more; for dark ink, lighten dark
/// scenes. Explicit author backgrounds may instead be used as tinted glass.
pub fn adaptive_tint(buf:&[u32],bw:usize,bh:usize,stride:usize,r:Rect,glass:GlassMaterial,ink:u32)->u32{
    if !glass.physical(){return 0;}
    if stride<bw||stride.checked_mul(bh).is_none_or(|n|n>buf.len()){return 0;}
    let Some((x,y,w,h))=clipped(r,bw,bh)else{return 0;};
    let luma=|p:u32|((p>>16&255)*54+(p>>8&255)*183+(p&255)*19)/256;
    let mut total=0;let mut count=0;
    for yy in [h/4,h/2,h*3/4]{for xx in [w/4,w/2,w*3/4]{
        total+=luma(buf[(y+yy)as usize*stride+(x+xx)as usize]);count+=1;
    }}
    let ambient=total/count;let light_ink=luma(ink)>=128;
    let contrast=if light_ink{ambient}else{255-ambient};
    let alpha=match glass.preset{GlassPreset::Regular=>42+contrast*95/255,GlassPreset::Clear=>10+contrast*38/255,_=>0};
    (alpha<<24)|if light_ink{0x101727}else{0xffffff}
}
/// Conservative sample halo used by retained damage planning.
pub fn support(glass:GlassMaterial,blur:i32,passes:i32)->usize{
    if !glass.physical(){return 0;}
    glass.refraction.clamp(0,24) as usize+blur.clamp(0,32) as usize*passes.clamp(0,4) as usize+1
}
impl Surface<'_>{
    /// Convenience SDK painter for the regular/clear preset and default
    /// adaptive material, retaining the developer's foreground ink.
    pub fn glass_effect(&mut self,rect:UiRect,preset:GlassPreset,ink:Color){
        let glass=GlassMaterial::preset(preset);
        self.liquid_glass(rect,glass.radius(0) as f32,glass,glass.blur_radius(0),ink,None);
    }
    /// Local SDK backdrop: only previously painted pixels of this same
    /// surface. No reads from other windows or the compositor framebuffer.
    pub fn liquid_glass(&mut self,rect:UiRect,radius:f32,glass:GlassMaterial,blur:i32,ink:Color,tint:Option<Color>){
        if !glass.physical(){return;}
        let geometry=crate::effects::integer(rect);
        let radius=((radius.max(0.)+0.5)as i32).clamp(0,geometry.2.min(geometry.3).max(0)/2);
        let clip=self.clip_bounds();
        let ink=crate::pack_argb(ink);
        let mut a=Vec::new();let mut b=Vec::new();
        let material=Material::from_style(glass);
        refract_region(self.pixels,self.width,self.height,self.stride,clip,geometry,radius,material,blur,2,&mut a,&mut b,true,false);
        let tint=glass.tint_argb(tint.map(crate::pack_argb).unwrap_or_else(||adaptive_tint(self.pixels,self.width,self.height,self.stride,geometry,glass,ink)));
        let color=Color::rgba((tint>>16)as u8,(tint>>8)as u8,tint as u8,(tint>>24)as u8);
        let Some((x,y,w,h))=clipped(geometry,self.width,self.height)else{return;};
        for py in (y.max(clip.1 as i32))..(y+h).min(clip.3 as i32){
            for px in (x.max(clip.0 as i32))..(x+w).min(clip.2 as i32){
                let cov=rr_cov(px,py,geometry.0,geometry.1,geometry.2,geometry.3,radius,RR_ALL);
                if cov>0 {self.blend(px as usize,py as usize,color,cov as u8);}
            }
        }
        glint_region(self.pixels,self.width,self.height,self.stride,clip,geometry,radius,material,None,false);
    }
}
