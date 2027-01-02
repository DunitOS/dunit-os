-- Shared by the stock desktops. The isolated worker samples these curves at
-- load time. No IPC on an input event, no Lua execution in the frame loop.
local dwm = require('dwm')
local slot = dwm.motion

local function settle(t)
    -- A short, soft overshoot. For an 8% zoom this peaks at +0.36%.
    local u = 1 - t
    return 1 + u*u*(1.12*t - u)
end
local function out(t)
    local u = 1 - t
    return 1 - u*u*u
end
local function glide(t)
    return t*t*(3 - 2*t)
end
local function accelerate(t)
    return t*t
end

local function track(target, property, from, to, duration, easing)
    dwm.animate { window=0, target=target, property=property, from=from,
                  to=to, duration_ms=duration, easing=easing }
end

dwm.on('config::reloaded', function()
    -- Scale around the window centre, never resize the application's buffer.
    track(slot.open,  'scale',   0.92, 1,    230, settle)
    track(slot.open,  'opacity', 0,    1,    135, out)
    track(slot.close, 'scale',   1,    0.94, 145, accelerate)
    track(slot.close, 'opacity', 1,    0,    145, glide)

    -- Both directions travel the same path, including mid-flight reversals.
    -- Draw the near edge into the dock first. The title follows on a delay.
    local travel = 455
    dwm.animate { window=0, target=slot.minimize, effect='genie',
                  duration_ms=travel, easing=function(t)
                      return glide(math.min(1, t / 0.68))
                  end }
    dwm.animate { window=0, target=slot.genie_tail, effect='genie',
                  duration_ms=travel, easing=function(t)
                      return glide(math.max(0, (t - 0.26) / 0.74))
                  end }
    dwm.animate { window=0, target=slot.maximize, effect='scale',
                  duration_ms=255, easing=glide }

    track(slot.launcher_open,  'opacity',       0,  1, 125, out)
    track(slot.launcher_open,  'translation_y', -7, 0, 185, settle)
    track(slot.launcher_close, 'opacity',       1,  0, 110, glide)
    track(slot.launcher_close, 'translation_y', 0, -4, 110, accelerate)
    -- Each dock tile keeps a fixed hit box and running indicator.
    track(slot.dock_enter, 'scale',         1, 1.18, 175, settle)
    track(slot.dock_enter, 'translation_y', 0,   -5, 175, settle)
    track(slot.dock_leave, 'scale',      1.18,    1, 160, out)
    track(slot.dock_leave, 'translation_y',-5,    0, 160, out)

    -- Positive distance is for the next desktop. DWM mirrors it for Previous.
    track(slot.workspace, 'translation_x', 54,   0, 275, out)
    track(slot.workspace, 'opacity',       0.42, 1, 190, out)
end)
