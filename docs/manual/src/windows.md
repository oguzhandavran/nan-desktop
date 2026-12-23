# Windows and workspaces

## Tiling

New windows tile: one large *master* window on the left, the others stacked
on the right. Everything snaps to the character grid.

| keys | what |
| --- | --- |
| mod+j / mod+k | focus the next / previous window |
| mod+arrows | focus the window in that direction |
| mod+shift+j / k, mod+shift+arrows | swap windows |
| mod+h / mod+l | make the master area smaller / larger |
| mod+space | make the focused window the master |
| mod+, / mod+. | fewer / more master windows |
| mod+tab | next layout |
| mod+t | tabbed: one window at a time, the others as tabs |

## Floating and fullscreen

**mod+f** floats a window (dialogs float by themselves). Drag with mod held
to move a window (left button) or resize it (right button). **mod+shift+f**
is fullscreen; programs can also ask for it (F11, video players).
**mod+m** minimizes, **mod+shift+m** brings the last one back.

## Workspaces and screens

There are nine workspaces. **mod+1 … 9** shows one, **mod+shift+1 … 9** sends
the focused window there, **mod+backspace** goes back to the previous one and
**mod+g** shows them all at once. With several monitors, **mod+o** moves to
the next screen and **mod+shift+o** sends the window there.

**mod+`** opens the scratchpad terminal, which slides down over everything.
**alt+tab** switches windows, most recent first.

## Window rules

Rules in `config.toml` send programs to a workspace, float them, make them
fullscreen or keep them on every workspace; see [Configuration](configuration.md).
