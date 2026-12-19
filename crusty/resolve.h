typedef int32_t (*Entry)(void);
#include "exports.h"
static const void *resolve(const char *name, size_t len) {
    size_t lo = 0, hi = sizeof(exports)/sizeof(exports[0]);
    while (lo < hi) {
        size_t mid = (lo + hi)/2;
        int cmp = strncmp(name, exports[mid].name, len);
        if (!cmp && !exports[mid].name[len]) return exports[mid].ptr;
        if (cmp <= 0) hi = mid;
        else lo = mid + 1;
    }
    return NULL;
}
extern void *bind_counter(const void *, size_t, const void *(*)(const char *, size_t), Entry *);
extern void release_counter(void *);
extern int32_t run_guest(Entry);
