-- Regression fixture: the desktop snapshot exposes constraints, never handles.
local a=workarea
assert(a.workspace==2 and #a.windows==3)
assert(a.windows[1].min_width==321 and a.windows[2].min_width==420)
local rectangles={}
local x=0
for i,w in ipairs(a.windows) do
    assert(w.index==i and w.id==nil and w.pid==nil)
    rectangles[i]={x=x,y=0,w=w.min_width,h=w.min_height}
    x=x+w.min_width
end
return {rectangles=rectangles,animation={duration_ms=140,easing='ease_out'}}
