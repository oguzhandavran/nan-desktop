//! Multi-seat: which logind seat NaNDE runs on and which devices belong to it.
//!
//! libseat opens the session on the seat logind gave it (XDG_SEAT for the
//! session greetd or a unit started). smithay's GPU lookup, the udev monitor
//! and libinput's `udev_assign_seat` keep to that seat through the udev
//! property `ID_SEAT` (unset means seat0). The one way around that is
//! NANDE_DRM_DEVICE: a GPU named by hand is checked here so a session on
//! seat1 does not grab seat0's card (and the other way round).

use std::path::Path;

/// The seat to name to clients (wl_seat) before the session is open.
pub fn from_env() -> String {
    std::env::var("XDG_SEAT").ok().filter(|s| valid(s)).unwrap_or_else(|| "seat0".into())
}

/// logind seat names: "seat0" or "seat" + letters, digits, '-' and '_'.
pub fn valid(s: &str) -> bool {
    s.starts_with("seat") && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// A device's seat from its udev `ID_SEAT` (no tag: seat0).
pub fn device_seat(id_seat: Option<&str>) -> &str {
    match id_seat {
        Some(s) if !s.is_empty() => s,
        _ => "seat0",
    }
}

/// True when a device tagged `id_seat` belongs to `seat`.
pub fn on_seat(id_seat: Option<&str>, seat: &str) -> bool {
    device_seat(id_seat) == seat
}

/// Read a device node's `ID_SEAT` from udev. None when udev does not know
/// the node (then it counts as seat0, as libinput and smithay count it).
pub fn id_seat_of(node: &Path) -> std::io::Result<Option<String>> {
    use smithay::reexports::rustix::fs::stat;
    use smithay::reexports::udev::{Device, DeviceType};
    let st = stat(node).map_err(std::io::Error::from)?;
    let dev = Device::from_devnum(DeviceType::Character, st.st_rdev)?;
    Ok(dev.property_value("ID_SEAT").map(|v| v.to_string_lossy().into_owned()))
}

/// Check a GPU picked by NANDE_DRM_DEVICE against the session's seat.
pub fn check_gpu(node: &Path, seat: &str) -> Result<(), String> {
    let tag = id_seat_of(node).map_err(|e| format!("{}: {e}", node.display()))?;
    if on_seat(tag.as_deref(), seat) {
        Ok(())
    } else {
        Err(format!(
            "{} belongs to {}, this session runs on {seat} (unset NANDE_DRM_DEVICE or pick a GPU of {seat})",
            node.display(),
            device_seat(tag.as_deref())
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn untagged_devices_are_seat0() {
        assert!(on_seat(None, "seat0"));
        assert!(on_seat(Some(""), "seat0"));
        assert!(!on_seat(None, "seat1"));
    }

    #[test]
    fn tagged_devices_stay_on_their_seat() {
        assert!(on_seat(Some("seat1"), "seat1"));
        assert!(!on_seat(Some("seat1"), "seat0"));
        assert!(!on_seat(Some("seat0"), "seat-usb"));
        assert_eq!(device_seat(Some("seat-usb")), "seat-usb");
    }

    #[test]
    fn seat_names() {
        assert!(valid("seat0"));
        assert!(valid("seat-1_a"));
        assert!(!valid("seat0/../x"));
        assert!(!valid("tty1"));
        assert!(!valid(""));
    }

    #[test]
    fn a_node_udev_does_not_know_is_an_error_not_a_seat() {
        // /dev/null is a char device udev has no drm record for: either an
        // error or no tag, never another seat's tag
        if let Ok(tag) = id_seat_of(Path::new("/dev/null")) {
            assert!(on_seat(tag.as_deref(), "seat0"));
        }
        assert!(check_gpu(Path::new("/nonexistent/card9"), "seat0").is_err());
    }
}
