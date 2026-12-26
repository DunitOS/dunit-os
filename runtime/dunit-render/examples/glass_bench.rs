//! Reproducible CPU workload for the shared native material, not guest FPS.
use dunit_render::liquid_glass::{Material,refract,glint};
use dunit_style::shell::{GlassMaterial,GlassPreset};
use std::time::Instant;
fn main(){
    let (w,h)=(1920usize,1080usize);
    let source=(0..w*h).map(|i|{
        let x=i%w;let y=i/w;0xff000000|(((x*13+y*7)%256)as u32)<<16|(((x*3+y*17)%256)as u32)<<8|((x*5+y*11)%256)as u32
    }).collect::<Vec<_>>();
    let cards=[(28,44,220,210),(264,44,466,210),(28,270,364,264),(28,550,364,218),(28,784,174,174),(218,784,174,174),(732,483,456,62)];
    let mut dst=source.clone();let mut a=Vec::new();let mut b=Vec::new();
    let mut times=Vec::new();let mut checksum=0u64;
    for run in 0..9{
        let start=Instant::now();
        for _ in 0..20{
            dst.copy_from_slice(&source);
            for (i,&r) in cards.iter().enumerate(){
                let preset=if i==4||i==6{GlassPreset::Clear}else{GlassPreset::Regular};
                let g=GlassMaterial::preset(preset);let m=Material::from_style(g);
                assert!(refract(&mut dst,w,h,r,27,m,g.blur_radius(0),2,&mut a,&mut b));
                glint(&mut dst,w,h,r,27,m);
            }
            std::hint::black_box(&dst);
        }
        let us=start.elapsed().as_micros()/20;
        checksum=dst.iter().fold(0u64,|acc,&p|acc.rotate_left(7)^u64::from(p));
        if run>1 {times.push(us);}
    }
    times.sort_unstable();
    println!("scene=1920x1080 widgets=7 rounds=7 iterations=20 median_us={} min_us={} max_us={} checksum={:016x}",times[3],times[0],times[6],checksum);
}
