# Binding wrat to a global hotkey

**The easy way:** `wrat setup` → hotkey step → "wrat daemon". That registers
your combo OS-wide (macOS / Windows / Linux-X11) and starts at login. No
accessibility permissions needed. Manage it with
`wrat service install|uninstall|restart`.

The snippets below are for pure-Wayland sessions (where the compositor owns
global hotkeys) or if you'd rather use your own hotkey tool. They bind a key
that opens a terminal running `wrat --quick`; the terminal closes by itself
once the transcript is copied.

Replace `Ghostty`/`kitty`/`alacritty` with your terminal, and make sure `wrat`
is on the PATH the launcher sees (use an absolute path if unsure).

## macOS

### skhd

```
# ~/.config/skhd/skhdrc
cmd + shift - d : open -na Ghostty --args -e wrat --quick
# iTerm2:
# cmd + shift - d : osascript -e 'tell app "iTerm" to create window with default profile command "wrat --quick"'
```

### Raycast (script command)

```bash
#!/bin/bash
# @raycast.schemaVersion 1
# @raycast.title wrat
# @raycast.mode silent
open -na Ghostty --args -e wrat --quick
```

Assign a hotkey to the script in Raycast preferences.

### Hammerspoon

```lua
-- ~/.hammerspoon/init.lua
hs.hotkey.bind({"cmd", "shift"}, "d", function()
  hs.execute('open -na Ghostty --args -e wrat --quick')
end)
```

## Linux

### Hyprland

```
# hyprland.conf
bind = SUPER SHIFT, D, exec, kitty --class wrat -e wrat --quick
windowrulev2 = float, class:(wrat)
windowrulev2 = size 900 400, class:(wrat)
windowrulev2 = center, class:(wrat)
```

### i3 / sway

```
bindsym $mod+Shift+d exec kitty --class wrat -e wrat --quick
for_window [instance="wrat"] floating enable, resize set 900 400, move position center
```

### sxhkd (bspwm etc.)

```
super + shift + d
    alacritty --class wrat -e wrat --quick
```

## Windows

### AutoHotkey v2

```ahk
#+d:: Run 'wt.exe -- wrat --quick'
```
