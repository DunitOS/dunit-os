#include "pcm_service.h"
#include <assert.h>
#include <errno.h>
#include <inttypes.h>
#include <stdio.h>
#include <string.h>

#define ARRAY_LEN(x) (sizeof(x) / sizeof((x)[0]))
#define CAP_FRAMES 60000u
struct mock {
    unsigned opens, closes, drains, writes;
    int opened, open_error, write_error, drain_error, bad_count, delay_drain;
    size_t max_write_frames, frames;
    unsigned char capture[CAP_FRAMES * PCM_FRAME_BYTES];
};
static struct pcm_service s;
static struct mock m;
static int mock_open(void *v) {
    struct mock *p = v;
    assert(!p->opened);
    if (p->open_error) { errno = p->open_error; return -1; }
    p->opened = 1; ++p->opens; return 0;
}
static ssize_t mock_write(void *v, const unsigned char *data, size_t bytes) {
    struct mock *p = v; assert(p->opened); ++p->writes;
    if (p->write_error) { errno = p->write_error; return -1; }
    if (p->bad_count == 1) return 0;
    if (p->bad_count == 2) return (ssize_t)bytes + 4;
    if (p->bad_count == 3) return 3;
    if (p->max_write_frames && bytes > p->max_write_frames * PCM_FRAME_BYTES)
        bytes = p->max_write_frames * PCM_FRAME_BYTES;
    assert(p->frames + bytes / PCM_FRAME_BYTES <= CAP_FRAMES);
    memcpy(p->capture + p->frames * PCM_FRAME_BYTES, data, bytes);
    p->frames += bytes / PCM_FRAME_BYTES;
    return (ssize_t)bytes;
}
static int mock_drain(void *v) {
    struct mock *p = v; assert(p->opened); ++p->drains;
    if (p->drain_error) { errno = p->drain_error; return -1; }
    if (p->delay_drain) { p->delay_drain = 0; errno = EAGAIN; return -1; }
    return 0;
}
static void mock_close(void *v) {
    struct mock *p = v; assert(p->opened); p->opened = 0; ++p->closes;
}
static const struct pcm_device d = {&m, mock_open, mock_write, mock_drain, mock_close};
static void init(size_t count) {
    memset(&m, 0, sizeof m);
    assert(pcm_service_init(&s, count));
}
struct response { uint32_t result, state, free_frames, error; uint64_t submitted, epoch; };
static struct response req(size_t slot, uint16_t op, const unsigned char *data, size_t bytes) {
    unsigned char packet[PCM_MAX_PACKET], reply[PCM_WIRE_REPLY];
    const uint32_t seq = s.peers[slot].next_seq;
    assert(bytes <= sizeof packet - PCM_WIRE_HEADER);
    pcm_header(packet, op, seq, (uint32_t)bytes);
    if (bytes) memcpy(packet + PCM_WIRE_HEADER, data, bytes);
    assert(pcm_dispatch(&s, slot, packet, bytes + PCM_WIRE_HEADER, reply));
    assert(pcm_load32(reply) == PCM_MAGIC && pcm_load16(reply + 4) == PCM_VERSION);
    assert(pcm_load16(reply + 6) == (op | 0x8000u) && pcm_load32(reply + 8) == seq);
    assert(pcm_load32(reply + 12) == PCM_WIRE_REPLY - PCM_WIRE_HEADER);
    return (struct response){pcm_load32(reply+16), pcm_load32(reply+20), pcm_load32(reply+24),
                             pcm_load32(reply+28), pcm_load64(reply+32), pcm_load64(reply+40)};
}
static struct response control(size_t slot, uint16_t op, uint32_t value) {
    unsigned char body[4]; pcm_store32(body, value); return req(slot, op, body, sizeof body);
}
static struct response cmd(size_t slot, uint16_t op) { return req(slot, op, NULL, 0); }
static void hello(size_t slot) {
    unsigned char body[8]; pcm_store32(body, PCM_RATE); pcm_store16(body+4, PCM_CHANNELS); pcm_store16(body+6, 1);
    struct response a = req(slot, PCM_HELLO, body, sizeof body);
    assert(a.result == PCM_OK && a.state == PCM_READY && a.free_frames == PCM_RING_FRAMES);
}
static struct response data(size_t slot, const int16_t *f, size_t frames) {
    unsigned char body[PCM_MAX_DATA_FRAMES * PCM_FRAME_BYTES];
    assert(frames <= PCM_MAX_DATA_FRAMES);
    for (size_t i = 0; i < frames * PCM_CHANNELS; ++i) pcm_store16(body + i*2,(uint16_t)f[i]);
    return req(slot, PCM_DATA, body, frames * PCM_FRAME_BYTES);
}
static void expect_frame(size_t i, int16_t left, int16_t right) {
    assert(i < m.frames);
    assert(pcm_load16(m.capture+i*4) == (uint16_t)left);
    assert(pcm_load16(m.capture+i*4+2) == (uint16_t)right);
}
static void pump_drain(void) {
    for (unsigned i = 0; s.device_open || i == 0; ++i) {
        assert(i < CAP_FRAMES); assert(pcm_step(&s,&d) >= 0);
    }
}
static void test_wire(void) {
    init(2);
    unsigned char p[PCM_MAX_PACKET] = {0}, r[PCM_WIRE_REPLY];
    assert(!pcm_dispatch(&s, 2, p, sizeof p, r));
    assert(!pcm_dispatch(&s, 0, p, 0, r));
    pcm_header(p, PCM_HELLO, 1, 8);
    assert(!pcm_dispatch(&s, 0, p, 23, r));
    p[0] ^= 1; assert(!pcm_dispatch(&s, 0, p, 24, r)); p[0] ^= 1;
    p[4] ^= 1; assert(!pcm_dispatch(&s, 0, p, 24, r)); p[4] ^= 1;
    pcm_store32(p+8, 2); assert(!pcm_dispatch(&s, 0, p, 24, r));
    assert(s.peers[0].next_seq == 1 && s.peers[0].state == PCM_NEW);
    assert(cmd(0, PCM_STATUS).result == PCM_BAD_STATE);
    assert(req(0, PCM_HELLO, p, 8).result == PCM_BAD_FORMAT);
    hello(0); hello(1);
    assert(cmd(0, PCM_HELLO).result == PCM_BAD_FORMAT);
    assert(cmd(0, PCM_DATA).result == PCM_BAD_FORMAT);
    assert(req(0, PCM_DATA, p, 1).result == PCM_BAD_FORMAT);
    assert(req(0, PCM_DATA, p, PCM_MAX_DATA_FRAMES*4+4).result == PCM_BAD_FORMAT);
    assert(cmd(0, 99).result == PCM_UNSUPPORTED);
    assert(control(0, PCM_GAIN, 32769).result == PCM_BAD_FORMAT);
    assert(control(0, PCM_MUTE, 2).result == PCM_BAD_FORMAT);
    assert(control(0, PCM_CORK, 1).result == PCM_BAD_STATE);
    assert(control(0, PCM_GAIN, 16384).result == PCM_OK);
    assert(s.peers[0].gain == 16384 && s.peers[1].gain == PCM_GAIN_ONE);
    s.peers[0].next_seq = UINT32_MAX;
    assert(cmd(0, PCM_STATUS).result == PCM_OK && !s.peers[0].next_seq);
    pcm_header(p, PCM_STATUS, 0, 0); assert(!pcm_dispatch(&s, 0, p, 16, r));
    pcm_disconnect(&s, 0); assert(s.peers[0].state == PCM_NEW && s.peers[1].state == PCM_READY);
}
static void test_mix(int reverse) {
    const int16_t a[]={30000,-30000,32767,-32768,1000,-1000};
    const int16_t b[]={30000,-30000,30000,-30000,-2000,2000};
    const int16_t c[]={-30000,30000,0,0};
    const int16_t *signals[]={a,b,c}; const size_t lengths[]={3,3,2};
    init(3);
    for (size_t i=0;i<3;++i) {
        size_t k=reverse?2-i:i; hello(i);
        assert(data(i,signals[k],lengths[k]).result==PCM_OK);
        assert(cmd(i,PCM_START).result==PCM_OK);
        assert(cmd(i,PCM_END).state==PCM_ENDING);
        assert(data(i,a,1).result==PCM_BAD_STATE);
    }
    assert(pcm_step(&s,&d)==1 && m.opens==1 && m.frames==0);
    m.write_error=EAGAIN; assert(pcm_step(&s,&d)==0 && !s.position);
    m.write_error=EINTR; assert(pcm_step(&s,&d)==0 && !s.position);
    assert(s.peers[0].submitted==0 && s.peers[1].submitted==0);
    m.write_error=0; m.max_write_frames=1;
    assert(pcm_step(&s,&d)==1 && m.frames==1);
    assert(s.position==1 && s.peers[0].submitted==1 && s.peers[2].last_frame==1);
    m.max_write_frames=0; assert(pcm_step(&s,&d)==1 && m.frames==3);
    expect_frame(0,30000,-30000); expect_frame(1,32767,-32768); expect_frame(2,-1000,1000);
    for(size_t i=0;i<3;++i) {
        const size_t k=reverse?2-i:i;
        assert(s.peers[i].last_frame==lengths[k]);
        assert(cmd(i,PCM_STATUS).state==PCM_ENDING);
    }
    assert(pcm_step(&s,&d)==1 && s.draining); m.delay_drain=1;
    assert(pcm_step(&s,&d)==0 && s.device_open);
    assert(cmd(1,PCM_STATUS).state==PCM_ENDING);
    assert(pcm_step(&s,&d)==1 && !s.device_open && m.closes==1);
    for(size_t i=0;i<3;++i) assert(cmd(i,PCM_STATUS).state==PCM_DRAINED);
}
static void test_ring_wrap(void) {
    init(1); hello(0);
    int16_t f[PCM_MAX_DATA_FRAMES*2];
    for(size_t pos=0;pos<PCM_RING_FRAMES;) {
        size_t n=PCM_RING_FRAMES-pos; if(n>PCM_MAX_DATA_FRAMES)n=PCM_MAX_DATA_FRAMES;
        for(size_t i=0;i<n;++i){f[i*2]=(int16_t)(pos+i+1);f[i*2+1]=(int16_t)(-((int)pos+(int)i+1));}
        assert(data(0,f,n).result==PCM_OK); pos+=n;
    }
    assert(cmd(0,PCM_STATUS).free_frames==0);
    assert(data(0,f,1).result==PCM_FULL && s.peers[0].queued==PCM_RING_FRAMES);
    assert(pcm_step(&s,&d)==0 && !s.device_open); /* READY never consumes. */
    assert(cmd(0,PCM_START).result==PCM_OK); assert(pcm_step(&s,&d)==1);
    m.max_write_frames=3; assert(pcm_step(&s,&d)==1 && m.frames==3);
    const int16_t wrap[]={9001,-9001,9002,-9002,9003,-9003};
    assert(data(0,wrap,3).result==PCM_OK && s.peers[0].queued==PCM_RING_FRAMES);
    assert(cmd(0,PCM_END).result==PCM_OK); m.max_write_frames=0;
    pump_drain(); assert(m.frames==PCM_RING_FRAMES+3);
    for(size_t i=0;i<PCM_RING_FRAMES;++i)expect_frame(i,(int16_t)(i+1),(int16_t)(-(int)(i+1)));
    for(size_t i=0;i<3;++i)expect_frame(PCM_RING_FRAMES+i,wrap[i*2],wrap[i*2+1]);
}
static void test_paused_gain_mute(void) {
    const int16_t a[]={2,-2,4,-4,6,-6,8,-8,10,-10,12,-12};
    const int16_t b[]={77,-55}; init(2); hello(0); hello(1);
    assert(data(0,a,6).result==PCM_OK && data(1,b,1).result==PCM_OK);
    assert(cmd(0,PCM_START).result==PCM_OK && cmd(1,PCM_START).result==PCM_OK);
    assert(control(0,PCM_CORK,1).state==PCM_PAUSED);
    assert(cmd(1,PCM_END).state==PCM_ENDING);
    pump_drain(); assert(m.frames==1 && s.peers[0].queued==6);
    expect_frame(0,77,-55); assert(cmd(1,PCM_STATUS).state==PCM_DRAINED);
    assert(control(0,PCM_GAIN,16384).result==PCM_OK);
    assert(control(0,PCM_CORK,0).state==PCM_RUNNING); assert(pcm_step(&s,&d)==1);
    m.max_write_frames=2; assert(pcm_step(&s,&d)==1); expect_frame(1,1,-1);expect_frame(2,2,-2);
    assert(control(0,PCM_MUTE,1).result==PCM_OK); m.max_write_frames=1;
    assert(pcm_step(&s,&d)==1); expect_frame(3,0,0);
    assert(control(0,PCM_MUTE,0).result==PCM_OK); assert(cmd(0,PCM_END).result==PCM_OK);
    m.max_write_frames=0; pump_drain();
    expect_frame(4,4,-4);expect_frame(5,5,-5);expect_frame(6,6,-6);
    assert(m.frames==7 && m.opens==2 && m.closes==2 && s.epoch==2);
}
static void test_retire_and_reset(void) {
    const int16_t f[]={11,-12}; init(2); hello(0); hello(1);
    assert(data(0,f,1).result==PCM_OK && data(1,f,1).result==PCM_OK);
    assert(cmd(0,PCM_START).result==PCM_OK && cmd(1,PCM_START).result==PCM_OK);
    assert(cmd(0,PCM_END).result==PCM_OK); assert(pcm_step(&s,&d)==1);
    assert(pcm_step(&s,&d)==1 && s.peers[0].last_frame==1);
    int16_t block[PCM_BLOCK_FRAMES*2];
    for(size_t j=0;j<PCM_BLOCK_FRAMES;++j){block[j*2]=11;block[j*2+1]=-12;}
    while(s.position-1<PCM_RETIRE_BOUND_FRAMES-PCM_BLOCK_FRAMES) {
        assert(cmd(0,PCM_STATUS).state==PCM_ENDING);assert(data(1,block,PCM_BLOCK_FRAMES).result==PCM_OK);assert(pcm_step(&s,&d)==1);
    }
    assert(s.position-1<PCM_RETIRE_BOUND_FRAMES);assert(cmd(0,PCM_STATUS).state==PCM_ENDING);
    assert(data(1,block,PCM_BLOCK_FRAMES).result==PCM_OK);
    assert(pcm_step(&s,&d)==1 && s.position-1>=PCM_RETIRE_BOUND_FRAMES);
    assert(cmd(0,PCM_STATUS).state==PCM_DRAINED && s.device_open && m.drains==0);
    assert(cmd(1,PCM_RESET).state==PCM_READY);assert(cmd(1,PCM_START).result==PCM_OK);
    assert(data(1,f,1).result==PCM_OK && pcm_step(&s,&d)==1);
    uint64_t fence=s.peers[1].last_frame;assert(fence>0);
    assert(cmd(1,PCM_RESET).state==PCM_READY && s.peers[1].last_frame==fence);
    assert(cmd(1,PCM_START).result==PCM_OK && cmd(1,PCM_END).state==PCM_ENDING);
    assert(cmd(1,PCM_STATUS).state==PCM_ENDING); pump_drain();
    assert(cmd(1,PCM_STATUS).state==PCM_DRAINED);
}
static void test_paced_packets(void) {
    enum { CHUNK=960, COUNT=12 }; int16_t pcm[CHUNK*2];
    init(1);hello(0);assert(cmd(0,PCM_START).result==PCM_OK);
    assert(pcm_step(&s,&d)==0 && !s.device_open);
    for(size_t n=0;n<COUNT;++n){
        for(size_t j=0;j<CHUNK;++j){pcm[j*2]=(int16_t)(n*CHUNK+j+1);pcm[j*2+1]=(int16_t)(-pcm[j*2]);}
        assert(data(0,pcm,CHUNK).result==PCM_OK);
        while(s.peers[0].queued)assert(pcm_step(&s,&d)==1);
        size_t before=m.frames;unsigned writes=m.writes;
        for(unsigned j=0;j<4;++j)assert(pcm_step(&s,&d)==0);
        assert(m.frames==before && m.writes==writes && s.position==before);
    }
    assert(cmd(0,PCM_END).result==PCM_OK);pump_drain();assert(m.frames==CHUNK*COUNT);
    for(size_t i=0;i<CHUNK*COUNT;++i)expect_frame(i,(int16_t)(i+1),(int16_t)(-(int)(i+1)));
}
static void test_retire_idle_neighbor(void) {
    const int16_t f[]={11,-12};init(2);hello(0);hello(1);
    assert(data(0,f,1).result==PCM_OK && cmd(0,PCM_START).result==PCM_OK && cmd(1,PCM_START).result==PCM_OK);
    assert(pcm_step(&s,&d)==1 && pcm_step(&s,&d)==1 && m.frames==1);
    assert(cmd(0,PCM_END).state==PCM_ENDING);assert(pcm_step(&s,&d)==1 && s.draining);
    m.delay_drain=1;assert(pcm_step(&s,&d)==0 && cmd(0,PCM_STATUS).state==PCM_ENDING);
    assert(pcm_step(&s,&d)==1 && !s.device_open && cmd(0,PCM_STATUS).state==PCM_DRAINED);
    assert(cmd(1,PCM_STATUS).state==PCM_RUNNING && m.frames==1);
    assert(data(1,f,1).result==PCM_OK && pcm_step(&s,&d)==1 && pcm_step(&s,&d)==1);
    assert(cmd(1,PCM_END).result==PCM_OK);pump_drain();assert(m.frames==2);expect_frame(0,11,-12);expect_frame(1,11,-12);
}
static void test_fault(int kind) {
    const int16_t f[]={-11,12}; init(2);hello(0);hello(1);
    for(size_t i=0;i<2;++i){assert(data(i,f,1).result==PCM_OK);assert(cmd(i,PCM_START).result==PCM_OK);assert(cmd(i,PCM_END).result==PCM_OK);}
    if(kind==5){m.open_error=EBUSY;assert(pcm_step(&s,&d)==-1);m.open_error=0;}
    else {
        assert(pcm_step(&s,&d)==1);
        if(kind==0)m.write_error=EPIPE;
        else if(kind==4){assert(pcm_step(&s,&d)==1);assert(pcm_step(&s,&d)==1);m.drain_error=EIO;}
        else m.bad_count=kind;
        assert(pcm_step(&s,&d)==-1);m.write_error=m.drain_error=m.bad_count=0;
        assert(m.closes==1);
    }
    assert(!s.device_open);
    for(size_t i=0;i<2;++i){struct response q=cmd(i,PCM_STATUS);assert(q.state==PCM_FAILED && q.error!=0 && s.peers[i].queued==0);assert(data(i,f,1).result==PCM_DEVICE_FAILED);}
    const size_t before=m.frames;
    assert(cmd(0,PCM_RESET).state==PCM_READY);assert(data(0,f,1).result==PCM_OK);assert(cmd(0,PCM_START).result==PCM_OK);assert(cmd(0,PCM_END).result==PCM_OK);
    pump_drain();assert(m.frames==before+1);expect_frame(before,-11,12);
    assert(cmd(0,PCM_STATUS).state==PCM_DRAINED && cmd(1,PCM_STATUS).state==PCM_FAILED);
}
static void test_disconnect(void) {
    const int16_t f[]={1,2}; init(2);hello(0);hello(1);
    assert(data(0,f,1).result==PCM_OK && cmd(0,PCM_START).result==PCM_OK);
    assert(data(1,f,1).result==PCM_OK && cmd(1,PCM_START).result==PCM_OK);
    pcm_disconnect(&s,0); assert(cmd(1,PCM_END).result==PCM_OK);pump_drain();
    assert(m.frames==1);expect_frame(0,1,2);
    assert(cmd(1,PCM_STATUS).state==PCM_DRAINED);
    pcm_shutdown(&s,&d);assert(!s.device_open);
}
int main(void) {
    assert(!pcm_service_init(&s,0) && !pcm_service_init(&s,PCM_MAX_PEERS+1));
    test_wire();test_mix(0);test_mix(1);test_ring_wrap();test_paused_gain_mute();
    test_retire_and_reset();test_paced_packets();test_retire_idle_neighbor();for(int i=0;i<6;++i)test_fault(i);test_disconnect();
    puts("PCM_CORE_PASS wire strict, 3-way mix+order, partial/EAGAIN, ring/credits, pause/gain/mute, retirement, failure/recovery, disconnect");
    return 0;
}
