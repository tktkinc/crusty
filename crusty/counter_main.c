// Both modes time exactly the same Rust function. Send the first result
// before timing steady-state calls so Python can measure process startup.
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

static uint64_t now(void) { return clock_gettime_nsec_np(CLOCK_UPTIME_RAW); }

#ifdef LOAD
#include "resolve.h"
#else
typedef int32_t (*Entry)(void);
extern int32_t start(void) __asm__(ENTRY);
#endif

int main(void) {
    Entry call;
    uint64_t load = 0;
#ifdef LOAD
    uint32_t len;
    while (fread(&len,sizeof(len),1,stdin)==1) {
        if (!len || len > (64u<<20)) return 1;
        void *data = malloc(len);
        if (!data || fread(data,1,len,stdin)!=len) return 2;
        uint64_t t0 = now();
        void *image = bind_counter(data,len,resolve,&call);
        load = now()-t0;
        free(data);
        if (!image) return 2;
#else
    {
        call = start;
#endif
        uint64_t t1=now();
#ifdef LOAD
        int result = run_guest(call);
#else
        int result = call();
#endif
        uint64_t first = now()-t1;
        printf("%d %llu %llu\n",result,load,first);
        fflush(stdout);
        if (result != 3) return 3;
        const int n = 5000;
        uint64_t t2=now();
        for (int i=0;i<n;i++) if (call()!=3) return 4;
        printf("%.2f\n",(double)(now()-t2)/n);
        fflush(stdout);
#ifdef LOAD
        release_counter(image);
#endif
    }
    return 0;
}
