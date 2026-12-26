local d=require("dwm")
local previous
d.bind("pick",function(e)
    local list=d.windows()
    assert(e.name=="keybind" and e.binding=="pick" and e.workspace==2)
    assert(#list==2 and list[1].focused and list[2].app=="files")
    local token=list[2].token
    list[2].width=0
    assert(d.windows()[2].width==240)
    previous=token
    d.window.focus(token)
    d.window.move(list[1].token,3)
end)
d.on("window_open",function(e)
    assert(e.window.token==32 and d.windows()[1].token==e.window.token)
    d.window.float(e.window.token)
end)
d.bind("stale",function()
    d.workspace(2)
    d.window.focus(previous)
end)
