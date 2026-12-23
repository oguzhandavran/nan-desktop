# Troubleshooting

**The session does not start.** Log in on another console and run
`nande check`: a broken `config.toml` is reported there. NaNDE also starts
with the defaults and says so in a notification.

**NaNDE crashed.** A report (backtrace, version, kernel, GPU, the last log
lines) is in `~/.local/state/nande/crashes/`. Nothing is sent anywhere;
attach it to an issue if you want to help.

**X11 programs do not open.** Install `xwayland-satellite`.

**Text is blurry or the wrong size.** Set the scale in **mod+p** (displays)
or the font size with **mod+-** and **mod+=**.

**Keys do nothing in a nested session.** The mod key is Alt there, so the
host keeps Super for itself.

**A program draws its own cursor in another style.** It reads the Xcursor
theme: NaNDE writes its own as `nande` and sets `XCURSOR_THEME`.
