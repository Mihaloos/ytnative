/* JavaScript evaluation on QuickJS (vendor/quickjs) for yt-core's player challenge
 * solver: plain C entry points, so Rust needs no bindings to QuickJS's inline JSValue helpers. */
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include "quickjs.h"

/* Seconds on a clock that a time change (NTP at boot) does not move, where there is one. */
static long long now_secs(void) {
#if defined(__linux__)
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) == 0)
        return (long long)ts.tv_sec;
#endif
    return (long long)time(NULL);
}

struct deadline {
    long long end;
};

static int interrupt(JSContext *ctx, void *opaque) {
    (void)ctx;
    const struct deadline *d = opaque;
    return d->end != 0 && now_secs() > d->end;
}

/* Copies `s` (len bytes) to a fresh malloc'd, NUL-terminated buffer. */
static char *dup_len(const char *s, size_t len) {
    char *p = malloc(len + 1);
    if (p) {
        memcpy(p, s, len);
        p[len] = 0;
    }
    return p;
}

static char *value_string(JSContext *ctx, JSValueConst v, size_t *out_len) {
    size_t len = 0;
    const char *s = JS_ToCStringLen(ctx, &len, v);
    if (!s) {
        *out_len = 0;
        return NULL;
    }
    char *p = dup_len(s, len);
    JS_FreeCString(ctx, s);
    *out_len = p ? len : 0;
    return p;
}

struct ytjs {
    JSRuntime *rt;
    JSContext *ctx;
    struct deadline d;
};

void ytjs_close(struct ytjs *e) {
    if (!e)
        return;
    if (e->ctx)
        JS_FreeContext(e->ctx);
    if (e->rt)
        JS_FreeRuntime(e->rt);
    free(e);
}

/* A new runtime (NULL when it could not be set up), used and closed on the thread that opens it.
 * `mem_limit` (bytes, 0 = none) and `stack_limit` (bytes) bound it. */
struct ytjs *ytjs_open(size_t mem_limit, size_t stack_limit) {
    struct ytjs *e = calloc(1, sizeof *e);
    if (!e)
        return NULL;
    e->rt = JS_NewRuntime();
    if (e->rt) {
        if (mem_limit)
            JS_SetMemoryLimit(e->rt, mem_limit);
        JS_SetMaxStackSize(e->rt, stack_limit);
        JS_SetInterruptHandler(e->rt, interrupt, &e->d);
        e->ctx = JS_NewContext(e->rt);
    }
    if (!e->ctx) {
        ytjs_close(e);
        return NULL;
    }
    return e;
}

/* The bytes the runtime holds. */
size_t ytjs_memory(struct ytjs *e) {
    JSMemoryUsage u;
    JS_ComputeMemoryUsage(e->rt, &u);
    return (size_t)u.malloc_size;
}

/* Evaluates `code` (len bytes; code[len] must be 0) as a global script and returns the string
 * value of its last expression in *out (free with ytjs_free). Returns 0 on success; 1 on a JS
 * exception, *out then holding its message and stack. What the script defines stays for the next
 * one. `timeout_secs` > 0 interrupts a script still running after that many seconds. */
int ytjs_eval(struct ytjs *js, const char *code, size_t len, unsigned timeout_secs, char **out, size_t *out_len) {
    *out = NULL;
    *out_len = 0;
    JSContext *ctx = js->ctx;
    js->d.end = timeout_secs ? now_secs() + (long long)timeout_secs : 0;
    int rc;
    JSValue v = JS_Eval(ctx, code, len, "<solver>", JS_EVAL_TYPE_GLOBAL);
    /* Disarmed: once a timeout fired, it must not also break formatting the result or error. */
    js->d.end = 0;
    if (JS_IsException(v)) {
        JSValue e = JS_GetException(ctx);
        size_t ml = 0, sl = 0;
        char *msg = value_string(ctx, e, &ml);
        char *stack = NULL;
        if (JS_IsError(e)) {
            JSValue st = JS_GetPropertyStr(ctx, e, "stack");
            if (!JS_IsUndefined(st) && !JS_IsException(st))
                stack = value_string(ctx, st, &sl);
            JS_FreeValue(ctx, st);
        }
        JS_FreeValue(ctx, e);
        const char *m = msg ? msg : "unknown exception";
        size_t mlen = msg ? ml : strlen(m);
        size_t total = mlen + (stack ? 1 + sl : 0);
        char *p = malloc(total + 1);
        if (p) {
            memcpy(p, m, mlen);
            if (stack) {
                p[mlen] = '\n';
                memcpy(p + mlen + 1, stack, sl);
            }
            p[total] = 0;
            *out = p;
            *out_len = total;
        }
        free(msg);
        free(stack);
        rc = 1;
    } else {
        *out = value_string(ctx, v, out_len);
        rc = *out ? 0 : 1;
    }
    JS_FreeValue(ctx, v);
    return rc;
}

void ytjs_free(char *p) {
    free(p);
}
