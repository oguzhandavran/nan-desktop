# Introduction

NaN desktop is a Linux desktop drawn as text. It has three parts:

- **NaNDE**, a tiling Wayland compositor. Everything it draws itself (bar,
  panels, window frames, wallpaper) is a grid of characters in one monospace
  font. Ordinary Wayland and X11 programs open in tiles beside it.
- **NaNDM**, a login screen (a greetd greeter) that runs on the text console.
- **nanterm**, a terminal in the desktop's font and colours.

This manual is for people who use the desktop. The reference pages go
further: `man nande`, `man 5 nande.toml`, `man 8 nandm` and `man nanterm`.
How the desktop is meant to look is in `DESIGN.md`; what comes next is in
`ROADMAP.md`.

To read this manual as a web page, install [mdBook](https://rust-lang.github.io/mdBook/)
and run `mdbook serve docs/manual` (or `mdbook build docs/manual`, which
writes `target/manual/`).
