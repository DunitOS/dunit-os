/* Ordinary native C++ local-static constructor contention. No intentional
 * recursive entry, no raw ABI calls to guard functions, no unrelated process. */
#ifndef _GNU_SOURCE
#define _GNU_SOURCE 1
#endif
#include <dunit/syscall.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>
#include <time.h>
#include <errno.h>

namespace {
constexpr uint32_t known=0x5971e3ac;
void require(bool ok,const char* why){
    if(!ok){char msg[160];int n=snprintf(msg,sizeof msg,"[QT-GUARD] FAIL %s\n",why);if(n>0&&n<(int)sizeof msg)(void)write(STDERR_FILENO,msg,(size_t)n);_Exit(1);}
}
pid_t exact_tid(){
    const pid_t id=gettid();
    require(id>0&&syscall(SYS_GET_TID,0L,0L,0L,0L,0L,0L)==id,"native TCB and kernel thread IDs differ");
    return id;
}
struct Trial {
    pthread_mutex_t gate;
    pthread_cond_t cv;
    bool constructor_pending;
    bool competitor_attempted;
    bool release;
    unsigned init_count;
    unsigned done;
    pid_t owner_tid, competitor_tid;
    uint32_t owner_payload, competitor_payload;
};
Trial t{};
void lock(){require(!pthread_mutex_lock(&t.gate),"mutex lock");}
void unlock(){require(!pthread_mutex_unlock(&t.gate),"mutex unlock");}
void wait(){require(!pthread_cond_wait(&t.cv,&t.gate),"condition wait");}
void signal(){require(!pthread_cond_broadcast(&t.cv),"condition signal");}
struct SharedValue {
    uint32_t value;
    SharedValue(){
        const pid_t id=exact_tid();
        lock();
        ++t.init_count;
        require(t.init_count==1&&!t.constructor_pending,"exactly one constructor");
        t.owner_tid=id;t.constructor_pending=true;signal();
        while(!t.release)wait();
        unlock();
        // Intentional write outside the gate: the language-level guard, not
        // the test mutex, must publish the fully constructed value.
        value=known;
    }
};
[[gnu::noinline]] const SharedValue& get_shared(){
    static const SharedValue value;
    return value;
}
void* owner(void*){
    const auto &p=get_shared();
    const uint32_t got=p.value;
    lock();t.owner_payload=got;++t.done;signal();unlock();
    return nullptr;
}
void* contender(void*){
    const pid_t id=exact_tid();
    lock();while(!t.constructor_pending)wait();
    t.competitor_tid=id;t.competitor_attempted=true;signal();unlock();
    // Real compiler-generated C++ guard acquisition while the other worker
    // is inside a fresh static object's constructor.
    const auto &p=get_shared();
    const uint32_t got=p.value;
    lock();t.competitor_payload=got;++t.done;signal();unlock();
    return nullptr;
}
}
int main(){
    const pid_t main_tid=exact_tid();
    require(!pthread_mutex_init(&t.gate,nullptr)&&!pthread_cond_init(&t.cv,nullptr),"gate init");
    pthread_t a,b;require(!pthread_create(&a,nullptr,owner,nullptr),"owner create");
    require(!pthread_create(&b,nullptr,contender,nullptr),"contender create");
    lock();while(!t.competitor_attempted)wait();
    require(t.constructor_pending&&t.init_count==1&&t.done==0&&t.owner_tid>0&&t.competitor_tid>0&&t.owner_tid!=t.competitor_tid&&t.owner_tid!=main_tid&&t.competitor_tid!=main_tid,"two distinct live worker IDs while constructor pending");
    unlock();
    // Hold initialization while the normal competitor is eligible to reach
    // the guard. This yields scheduling opportunity, not a purported trace
    // of the guard's internal futex state. No artificial same-thread reentry.
    timespec delay{0,50000000};while(nanosleep(&delay,&delay)!=0){require(errno==EINTR,"normal delay");}
    lock();require(t.done==0&&t.init_count==1,"no premature static observation");
    t.release=true;signal();unlock();
    require(!pthread_join(a,nullptr)&&!pthread_join(b,nullptr),"two workers joined");
    require(t.init_count==1&&t.done==2&&t.owner_payload==known&&t.competitor_payload==known&&get_shared().value==known,"one constructor/two exact reader payloads");
    require(!pthread_cond_destroy(&t.cv)&&!pthread_mutex_destroy(&t.gate),"gate cleanup");
    char record[192];int n=snprintf(record,sizeof record,"[QT-GUARD] ordinary concurrent static init main=%d owner=%d contender=%d init=1 readers=2 payload=%08x; no early completion\n",main_tid,t.owner_tid,t.competitor_tid,(unsigned)known);
    require(n>0&&n<(int)sizeof record&&write(STDOUT_FILENO,record,(size_t)n)==n,"native record");
    return 0;
}
