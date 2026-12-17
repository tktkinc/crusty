// A preview process owns one app. Everything following the object on stdin
// consists of little-endian click IDs. Stdout is newline-delimited JSON.
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "resolve.h"
uint64_t preview_next(void) {
    uint64_t id;
    return fread(&id, sizeof(id), 1, stdin) == 1 ? id : UINT64_MAX;
}
void preview_emit(const void *p, size_t n) {
    if (fwrite(p,1,n,stdout)!=n || fflush(stdout)) exit(1);
}
int main(void) {
    uint32_t len;
    if (fread(&len, sizeof(len), 1, stdin)!=1 || !len || len > (64u<<20)) return 1;
    void *bytes=malloc(len);
    if (!bytes || fread(bytes,1,len,stdin)!=len) return 2;
    Entry start;
    void *image=bind_counter(bytes,len,resolve,&start);
    free(bytes);
    int result=start();
    release_counter(image);
    return result;
}
