# NaNDM, the login screen

NaNDM is a greeter for greetd. It lists the sessions in
`/usr/share/wayland-sessions`, remembers the last user and session, and uses
the same colours as NaNDE.

Its look is set in `/etc/nandm/config.toml` (theme, art, greeting, the
falling rain, borders). Try a change without logging out:

```sh
nandm --demo --config /etc/nandm/config.toml
```

After three wrong passwords NaNDM asks for an unlock pattern
(`sudo nandm --set-pattern`) with growing lockouts. This only guards the
greeter, not other consoles or ssh. More in `man 8 nandm`.
