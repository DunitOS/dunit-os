//! The synchronous display-master G3 capability bring-up operation.
//! No application GPU contexts, shared DMA or async fences.
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub struct Limits {
    pub max_width: u16,
    pub max_height: u16,
}

pub fn query() -> Result<Limits,isize> {
    let header=[1u8,0,8,0,0,0,0,0];
    let code=crate::syscall3(crate::SYSCALL_DISPLAY_GPU_OP,0,header.as_ptr() as usize,header.len());
    if code<0 { return Err(code); }
    let width=(code>>16) as u16;
    let height=(code>>32) as u16;
    if code&0xffff !=1 || width==0 || height==0 || width>64 || height>64 {
        return Err(crate::EINVAL);
    }
    Ok(Limits{max_width:width,max_height:height})
}

/// Fenced fixed GPU canary; no desktop contents are read or changed.
pub fn canary(width:u32,height:u32,xrgb:u32)->isize {
    let mut raw=[0u8;24];
    raw[..2].copy_from_slice(&1u16.to_le_bytes());
    raw[2..4].copy_from_slice(&24u16.to_le_bytes());
    raw[8..12].copy_from_slice(&width.to_le_bytes());
    raw[12..16].copy_from_slice(&height.to_le_bytes());
    raw[16..20].copy_from_slice(&xrgb.to_le_bytes());
    crate::syscall3(crate::SYSCALL_DISPLAY_GPU_OP,1,raw.as_ptr() as usize,raw.len())
}


/// Separate query; successful canary does not imply a supported glass shader.
pub fn glass_query()->Result<Limits,isize>{
    let header=[1u8,0,8,0,0,0,0,0];
    let code=crate::syscall3(crate::SYSCALL_DISPLAY_GPU_OP,3,header.as_ptr() as usize,8);
    if code<0{return Err(code);}
    let w=(code>>16)as u16;let h=(code>>32)as u16;
    if code&0xffff!=1||w==0||h==0||w>127||h>127{return Err(crate::EINVAL);}
    Ok(Limits{max_width:w,max_height:h})
}
/// Synchronous private fixed shader; pixels only replaced after success.
/// Top-left tightly packed opaque XRGB, dimensions 1..127. This is a bounded
/// whole tile; the shader does not sample the rest of the desktop.
pub fn glass(width:u32,height:u32,radius:u32,blur:u32,refraction:u32,tint:u32,
    pixels:&mut[u32])->isize{
    if width==0||height==0||width>127||height>127||radius>64||
        radius>width.min(height)/2||blur>8||refraction>16||
        pixels.len()!=width as usize*height as usize{return crate::EINVAL;}
    let mut raw=alloc::vec::Vec::new();
    if raw.try_reserve_exact(32+pixels.len()*4).is_err(){return crate::ENOMEM;}
    raw.resize(32+pixels.len()*4,0u8);raw[0]=1;raw[2]=32;
    for (offset,word) in [(8,width),(12,height),(16,radius),(20,blur),(24,refraction),(28,tint)]{
        raw[offset..offset+4].copy_from_slice(&word.to_le_bytes());
    }
    for (b,p) in raw[32..].chunks_exact_mut(4).zip(pixels.iter()){b.copy_from_slice(&p.to_le_bytes());}
    let code=crate::syscall3(crate::SYSCALL_DISPLAY_GPU_OP,2,raw.as_mut_ptr() as usize,raw.len());
    if code!=0{return code;}
    for (p,b) in pixels.iter_mut().zip(raw[32..].chunks_exact(4)){
        *p=u32::from_le_bytes([b[0],b[1],b[2],b[3]]);
    }
    0
}
