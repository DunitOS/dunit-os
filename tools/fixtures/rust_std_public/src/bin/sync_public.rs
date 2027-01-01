#![feature(restricted_std)] // experimental Dunit target, never remove the std gate
use std::sync::{Condvar,Mutex,Once,RwLock,TryLockError};
use std::time::{Duration,Instant};
fn main(){
    {
        let m=Mutex::new(9u32);
        let g=m.lock().unwrap();
        assert!(matches!(m.try_lock(),Err(TryLockError::WouldBlock)));
        let c=Condvar::new();
        let d=Duration::from_millis(25);let t=Instant::now();
        let (g,r)=c.wait_timeout_while(g,d,|_|true).unwrap();
        assert!(r.timed_out()&&t.elapsed()>=d&&t.elapsed()<Duration::from_secs(10)&&*g==9);
        drop(g);assert!(m.try_lock().is_ok());
        let once=Once::new();let mut count=0;once.call_once(||count+=1);once.call_once(||count+=100);assert_eq!(count,1);
        let rw=RwLock::new(3);{let mut w=rw.write().unwrap();*w+=4;assert!(matches!(rw.try_read(),Err(TryLockError::WouldBlock)));}assert_eq!(*rw.read().unwrap(),7);
    }
    println!("DUNIT_PUBLIC_RUST_SYNC_PASS mutex=ok monotonic-timeout=ok once=1 rwlock=7");
    std::process::exit(45);
}
