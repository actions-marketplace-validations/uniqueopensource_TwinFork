// Realtime advances one millisecond per read. Timeout clocks remain native.
#define _GNU_SOURCE
#include <stdatomic.h>
#include <stdint.h>
#include <errno.h>
#include <stdlib.h>
#include <time.h>
#include <sys/time.h>
#include <unistd.h>
#include <dlfcn.h>
#ifdef __APPLE__
#include <sys/random.h>
#endif
#ifdef __linux__
#include <sys/random.h>
#include <sys/syscall.h>
#endif
static atomic_uint_fast64_t tick=0, counter=0;
static int64_t now_ms(void){
 const char *env=getenv("TWINFORK_EPOCH_MS");
 return (env?strtoll(env,0,10):1700000000000LL)+(int64_t)atomic_fetch_add(&tick,1);
}
static void fixture_bytes(void *p, size_t len){
 const char *s=getenv("TWINFORK_SEED");
 uint64_t seed=s?strtoull(s,0,10):42;
 uint64_t start=atomic_fetch_add(&counter,len);
 for(size_t i=0;i<len;i++){
  uint64_t a=seed+(start+i+1)*UINT64_C(0x9e3779b97f4a7c15);
  a=(a^(a>>30))*UINT64_C(0xbf58476d1ce4e5b9);
  a=(a^(a>>27))*UINT64_C(0x94d049bb133111eb);
  ((unsigned char*)p)[i]=(unsigned char)(a^(a>>31));
 }
}
static void fill_time(struct timespec *ts){
 int64_t ms=now_ms(); ts->tv_sec=ms/1000; ts->tv_nsec=(ms%1000)*1000000;
 if(ts->tv_nsec<0){ts->tv_sec--;ts->tv_nsec+=1000000000;}
}
#ifdef __linux__
int clock_gettime(clockid_t id,struct timespec *ts){
 if(id!=CLOCK_REALTIME&&id!=CLOCK_REALTIME_COARSE)return syscall(SYS_clock_gettime,id,ts);
 fill_time(ts);return 0;
}
int gettimeofday(struct timeval *tv,void *tz){
 (void)tz;struct timespec ts;fill_time(&ts);tv->tv_sec=ts.tv_sec;tv->tv_usec=ts.tv_nsec/1000;return 0;
}
time_t time(time_t *dst){time_t n=now_ms()/1000;if(dst)*dst=n;return n;}
ssize_t getrandom(void *b,size_t n,unsigned flags){(void)flags;fixture_bytes(b,n);return (ssize_t)n;}
#elif defined(__APPLE__)
static int tf_clock(clockid_t id,struct timespec *ts){
 if(id!=CLOCK_REALTIME)return clock_gettime(id,ts);fill_time(ts);return 0;
}
static int tf_tv(struct timeval *tv,void *tz){
 (void)tz;struct timespec ts;fill_time(&ts);tv->tv_sec=ts.tv_sec;tv->tv_usec=ts.tv_nsec/1000;return 0;
}
static int tf_entropy(void *b,size_t n){if(n>256){errno=EIO;return -1;}fixture_bytes(b,n);return 0;}
static uint32_t tf_random(void){uint32_t b;fixture_bytes(&b,sizeof(b));return b;}
static time_t tf_time(time_t *dst){struct timespec ts;fill_time(&ts);if(dst)*dst=ts.tv_sec;return ts.tv_sec;}
static void tf_rng(void *b,size_t n){fixture_bytes(b,n);}
#define REDIRECT(newfn,oldfn) __attribute__((used,section("__DATA,__interpose"))) static struct {const void *a,*b;} hook_##oldfn = {(const void*)&newfn,(const void*)&oldfn};
REDIRECT(tf_clock,clock_gettime)
REDIRECT(tf_tv,gettimeofday)
REDIRECT(tf_rng,arc4random_buf)
REDIRECT(tf_random,arc4random)
REDIRECT(tf_entropy,getentropy)
REDIRECT(tf_time,time)
#endif

#ifdef __linux__
#include "notify.h"
#endif
