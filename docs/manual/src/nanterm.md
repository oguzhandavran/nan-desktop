# nanterm

nanterm is the desktop's terminal: the same font and palette as the panels.
It does what xterm and alacritty do (256 and 24-bit colour, mouse reporting,
bracketed paste, OSC 52) plus tabs, split panes, search and reopening the
last tabs.

| keys | what |
| --- | --- |
| ctrl+shift+c / v | copy / paste |
| shift+insert | paste the selection |
| shift+page up / down | scroll back |
| ctrl+shift+f | search |
| ctrl+shift+t, ctrl+tab | new tab, next tab |
| ctrl+shift+e / o | split beside / below |
| ctrl+shift+arrows | focus another pane |
| ctrl+shift+w | close the pane |
| ctrl+plus / minus / 0 | font size |

## Fonts, emoji and ligatures

nanterm uses NaNDE's font unless `font` is set in
`~/.config/nanterm/config.toml`. Characters the font lacks come from the
`font_fallback` list, then from the font fontconfig suggests, so CJK text
shows up across two cells. Emoji are drawn in colour from the emoji font
(Noto Color Emoji or whatever fontconfig calls "emoji").

With a font that has programming ligatures (JetBrains Mono, Fira Code,
Cascadia Code) runs such as `->`, `!=`, `===` and `<=` are drawn as one
shape. Turn it off with `ligatures = false` or `NANTERM_LIGATURES=0`.

```toml
font = "/usr/share/fonts/TTF/JetBrainsMonoNerdFontMono-Regular.ttf"
font_size = 18
font_fallback = ["/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc"]
ligatures = true
```

## Drawing with the GPU

nanterm draws with the GPU (EGL and OpenGL ES 2 on the Wayland surface)
when it can: the glyphs go into one texture, each frame is a few batched
draws, and pictures are textures. Text, emoji, ligatures and pictures look
the same as in software. Where libEGL is missing, or the driver refuses,
nanterm draws in software as before; `renderer = "software"` in the config
file or `NANTERM_RENDERER=software` asks for software anyway.
`NANTERM_FRAME_STATS=1` prints how long frames take, on stderr.

## Pictures

nanterm shows sixel pictures and the kitty graphics protocol, so
`kitten icat picture.png`, `chafa`, `timg` and image previews in file
managers such as yazi work. Pictures can come inline, from a file, from a
temporary file or through shared memory, compressed or not, and kitty
animations play (`kitten icat animation.gif`). Pictures scroll with the text.
