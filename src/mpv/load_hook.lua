-- Holds each load until mpvcast has told mpv what to open, announcing the
-- link with "mpvcast-load" and waiting for "mpvcast-continue-load".

local waiting

mp.add_hook("on_load", 50, function(hook)
    hook:defer()
    waiting = hook
    mp.commandv("script-message", "mpvcast-load", mp.get_property("stream-open-filename"))
end)

mp.register_script_message("mpvcast-continue-load", function()
    if waiting then
        waiting:cont()
        waiting = nil
    end
end)
