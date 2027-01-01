#define _POSIX_C_SOURCE 200809L
#include <errno.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <time.h>

#define CHECK(x) do { if (!(x)) { fprintf(stderr,"DUNIT_NATIVE_PTHREAD_SYNC_FAIL line %d\n",__LINE__);return 1;} } while(0)
#define FN(name, type) _Static_assert(_Generic(&(name), type:1, default:0), #name)
_Static_assert(sizeof(pthread_mutex_t)==40 && _Alignof(pthread_mutex_t)==8,"mutex ABI");
_Static_assert(sizeof(pthread_cond_t)==48 && _Alignof(pthread_cond_t)==8,"cond ABI");
_Static_assert(sizeof(pthread_mutexattr_t)==4 && _Alignof(pthread_mutexattr_t)==4,"mutex attr ABI");
_Static_assert(sizeof(pthread_condattr_t)==4 && _Alignof(pthread_condattr_t)==4,"cond attr ABI");
_Static_assert(PTHREAD_MUTEX_NORMAL==0 && PTHREAD_MUTEX_DEFAULT==0 && CLOCK_MONOTONIC==1 && ETIMEDOUT==110 && EBUSY==16,"native constants");
FN(pthread_mutexattr_init,int(*)(pthread_mutexattr_t*));
FN(pthread_mutexattr_destroy,int(*)(pthread_mutexattr_t*));
FN(pthread_mutexattr_settype,int(*)(pthread_mutexattr_t*,int));
FN(pthread_mutex_init,int(*)(pthread_mutex_t*,const pthread_mutexattr_t*));
FN(pthread_mutex_destroy,int(*)(pthread_mutex_t*));
FN(pthread_condattr_init,int(*)(pthread_condattr_t*));
FN(pthread_condattr_destroy,int(*)(pthread_condattr_t*));
FN(pthread_condattr_setclock,int(*)(pthread_condattr_t*,clockid_t));
FN(pthread_cond_init,int(*)(pthread_cond_t*,const pthread_condattr_t*));
FN(pthread_cond_destroy,int(*)(pthread_cond_t*));
FN(pthread_cond_timedwait,int(*)(pthread_cond_t*,pthread_mutex_t*,const struct timespec*));

static pthread_mutex_t mutex=PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t cv=PTHREAD_COND_INITIALIZER;
static pthread_key_t key;
static int ready;
static int token;
static atomic_int destructor_calls;
static atomic_int destructor_error;

static void dtor(void *p){
    if(p!=&token){atomic_store(&destructor_error,1);return;}
    int n=atomic_fetch_add(&destructor_calls,1);
    if(n==0){if(pthread_setspecific(key,&token)!=0)atomic_store(&destructor_error,1);}
    else if(n!=1){atomic_store(&destructor_error,1);}
}
static void *worker(void *ignored){
    (void)ignored;
    if(pthread_setspecific(key,&token)||pthread_getspecific(key)!=&token)return NULL;
    if(pthread_mutex_lock(&mutex))return NULL;
    ready=1;
    if(pthread_cond_signal(&cv)||pthread_mutex_unlock(&mutex))return NULL;
    return &token;
}
static int64_t nanos(struct timespec t){ return (int64_t)t.tv_sec*1000000000+t.tv_nsec; }
int main(void){
    pthread_mutexattr_t ma;pthread_condattr_t ca;
    CHECK(!pthread_mutexattr_init(&ma));CHECK(!pthread_mutexattr_settype(&ma,PTHREAD_MUTEX_NORMAL));
    CHECK(!pthread_mutex_init(&mutex,&ma));CHECK(!pthread_mutexattr_destroy(&ma));
    CHECK(!pthread_condattr_init(&ca));CHECK(!pthread_condattr_setclock(&ca,CLOCK_MONOTONIC));
    CHECK(!pthread_cond_init(&cv,&ca));CHECK(!pthread_condattr_destroy(&ca));
    CHECK(!pthread_mutex_lock(&mutex));CHECK(pthread_mutex_trylock(&mutex)==EBUSY);
    struct timespec before,deadline,after;
    CHECK(!clock_gettime(CLOCK_MONOTONIC,&before));deadline=before;deadline.tv_nsec+=50000000;
    if(deadline.tv_nsec>=1000000000){deadline.tv_nsec-=1000000000;deadline.tv_sec++;}
    CHECK(pthread_cond_timedwait(&cv,&mutex,&deadline)==ETIMEDOUT);
    CHECK(!clock_gettime(CLOCK_MONOTONIC,&after));CHECK(nanos(after)-nanos(before)>=40000000);
    CHECK(pthread_mutex_trylock(&mutex)==EBUSY);
    CHECK(!pthread_key_create(&key,dtor));
    pthread_attr_t a;pthread_t worker_id;
    CHECK(!pthread_attr_init(&a));CHECK(!pthread_attr_setstacksize(&a,512*1024));
    CHECK(!pthread_create(&worker_id,&a,worker,NULL));CHECK(!pthread_attr_destroy(&a));
    while(!ready)CHECK(!pthread_cond_wait(&cv,&mutex));
    CHECK(!pthread_mutex_unlock(&mutex));
    void *result=NULL;CHECK(!pthread_join(worker_id,&result));CHECK(result==&token);
    CHECK(atomic_load(&destructor_calls)==2 && !atomic_load(&destructor_error));
    CHECK(!pthread_key_delete(key));CHECK(!pthread_cond_destroy(&cv));CHECK(!pthread_mutex_destroy(&mutex));
    puts("DUNIT_NATIVE_PTHREAD_SYNC_PASS timeout=monotonic signal=ok tls-rounds=2");
    return 44;
}
