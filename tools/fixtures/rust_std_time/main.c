#define _POSIX_C_SOURCE 200809L
#include <time.h>
#include <errno.h>
#include <stdint.h>
#include <stddef.h>
#include <stdio.h>
_Static_assert(sizeof(time_t)==8 && sizeof(long)==8 && sizeof(int)==4 && sizeof(struct timespec)==16,"Dunit exact timespec ABI");
_Static_assert(offsetof(struct timespec,tv_sec)==0 && offsetof(struct timespec,tv_nsec)==8,"Dunit timespec field offsets");
_Static_assert(CLOCK_REALTIME==0 && CLOCK_MONOTONIC==1 && EINVAL==22 && EINTR==4 && EIO==5,"Dunit clock selectors and errno");
struct ClockPair { int64_t sec; uint32_t nsec; uint32_t pad; };
_Static_assert(sizeof(struct ClockPair)==16,"Rust witness ABI");
extern int rust_time_sample(int, struct ClockPair*);
extern int rust_time_arithmetic(void);
static int le(struct timespec a, struct ClockPair b) { return a.tv_sec < b.sec || (a.tv_sec == b.sec && a.tv_nsec <= (long)b.nsec); }
static int ge(struct timespec a, struct ClockPair b) { return a.tv_sec > b.sec || (a.tv_sec == b.sec && a.tv_nsec >= (long)b.nsec); }
int main(void) {
    for(int id=0;id<=1;id++) {
        struct timespec a,b; struct ClockPair x={7,7,7};
        if(clock_gettime(id,&a)) return 30+id;
        if(rust_time_sample(id,&x)) return 32+id;
        if(clock_gettime(id,&b)) return 34+id;
        if(x.pad || x.nsec>=1000000000U || !le(a,x) || !ge(b,x)) return 36+id;
        if(id==CLOCK_REALTIME && x.sec<1700000000LL) return 38;
    }
    struct ClockPair unchanged={123,456,789};
    if(rust_time_sample(1234,&unchanged)!=EINVAL || unchanged.sec!=123 || unchanged.nsec!=456 || unchanged.pad!=789) return 39;
    int result=rust_time_arithmetic();
    if(result) { printf("[RUST-STD-TIME] subtest=%d\n",result); return result; }
    puts("[RUST-STD-TIME] native realtime/monotonic C brackets, signed Duration bounds, EINVAL, 25ms sleep lower bound");
    return 0;
}
