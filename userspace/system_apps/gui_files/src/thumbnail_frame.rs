// SPDX-FileCopyrightText: 2006 Zack Rusin
// SPDX-FileCopyrightText: 2006-2008 Fredrik Höglund
// SPDX-FileCopyrightText: 2002-2005 Maxim Shemanarev
// SPDX-License-Identifier: BSD-2-Clause
//
// Rust/no_std adaptation of KDE Dolphin's kpixmapmodifier.cpp (BSD-2-Clause),
// 622e62d43acb6f7c279ab472b3f972ce3af116f0:
// https://github.com/KDE/dolphin/blob/622e62d43acb6f7c279ab472b3f972ce3af116f0/src/kitemviews/private/kpixmapmodifier.cpp
// The original stack blur was invented by Mario Klingemann; KDE's implementation
// builds on Anti-Grain Geometry 2.4. This uses the same sliding weighted alpha
// stack for radius=3 and the original frame margins, with native image storage.
// The complete notices accompany the app in /assets/legal/dolphin-thumbnail-frame.txt.
use alloc::vec::Vec;
const LEFT:usize=3;
const TOP:usize=2;
const RIGHT:usize=3;
const BOTTOM:usize=4;
const R:usize=3;
const DIV:usize=R*2+1;
pub struct Thumbnail {pub width:usize,pub height:usize,pub rgba:Vec<u8>}

// Port of KDE's blurHorizontal/blurVertical, factored into a stride-independent
// line pass. Keep the original radius=3 multiplier and shift (512,13) so the
// weighted alpha sum is rounded down exactly as in the upstream raster routine.
fn blur_line(input:&[u8],output:&mut[u8],start:usize,stride:usize,len:usize){
    if len==0{return;}
    let mut stack=[0u32;DIV];
    let mut sum=0u32;let mut sum_in=0u32;let mut sum_out=0u32;
    let first=input[start] as u32;
    for i in 0..=R{
        stack[i]=first;
        sum+=first*(i as u32+1);sum_out+=first;
    }
    for i in 1..=R{
        let pixel=input[start+i.min(len-1)*stride] as u32;
        stack[i+R]=pixel;sum+=pixel*(R as u32+1-i as u32);sum_in+=pixel;
    }
    let mut stack_index=R;
    for x in 0..len{
        output[start+x*stride]=((sum*512)>>13).min(255) as u8;
        sum-=sum_out;
        let stack_start=(stack_index+DIV-R)%DIV;
        sum_out-=stack[stack_start];
        let pixel=input[start+(x+R+1).min(len-1)*stride] as u32;
        stack[stack_start]=pixel;sum_in+=pixel;sum+=sum_in;
        stack_index=(stack_index+1)%DIV;
        sum_out+=stack[stack_index];sum_in-=stack[stack_index];
    }
}
fn shadow(alpha:&[u8],w:usize,h:usize)->Vec<u8>{
    let mut horizontal=alloc::vec![0;alpha.len()];
    let mut out=alloc::vec![0;alpha.len()];
    for y in 0..h {blur_line(alpha,&mut horizontal,y*w,1,w);}
    for x in 0..w {blur_line(&horizontal,&mut out,x,w,h);}
    out
}
pub fn framed(image:&dunit_image::Image,max_w:usize,max_h:usize)->Option<Thumbnail>{
    // KDE's sizeInsideFrame margins; avoid underflow and bound the output.
    let max_w=max_w.min(768).checked_sub(LEFT+RIGHT)?;
    let max_h=max_h.min(512).checked_sub(TOP+BOTTOM)?;
    if max_w==0||max_h==0||image.width==0||image.height==0||image.width.checked_mul(image.height)?!=image.pixels.len(){return None;}
    let (w,h) = if image.width<=max_w && image.height<=max_h {(image.width,image.height)}
        else if max_w.checked_mul(image.height)? <= max_h.checked_mul(image.width)? {
            (max_w,(image.height.checked_mul(max_w)?/image.width).max(1))
        }else{((image.width.checked_mul(max_h)?/image.height).max(1),max_h)};
    let fw=w+LEFT+RIGHT;let fh=h+TOP+BOTTOM;
    let mut alpha=alloc::vec![0u8;fw*fh];
    for y in TOP..TOP+h{alpha[y*fw+LEFT..y*fw+LEFT+w].fill(210);}
    let blurred=shadow(&alpha,fw,fh);
    let mut rgba=alloc::vec![0u8;fw*fh*4];
    for (i,&a) in blurred.iter().enumerate(){rgba[i*4+3]=a;}
    // Fit to physical pixels while retaining source alpha; nearest sampling
    // preserves small pixel-art details. Source is a checked native decoder.
    for y in 0..h {
        for x in 0..w {
            let p=image.pixels[(y*image.height/h)*image.width+x*image.width/w];
            let dst=((y+TOP)*fw+x+LEFT)*4;
            rgba[dst..dst+4].copy_from_slice(&[(p>>16)as u8,(p>>8)as u8,p as u8,(p>>24)as u8]);
        }
    }
    Some(Thumbnail{width:fw,height:fh,rgba})
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test] fn constant_alpha_and_tiny_bounds(){
        let a=alloc::vec![128;5];let mut b=alloc::vec![0;5];blur_line(&a,&mut b,0,1,5);
        assert_eq!(a,b);
        let image=dunit_image::Image{width:1,height:1,pixels:alloc::vec![0xff426984]};
        assert!(framed(&image,6,6).is_none());
        let t=framed(&image,100,100).unwrap();
        assert_eq!((t.width,t.height),(7,7));
        assert_eq!(&t.rgba[(TOP*t.width+LEFT)*4..(TOP*t.width+LEFT)*4+4],&[0x42,0x69,0x84,255]);
    }
    #[test] fn blur_matches_independent_weighted_alpha_oracle(){
        let a=[0u8,100,255,190,20,11,45,230,0];
        let mut b=[0u8;9];blur_line(&a,&mut b,0,1,a.len());
        for (i,value) in b.iter().enumerate(){
            let expected=(-3i32..=3).map(|d|a[(i as i32+d).clamp(0,8)as usize]as u32*(4-d.unsigned_abs())).sum::<u32>()/16;
            assert_eq!(u32::from(*value),expected);
        }
    }
    #[test] fn aspect_fit_and_no_upscale(){
        let image=dunit_image::Image{width:120,height:60,pixels:alloc::vec![0xffeeeeee;7200]};
        let thumb=framed(&image,66,100).unwrap();
        assert_eq!((thumb.width,thumb.height),(66,36));
        let thumb=framed(&image,400,400).unwrap();assert_eq!((thumb.width,thumb.height),(126,66));
    }
}
