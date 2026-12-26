#define _POSIX_C_SOURCE 200809L
/* Isolated layout and event policy evaluator. No compositor/syscall bindings. */
#include <errno.h>
#include <poll.h>
#include <unistd.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "lua.h"
#include "lauxlib.h"
#include "lualib.h"
#include "../../lua_runtime/limits.h"
#include "../../lua_runtime/output.h"
#include "../../lua_runtime/libraries.h"

#define SOURCE_LIMIT (64 * 1024)
#define WINDOW_LIMIT 64
#define VIEWPORT_LIMIT 16384

struct rectangle { int x, y, w, h; };
struct request {
    const char *source;
    const char *path;
    size_t source_len;
    int width, height, count;
    int workspace, min_width[WINDOW_LIMIT], min_height[WINDOW_LIMIT];
    struct rectangle rectangles[WINDOW_LIMIT];
    int duration_ms;
    const char *easing;
    struct sdk_request *event;
    int daemon;
};

static void field(lua_State *L, int index, const char *key)
{
    index = lua_absindex(L, index);
    lua_pushstring(L, key);
    lua_rawget(L, index);
}

static int integer_field(lua_State *L, int index, const char *key, int lo, int hi)
{
    field(L, index, key);
    if (!lua_isinteger(L, -1))
        return luaL_error(L, "field '%s' must be an integer", key);
    lua_Integer v = lua_tointeger(L, -1);
    lua_pop(L, 1);
    if (v < lo || v > hi)
        return luaL_error(L, "field '%s' is outside its allowed range", key);
    return (int)v;
}

static void exact_keys(lua_State *L, int index, const char *const *keys, size_t n)
{
    index = lua_absindex(L, index);
    lua_pushnil(L);
    while (lua_next(L, index)) {
        if (lua_type(L, -2) != LUA_TSTRING)
            luaL_error(L, "record keys must be strings");
        size_t length;
        const char *key = lua_tolstring(L, -2, &length);
        size_t i;
        for (i = 0; i < n; i++)
            if (strlen(keys[i]) == length && !memcmp(key, keys[i], length)) break;
        if (i == n) luaL_error(L, "unknown record field");
        lua_pop(L, 1);
    }
}

static void require_table(lua_State *L)
{
    if (lua_type(L, -1) != LUA_TTABLE) luaL_error(L, "expected a table");
}

static void validate(lua_State *L, struct request *r)
{
    const char *const root_keys[] = {"rectangles", "animation"};
    const char *const rect_keys[] = {"x", "y", "w", "h"};
    const char *const anim_keys[] = {"duration_ms", "easing"};
    require_table(L);
    exact_keys(L, -1, root_keys, 2);
    field(L, -1, "rectangles");
    require_table(L);
    /* Validate keys as well as raw length: holes, extra IDs and map entries
     * must not silently disappear from the policy snapshot. */
    int entries = 0;
    lua_pushnil(L);
    while (lua_next(L, -2)) {
        if (!lua_isinteger(L, -2) || lua_tointeger(L, -2) < 1
            || lua_tointeger(L, -2) > r->count)
            luaL_error(L, "rectangle indices must be contiguous window indices");
        entries++;
        lua_pop(L, 1);
    }
    if (entries != r->count) luaL_error(L, "rectangle count does not match windows");
    for (int i = 0; i < r->count; i++) {
        lua_rawgeti(L, -1, i + 1);
        require_table(L);
        exact_keys(L, -1, rect_keys, 4);
        struct rectangle *p = &r->rectangles[i];
        p->x = integer_field(L, -1, "x", 0, r->width - 1);
        p->y = integer_field(L, -1, "y", 0, r->height - 1);
        p->w = integer_field(L, -1, "w", 1, r->width);
        p->h = integer_field(L, -1, "h", 1, r->height);
        if (p->w > r->width - p->x || p->h > r->height - p->y)
            luaL_error(L, "rectangle extends beyond work area");
        lua_pop(L, 1);
    }
    lua_pop(L, 1);
    field(L, -1, "animation");
    require_table(L);
    exact_keys(L, -1, anim_keys, 2);
    r->duration_ms = integer_field(L, -1, "duration_ms", 0, 2000);
    field(L, -1, "easing");
    if (lua_type(L, -1) != LUA_TSTRING) luaL_error(L, "easing must be a string");
    size_t length;
    const char *easing = lua_tolstring(L, -1, &length);
    if (length == 6 && !memcmp(easing, "linear", 6)) r->easing = "linear";
    else if (length == 8 && !memcmp(easing, "ease_out", 8)) r->easing = "ease_out";
    else luaL_error(L, "unsupported easing");
    lua_pop(L, 2);
}

#include "sdk.h"

/* Everything which can allocate or raise a Lua error executes under pcall. */
static int evaluate(lua_State *L)
{
    struct request *r = lua_touserdata(L, 1);
    luaL_requiref(L, LUA_GNAME, luaopen_base, 1);
    lua_pop(L, 1);
    dunit_lua_open_pure_libraries(L);
    const char *removed[] = {
        "print", "warn", "dofile", "loadfile", "load", "collectgarbage",
        "pcall", "xpcall", "getmetatable", "setmetatable", "rawget", "rawset",
        "rawequal", "rawlen"
    };
    for (size_t i = 0; i < sizeof removed / sizeof removed[0]; i++) {
        lua_pushnil(L);
        lua_setglobal(L, removed[i]);
    }
    if (r->event) sdk_open(L, r->event);
    lua_createtable(L, 0, 3);
    lua_pushinteger(L, r->width); lua_setfield(L, -2, "width");
    lua_pushinteger(L, r->height); lua_setfield(L, -2, "height");
    lua_pushinteger(L, r->count); lua_setfield(L, -2, "count");
    if (r->workspace) {
        lua_pushinteger(L,r->workspace); lua_setfield(L,-2,"workspace");
        lua_createtable(L,r->count,0);
        for (int i=0;i<r->count;i++) {
            lua_createtable(L,0,3);
            lua_pushinteger(L,i+1); lua_setfield(L,-2,"index");
            lua_pushinteger(L,r->min_width[i]); lua_setfield(L,-2,"min_width");
            lua_pushinteger(L,r->min_height[i]); lua_setfield(L,-2,"min_height");
            lua_rawseti(L,-2,i+1);
        }
        lua_setfield(L,-2,"windows");
    }
    lua_setglobal(L, "workarea");
    if (luaL_loadbufferx(L, r->source, r->source_len, r->path, "t") != LUA_OK)
        return lua_error(L);
    lua_call(L, 0, 1);
    if (r->event) {
        lua_pop(L, 1);
        if (!r->daemon) sdk_dispatch(L, r->event);
    } else validate(L, r);
    return 0;
}

static int number(const char *text, int minimum, int maximum, int *out)
{
    char *end;
    if (!text) return 0;
    errno = 0;
    long n = strtol(text, &end, 10);
    if (errno || end == text || *end || n < minimum || n > maximum) return 0;
    *out = (int)n;
    return 1;
}

static int emit_event(const struct sdk_request *event)
{
    char response[16384];
    int n = snprintf(response, sizeof response, "DWM_EVENT 2 %s %u %d\n",
                     event->event, event->window, event->count);
    if (n < 0 || (size_t)n >= sizeof response) return 1;
    size_t used = (size_t)n;
    for (int i = 0; i < event->count; i++) {
        const struct sdk_animation *a = &event->actions[i];
        n = snprintf(response + used, sizeof response - used,
                     "ANIMATE %u %u %s %d %s %lld %lld", a->window, a->target, a->effect, a->duration, a->property, a->from, a->to);
        if (n < 0 || (size_t)n >= sizeof response - used) return 1;
        used += (size_t)n;
        for (int j = 0; j < SDK_CURVE_SAMPLES; j++) {
            n = snprintf(response + used, sizeof response - used, " %d", a->curve[j]);
            if (n < 0 || (size_t)n >= sizeof response - used) return 1;
            used += (size_t)n;
        }
        if (used + 1 >= sizeof response) return 1;
        response[used++] = '\n';
    }
    for (int i = 0; i < event->command_count; i++) {
        n = snprintf(response + used, sizeof response - used, "COMMAND %s\n", event->commands[i]);
        if (n < 0 || (size_t)n >= sizeof response - used) return 1;
        used += (size_t)n;
    }
    for (int i = 0; i < event->widget_count; i++) {
        const struct sdk_widget *widget = &event->widgets[i];
        n = snprintf(response + used, sizeof response - used, "WIDGET %u %lld ", widget->target, widget->color);
        if (n < 0 || (size_t)n >= sizeof response - used) return 1;
        used += (size_t)n;
        if (used + widget->length * 2 + 2 >= sizeof response) return 1;
        if (!widget->length) response[used++] = '-';
        const char *hex = "0123456789abcdef";
        for (size_t j = 0; j < widget->length; j++) {
            response[used++] = hex[widget->text[j] >> 4];
            response[used++] = hex[widget->text[j] & 15];
        }
        response[used++] = '\n';
    }
    if(event->report_subscriptions){n=snprintf(response+used,sizeof response-used,"SUBSCRIPTIONS %u\n",event->subscriptions);if(n<0||(size_t)n>=sizeof response-used)return 1;used+=(size_t)n;}
    if (used + 4 >= sizeof response) return 1;
    memcpy(response + used, "END\n", 4); used += 4;
    return dunit_lua_write(STDOUT_FILENO, response, used) ? 1 : 0;
}

static int dispatch_event(lua_State *L)
{
    sdk_dispatch(L, lua_touserdata(L, 1));
    return 0;
}

/* PTY stdin is nonblocking on Dunit. Wait through the native poll interface,
 * retaining partial input instead of treating EAGAIN as EOF in stdio. */
static int event_line(char *line, size_t capacity)
{
    static char buffer[512];
    static size_t start,end;
    size_t used=0;
    while(used+1<capacity){
        if(start==end){
            ssize_t n=read(STDIN_FILENO,buffer,sizeof buffer);
            if(n>0){start=0;end=(size_t)n;}
            else if(!n)return used?-1:0;
            else if(errno==EINTR)continue;
            else if(errno==EAGAIN){
                struct pollfd input={.fd=STDIN_FILENO,.events=POLLIN};
                if(poll(&input,1,-1)<0&&errno!=EINTR)return -1;
                continue;
            }else return -1;
        }
        char c=buffer[start++];if(!c)return -1;line[used++]=c;
        if(c=='\n'){line[used]=0;return 1;}
    }
    return -1;
}

/* A native line loop owns process I/O. Lua only sees validated event records. */
static int serve_events(lua_State *L, struct sdk_request *event, struct dunit_lua_limits *limits)
{
    char line[256];
    int read_status;
    while ((read_status = event_line(line, sizeof line)) > 0) {
        size_t length = strlen(line);
        if (!length || line[length - 1] != '\n') return 2;
        char *save = NULL;
        char *kind = strtok_r(line, " \r\n", &save);
        if(kind && !strcmp(kind,"SNAP")){
            if(event->workspace || !number(strtok_r(NULL," \r\n",&save),1,9,&event->workspace))return 2;
            const char *x=strtok_r(NULL," \r\n",&save);
            if(x&&(!number(x,0,16384,&event->area_x)
                ||!number(strtok_r(NULL," \r\n",&save),0,16384,&event->area_y)
                ||!number(strtok_r(NULL," \r\n",&save),1,16384,&event->area_w)
                ||!number(strtok_r(NULL," \r\n",&save),1,16384,&event->area_h)
                ||strtok_r(NULL," \r\n",&save)))return 2;
            continue;
        }
        if(kind && !strcmp(kind,"VIEW")){
            if(!event->workspace||event->window_count>=32)return 2;
            struct sdk_window *w=&event->views[event->window_count];
            if(!number(strtok_r(NULL," \r\n",&save),1,2147483647,&w->token))return 2;
            for(int i=0;i<event->window_count;i++)if(event->views[i].token==w->token)return 2;
            const char *app=strtok_r(NULL," \r\n",&save);
            if(!app||strlen(app)>64)return 2;
            if(strcmp(app,"@"))for(const char *p=app;*p;p++)if(*p!='.'&&!sdk_token_char((unsigned char)*p))return 2;
            strcpy(w->app,app);
            if(!number(strtok_r(NULL," \r\n",&save),0,15,&w->flags)
               ||!number(strtok_r(NULL," \r\n",&save),-65536,65536,&w->x)
               ||!number(strtok_r(NULL," \r\n",&save),-65536,65536,&w->y)
               ||!number(strtok_r(NULL," \r\n",&save),1,65536,&w->w)
               ||!number(strtok_r(NULL," \r\n",&save),1,65536,&w->h))return 2;
            const char *min_w=strtok_r(NULL," \r\n",&save);w->min_w=w->min_h=0;
            if(min_w&&(!number(min_w,1,16384,&w->min_w)
                ||!number(strtok_r(NULL," \r\n",&save),1,16384,&w->min_h)
                ||strtok_r(NULL," \r\n",&save)))return 2;
            if(w->flags&4){if(event->event_token)return 2;event->event_token=w->token;}
            event->window_count++;continue;
        }
        char *name = strtok_r(NULL, " \r\n", &save);
        char *window = strtok_r(NULL, " \r\n", &save);
        char *target = strtok_r(NULL, " \r\n", &save);
        char *identity = strtok_r(NULL," \r\n",&save);
        char *panel = strtok_r(NULL," \r\n",&save);
        int window_id, target_id;
        if (kind && !strcmp(kind, "STOP") && !name) return 0;
        if (!kind || strcmp(kind, "EVENT") || !name || sdk_event_index(name) < 0
            || !number(window, 0, 2147483647, &window_id)
            || !number(target, 0, 2147483647, &target_id)
            || strtok_r(NULL, " \r\n", &save)) return 2;
        if(!strcmp(name,"gesture")&&(!window_id||target_id<1||target_id>4||identity||panel))return 2;
        if (identity) {
            int desktop = !window_id && target_id >= 1152 && target_id <= 1663;
            size_t n = strlen(identity), dots = 0;
            if (!n || n > (desktop ? 113U : 64U)) return 2;
            for (size_t i = 0; i < n; ++i) {
                unsigned char c = identity[i];
                if (desktop && c == '.' && i && i + 1 < n) { ++dots; continue; }
                if(window_id&&c=='.')continue;
                if (!((c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') ||
                      (c >= '0' && c <= '9') || c == '_' || c == '-')) return 2;
            }
            if (desktop && dots != 1) return 2;
        }
        event->event = name;
        event->identity = identity;
        int panel_id=0;if(panel&&!number(panel,1024,1087,&panel_id))return 2;event->panel=(unsigned)panel_id;
        event->window = (unsigned)window_id;
        event->target = (unsigned)target_id;
        event->count = event->command_count = event->widget_count = 0;
        limits->instructions = 100000;
        limits->quota_hit = 0;
        lua_pushcfunction(L, dispatch_event);
        lua_pushlightuserdata(L, event);
        lua_sethook(L, dunit_lua_hook, LUA_MASKCOUNT, 1000);
        int status = lua_pcall(L, 1, 0, 0);
        lua_sethook(L, NULL, 0, 0);
        if (status != LUA_OK) {
            const char *message = lua_type(L, -1) == LUA_TSTRING ? lua_tostring(L, -1) : "event error";
            dunit_lua_log(STDERR_FILENO, "dwm_lua: %s\n", message);
            return 1;
        }
        if (emit_event(event)) return 1;
        event->workspace=event->window_count=event->event_token=0;
        event->area_x=event->area_y=event->area_w=event->area_h=0;
    }
    return read_status < 0 ? 1 : 0;
}

/* Optional, backwards-compatible compositor snapshot. No window identity
 * or handle is given to Lua. Strict exact token counts and bounded integers. */
static int layout_context(struct request *r,const char *s)
{
    if (!s || !*s) return 1;
    int v[1+WINDOW_LIMIT*2];
    int total=1+r->count*2;
    for (int i=0;i<total;i++) {
        if (*s<'0'||*s>'9') return 0;
        int n=0,limit=i?VIEWPORT_LIMIT:9;
        do {
            int d=*s++-'0';
            if(n>(limit-d)/10) return 0;
            n=n*10+d;
        } while (*s>='0'&&*s<='9');
        if(n<1||n>limit) return 0;
        v[i]=n;
        if(i+1<total){if(*s++!=',')return 0;}
        else if(*s) return 0;
    }
    r->workspace=v[0];
    for(int i=0;i<r->count;i++){r->min_width[i]=v[1+2*i];r->min_height[i]=v[2+2*i];}
    return 1;
}

int main(int argc, char **argv)
{
    struct request r = {0};
    static struct sdk_request event;
    r.daemon = getenv("DWM_LUA_DAEMON") && !strcmp(getenv("DWM_LUA_DAEMON"), "1");
    if (r.daemon) r.event = &event;
    event.report_subscriptions=getenv("DWM_LUA_SUBSCRIPTIONS")&&!strcmp(getenv("DWM_LUA_SUBSCRIPTIONS"),"1");
    const char *event_name = getenv("DWM_LUA_EVENT");
    if (event_name) {
        int window, target;
        if (sdk_event_index(event_name) < 0
            || !number(getenv("DWM_LUA_WINDOW"), 0, 2147483647, &window)
            || !number(getenv("DWM_LUA_TARGET"), 0, 2147483647, &target)) return 2;
        event.event = event_name;
        event.window = (unsigned)window; event.target = (unsigned)target;
        r.event = &event;
    }
    const char *path = argc == 5 ? argv[1] : getenv("DWM_LUA_SCRIPT");
    r.path=path;
    const char *width = argc == 5 ? argv[2] : getenv("DWM_LUA_WIDTH");
    const char *height = argc == 5 ? argv[3] : getenv("DWM_LUA_HEIGHT");
    const char *count = argc == 5 ? argv[4] : getenv("DWM_LUA_WINDOWS");
    if ((argc != 1 && argc != 5) || !path || !*path
        || !number(width, 1, VIEWPORT_LIMIT, &r.width)
        || !number(height, 1, VIEWPORT_LIMIT, &r.height)
        || !number(count, 0, WINDOW_LIMIT, &r.count)) {
        dunit_lua_log(STDERR_FILENO, "usage: dwm_lua script.lua work_width work_height window_count\n");
        return 2;
    }
    if(!r.event&&!layout_context(&r,getenv("DWM_LUA_LAYOUT_CONTEXT"))){
        dunit_lua_log(STDERR_FILENO,"dwm_lua: invalid layout context\n");return 2;
    }
    FILE *file = fopen(path, "rb");
    if (!file) { dunit_lua_log(STDERR_FILENO, "dwm_lua: cannot open script\n"); return 2; }
    char *source = malloc(SOURCE_LIMIT + 1);
    if (!source) { fclose(file); return 2; }
    size_t length = 0;
    /* Keep every native Read below MAX_USER_COPY. Read one extra byte only
     * after the limit is filled so oversize scripts are still rejected. */
    while (length < SOURCE_LIMIT + 1) {
        size_t chunk = SOURCE_LIMIT + 1 - length;
        if (chunk > 4096) chunk = 4096;
        size_t got = fread(source + length, 1, chunk, file);
        length += got;
        if (got < chunk) break;
    }
    int read_failed = ferror(file);
    fclose(file);
    if (read_failed || length > SOURCE_LIMIT) {
        dunit_lua_log(STDERR_FILENO, "dwm_lua: source read failed or exceeds 64 KiB\n");
        free(source);
        return 2;
    }
    r.source = source;
    r.source_len = length;
    struct dunit_lua_limits limits = { .bytes = 1024 * 1024, .instructions = 100000 };
    /* This CLI processes locally trusted policy only. A production parent must
     * supply hard process limits and a suitable seed before accepting hostile
     * input; count hooks cannot interrupt compilation or arbitrary C calls. */
    lua_State *L = lua_newstate(dunit_lua_alloc, &limits, 0x44574d35u);
    if (!L) { free(source); return 1; }
    *(struct dunit_lua_limits **)lua_getextraspace(L) = &limits;
    lua_pushcfunction(L, evaluate);
    lua_pushlightuserdata(L, &r);
    lua_sethook(L, dunit_lua_hook, LUA_MASKCOUNT, 1000);
    int status = lua_pcall(L, 1, 0, 0);
    lua_sethook(L, NULL, 0, 0);
    if (status != LUA_OK) {
        const char *message = lua_type(L, -1) == LUA_TSTRING
            ? lua_tostring(L, -1) : "non-string Lua error";
        dunit_lua_log(STDERR_FILENO, "dwm_lua: %s\n", message);
    }
    if (status == LUA_OK && r.daemon) {
        free(source);
        int result = serve_events(L, &event, &limits);
        lua_close(L);
        return result || limits.used ? 1 : 0;
    }
    lua_close(L);
    free(source);
    if (status != LUA_OK || limits.used) return 1;
    /* Nothing reaches stdout before the complete result has passed validation.
     * A consumer must buffer through END and check exit status before applying. */
    if (r.event) return emit_event(&event);
    char response[4096];
    int n = snprintf(response, sizeof response, "DWM_LUA 1 %d %d %d\n",
                     r.width, r.height, r.count);
    if (n < 0 || (size_t)n >= sizeof response) return 1;
    size_t used = (size_t)n;
    for (int i = 0; i < r.count; i++) {
        const struct rectangle *p = &r.rectangles[i];
        n = snprintf(response + used, sizeof response - used,
                     "RECT %d %d %d %d %d\n", i + 1, p->x, p->y, p->w, p->h);
        if (n < 0 || (size_t)n >= sizeof response - used) return 1;
        used += (size_t)n;
    }
    n = snprintf(response + used, sizeof response - used,
                 "ANIMATION %d %s\nEND\n", r.duration_ms, r.easing);
    if (n < 0 || (size_t)n >= sizeof response - used) return 1;
    used += (size_t)n;
    return dunit_lua_write(STDOUT_FILENO, response, used) ? 1 : 0;
}
