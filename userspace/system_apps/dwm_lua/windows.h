/* Included by sdk.h. Lua sees fresh tables, never native buffers or handles.
 * The server independently checks visibility and token lifetime at commit. */
static int sdk_token_char(unsigned char c){
    return (c>='a'&&c<='z')||(c>='A'&&c<='Z')||(c>='0'&&c<='9')||c=='_'||c=='-';
}
static int sdk_key_callback(lua_State *L){
    lua_getfield(L,1,lua_tostring(L,lua_upvalueindex(3)));int match=lua_rawequal(L,-1,lua_upvalueindex(1));lua_pop(L,1);
    if(match){lua_pushvalue(L,lua_upvalueindex(2));lua_pushvalue(L,1);lua_call(L,1,0);}return 0;
}
static int sdk_bind(lua_State *L){
    size_t n;const char *name=luaL_checklstring(L,1,&n);
    if(!n||n>64)return luaL_error(L,"invalid binding name");
    for(size_t i=0;i<n;i++)if(!sdk_token_char(name[i]))return luaL_error(L,"invalid binding name");
    luaL_checktype(L,2,LUA_TFUNCTION);lua_settop(L,2);lua_pushliteral(L,"binding");lua_pushcclosure(L,sdk_key_callback,3);
    lua_pushliteral(L,"keybind");lua_insert(L,1);return sdk_on(L);
}
/* A declarative hook on finished WM-owned titlebar drags only. No raw
 * pointer capture, grabs, global swipe interception or touch protocol. */
static int sdk_bind_gesture(lua_State *L){
    const char *direction=luaL_checkstring(L,1);
    if(strcmp(direction,"left")&&strcmp(direction,"right")&&strcmp(direction,"up")&&strcmp(direction,"down"))
        return luaL_error(L,"expected left, right, up or down");
    luaL_checktype(L,2,LUA_TFUNCTION);lua_settop(L,2);lua_pushliteral(L,"gesture");lua_pushcclosure(L,sdk_key_callback,3);
    lua_pushliteral(L,"gesture");lua_insert(L,1);return sdk_on(L);
}
static int sdk_windows(lua_State *L){
    struct sdk_request *r=sdk_context(L);lua_createtable(L,r->window_count,0);
    for(int i=0;i<r->window_count;i++){
        const struct sdk_window *w=&r->views[i];lua_createtable(L,0,10);
#define INT(k,v) lua_pushinteger(L,(v)); lua_setfield(L,-2,(k))
#define BOOL(k,v) lua_pushboolean(L,(v)); lua_setfield(L,-2,(k))
        INT("token",w->token);INT("workspace",r->workspace);INT("x",w->x);INT("y",w->y);
        INT("width",w->w);INT("height",w->h);
        if(w->min_w&&w->min_h){INT("min_width",w->min_w);INT("min_height",w->min_h);}
        BOOL("focused",w->flags&1);
        BOOL("floating",w->flags&2);BOOL("maximized",w->flags&8);
#undef INT
#undef BOOL
        if(strcmp(w->app,"@")){lua_pushstring(L,w->app);lua_setfield(L,-2,"app");}
        lua_rawseti(L,-2,i+1);
    }return 1;
}
static int sdk_window_action(lua_State *L){
    struct sdk_request *r=sdk_context(L);const char *op=lua_tostring(L,lua_upvalueindex(2));
    int move=!strcmp(op,"move"),geometry=!strcmp(op,"set_geometry"),
        position=!strcmp(op,"set_position"),resize=!strcmp(op,"resize");
    int argc=geometry?5:(position||resize?3:(move?2:1));
    if(lua_gettop(L)!=argc||!lua_isinteger(L,1))return luaL_error(L,"expected window token and arguments");
    lua_Integer token=lua_tointeger(L,1);const struct sdk_window *known=NULL;
    for(int i=0;i<r->window_count;i++)if(token==r->views[i].token){known=&r->views[i];break;}
    if(!known)return luaL_error(L,"stale window token");
    if(r->command_count>=SDK_ACTION_LIMIT)return luaL_error(L,"too many commands");
    char *command=r->commands[r->command_count];
    if(geometry||position||resize){
        lua_Integer x=known->x,y=known->y,w=known->w,h=known->h;
        for(int i=2;i<=argc;i++)if(!lua_isinteger(L,i))return luaL_error(L,"integer outer geometry required");
        if(geometry||position){x=lua_tointeger(L,2);y=lua_tointeger(L,3);}
        if(geometry||resize){w=lua_tointeger(L,geometry?4:2);h=lua_tointeger(L,geometry?5:3);}
        if(!(known->flags&2)||(known->flags&8))return luaL_error(L,"geometry requires a floating window");
        if(x<0||x>16384||y<0||y>16384||w<1||w>16384||h<1||h>16384)
            return luaL_error(L,"outer geometry out of bounds");
        /* Host independently rechecks real live window, decoration/minimum
         * bounds and duplicate/conflicting operations. */
        snprintf(command,129,"window:%d:geometry:%d:%d:%d:%d",(int)token,(int)x,(int)y,(int)w,(int)h);
    }else if(move){
        if(!lua_isinteger(L,2))return luaL_error(L,"expected workspace number");
        lua_Integer ws=lua_tointeger(L,2);if(ws<1||ws>9)return luaL_error(L,"workspace out of bounds");
        snprintf(command,129,"window:%d:move:%d",(int)token,(int)ws);
    }else snprintf(command,129,"window:%d:%s",(int)token,op);
    r->command_count++;return 0;
}
static void sdk_open_windows(lua_State *L,struct sdk_request *r){
    lua_pushcfunction(L,sdk_bind);lua_setfield(L,-2,"bind");
    lua_pushcfunction(L,sdk_bind_gesture);lua_setfield(L,-2,"bind_gesture");
    lua_pushlightuserdata(L,r);lua_pushcclosure(L,sdk_windows,1);lua_setfield(L,-2,"windows");
    lua_newtable(L);const char *const ops[]={"focus","float","retile","move","set_geometry","set_position","resize"};
    for(size_t i=0;i<sizeof ops/sizeof ops[0];i++){
        lua_pushlightuserdata(L,r);lua_pushstring(L,ops[i]);lua_pushcclosure(L,sdk_window_action,2);
        lua_setfield(L,-2,ops[i]);
    }lua_setfield(L,-2,"window");
}
