#![feature(restricted_std)] // experimental Dunit target, never remove the std gate
use std::{cell::Cell,sync::{Arc,Condvar,Mutex,Once,RwLock,TryLockError,atomic::{AtomicBool,AtomicUsize,Ordering}},thread,time::{Duration,Instant}};
static DTORS:AtomicUsize=AtomicUsize::new(0);
struct Counter(Cell<usize>);
impl Drop for Counter{
    fn drop(&mut self){assert_ne!(self.0.get(),0);let _=thread::current().id();DTORS.fetch_add(1,Ordering::Release);}
}
thread_local! {static TLS:Counter=const{Counter(Cell::new(0))};}
fn main(){
    let state=Arc::new((Mutex::new((0usize,false,0usize)),Condvar::new()));
    let once=Arc::new(Once::new());let calls=Arc::new(AtomicUsize::new(0));let rw=Arc::new(RwLock::new(0usize));
    let mut handles=Vec::new();
    for i in 1..=3{
        let (state,once,calls,rw)=(state.clone(),once.clone(),calls.clone(),rw.clone());
        let build=thread::Builder::new().name(format!("dunit-{i}"));
        let build=if i<3 {build.stack_size(512*1024)} else {build};
        handles.push(build.spawn(move||{
            TLS.with(|x|{assert_eq!(x.0.get(),0);x.0.set(i)});
            once.call_once(||{calls.fetch_add(1,Ordering::SeqCst);});
            let (m,c)=&*state;let mut s=m.lock().unwrap();s.0+=1;c.notify_all();
            while !s.1{s=c.wait(s).unwrap();}s.2+=1;drop(s);
            {let mut w=rw.write().unwrap();*w+=i;assert!(matches!(rw.try_read(),Err(TryLockError::WouldBlock)));}
            assert!(thread::current().name().is_some());i
        }).unwrap());
    }
    {let (m,c)=&*state;let s=m.lock().unwrap();let (mut s,wait)=c.wait_timeout_while(s,Duration::from_secs(10),|s|s.0!=3).unwrap();assert!(!wait.timed_out()&&s.0==3);s.1=true;c.notify_all();}
    let mut result=0;for h in handles{result+=h.join().unwrap();}
    assert_eq!(result,6);assert_eq!(state.0.lock().unwrap().2,3);assert_eq!(calls.load(Ordering::SeqCst),1);assert_eq!(*rw.read().unwrap(),6);assert_eq!(DTORS.load(Ordering::Acquire),3);
    // Real Parker path: fast already-notified, then another native thread.
    thread::current().unpark();thread::park();
    let started=Arc::new(AtomicBool::new(false));let go=Arc::new(AtomicBool::new(false));
    let h={let started=started.clone();let go=go.clone();thread::spawn(move||{started.store(true,Ordering::Release);while !go.load(Ordering::Acquire){thread::park();}})};
    let start=Instant::now();while !started.load(Ordering::Acquire){assert!(start.elapsed()<Duration::from_secs(10));thread::yield_now();}
    go.store(true,Ordering::Release);h.thread().unpark();h.join().unwrap();
    let t=Instant::now();let timeout=Duration::from_millis(25);while t.elapsed()<timeout{thread::park_timeout(timeout.saturating_sub(t.elapsed()));}
    assert!(t.elapsed()<Duration::from_secs(10));
    // One live handle drop, with observable native completion and TLS destructor.
    let permit=Arc::new(AtomicBool::new(false));let detached=Arc::new(AtomicBool::new(false));
    let h={let permit=permit.clone();let detached=detached.clone();thread::spawn(move||{TLS.with(|x|x.0.set(4));while !permit.load(Ordering::Acquire){thread::yield_now();}detached.store(true,Ordering::Release);})};
    drop(h);permit.store(true,Ordering::Release);
    let t=Instant::now();while !detached.load(Ordering::Acquire)||DTORS.load(Ordering::Acquire)!=4{assert!(t.elapsed()<Duration::from_secs(10));thread::sleep(Duration::from_millis(1));}
    println!("DUNIT_PUBLIC_RUST_THREADS_PASS join=3 tls=4 once=1 rwlock=6 parker=ok detach=observed");
    std::process::exit(46);
}
