# Multi-seat: NaNDE on a second logind seat

A seat is a set of devices (a GPU with its monitors, a keyboard, a mouse,
sound) that logind gives to one login at a time. With two GPUs, or a USB
docking station with its own display, two people can use one computer at
once, each on their own seat.

## What NaNDE does

- **The session's seat only.** libseat opens the session on the seat logind
  put it on (`XDG_SEAT`). NaNDE then looks up GPUs, watches monitor hotplug
  and assigns libinput to that seat alone: smithay and libinput keep to the
  devices whose udev property `ID_SEAT` names it (untagged devices belong
  to `seat0`). The log says `seat seat1` at start.
- **`NANDE_DRM_DEVICE` is checked.** A GPU named by hand must belong to the
  session's seat; otherwise NaNDE stops with "/dev/dri/card0 belongs to
  seat0, this session runs on seat1".
- **The `wl_seat` name** clients see is the logind seat's name.
- **NaNDM** shows the seat in its header and remembers each seat's last
  user separately (`/var/cache/nandm/state-seat1`).
- On seats other than seat0 there are no VTs, so ctrl+alt+Fn does nothing.

## Making a seat

Attach a GPU (and the input devices) to a new seat once; logind writes
udev rules so it stays that way across boots:

    loginctl seat-status seat0              # find the device paths
    sudo loginctl attach seat1 /sys/devices/pci0000:00/0000:00:01.0/0000:01:00.0/drm/card1
    sudo loginctl attach seat1 /sys/devices/.../input/input12     # keyboard
    sudo loginctl attach seat1 /sys/devices/.../input/input13     # mouse
    loginctl list-seats

`loginctl flush-devices` undoes all attachments.

## A greeter on seat1

greetd runs one greeter per instance, so each extra seat needs its own
greetd. Two things stand in the way on greetd 0.10, and the samples in
`dist/` (installed to `/usr/local/share/nan-desktop/multiseat/`) work around
both:

1. **No VT on seat1.** greetd normally puts the greeter on a VT, and only
   seat0 has VTs. `dist/greetd-seat1-config.toml` sets `vt = "none"` and
   runs NaNDM in a terminal inside the kiosk compositor cage on seat1:
   `cage -- nanterm -e nandm` (install `cage`).
2. **greetd sets `XDG_SEAT=seat0` itself.** The PAM service
   `dist/pam.d-greetd-seat1.sample` runs `pam_env` before `pam_systemd`,
   so logind registers the greeter and the user's session on seat1. It
   needs `/etc/security/pam_env-seat1.conf`:

       XDG_SEAT DEFAULT=seat1 OVERRIDE=seat1

Then:

    sudo cp dist/greetd-seat1-config.toml /etc/greetd/seat1.toml
    sudo cp dist/pam.d-greetd-seat1.sample /etc/pam.d/greetd-seat1
    echo 'XDG_SEAT DEFAULT=seat1 OVERRIDE=seat1' | sudo tee /etc/security/pam_env-seat1.conf
    sudo cp dist/systemd/greetd-seat1.service /etc/systemd/system/
    sudo systemctl enable --now greetd-seat1.service

The first greetd (`greetd.service`, `/etc/greetd/config.toml`) stays on
seat0 and VT 1. Check where the sessions went with `loginctl
list-sessions` (the SEAT column).

## Status

Tested here: the device filter (unit tests in `nande/src/seat.rs`) and a
session on seat0. Not tested: an actual second seat, since this machine has
one GPU; the greetd samples follow greetd 0.10's and pam_systemd's
documented behaviour. Reports from a two-seat setup are welcome.

## Remote seats

For a session from another computer instead of a second monitor, see
[REMOTE.md](REMOTE.md) (`nande --headless` over VNC inside ssh).
