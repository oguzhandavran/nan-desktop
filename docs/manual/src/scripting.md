# Scripting with nande msg

`nande msg` talks to the running session through a socket only your user
can open.

```sh
nande msg workspaces          # JSON: number, name, focused, visible, windows
nande msg windows             # JSON: app_id, title, workspace, floating, geometry
nande msg focused             # the focused window
nande msg outputs             # monitors
nande msg perf                # frame times since the start (perf reset clears them)
nande msg workspace 3         # any action from [[bind]]: move_to 2, cycle_layout, lock …
nande msg files ~/Downloads   # the files panel in that folder
nande msg view ~/a.png        # the picture viewer
nande msg tour                # the first-run tour again
nande msg press Return        # a key for the open panel
```

Every `action` name a `[[bind]]` accepts works here; the list is in
`man 5 nande.toml`.

## Running commands at start

`nande -c COMMAND` runs a command once the session is up (repeat it for
more). Together with `nande msg` and `grim` this drives a nested session from
a script, which is how the screenshot tests work.
