//! What to do when Linux gives the program no desktop to open its window on.
//! SDL only says "No available video device" then, or something about EGL.

/// `error` from SDL, with advice for the user if there was no desktop to use.
/// `driver` is the video driver that SDL chose, if it got that far.
pub fn with_desktop_help(error: String, driver: Option<&str>) -> String {
    // Without a desktop, SDL may still choose a driver such as "KMSDRM" or
    // "offscreen", and fail later
    if !cfg!(target_os = "linux") || matches!(driver, Some("x11" | "wayland")) {
        return error;
    }
    let var = |name| std::env::var(name).ok().filter(|value| !value.is_empty());
    let drivers: Vec<_> = sdl2::video::drivers().collect();
    let help = help_text(
        var("DISPLAY").as_deref(),
        var("WAYLAND_DISPLAY").as_deref(),
        &drivers.join(", "),
    );
    format!("{error}\n{help}")
}

fn help_text(x11: Option<&str>, wayland: Option<&str>, drivers: &str) -> String {
    if x11.is_none() && wayland.is_none() {
        return "No desktop was found: neither DISPLAY nor WAYLAND_DISPLAY is set.\n\
                Start hemu from a terminal on the desktop, not over SSH, from a text console or with sudo."
            .to_string();
    }
    format!(
        "The desktop could not be reached (DISPLAY={}, WAYLAND_DISPLAY={}).\n\
         Start hemu as the user who is logged in to the desktop, without sudo.\n\
         The installed SDL2 must also support the desktop, with x11 or wayland. It has: {drivers}.",
        x11.unwrap_or("not set"),
        wayland.unwrap_or("not set"),
    )
}

#[cfg(test)]
mod tests {
    use super::{help_text, with_desktop_help};

    #[test]
    fn says_when_there_is_no_desktop() {
        let help = help_text(None, None, "x11, wayland");
        assert!(help.contains("No desktop was found"), "{help}");
    }

    #[test]
    fn shows_which_desktop_could_not_be_reached() {
        let help = help_text(Some(":0"), None, "KMSDRM, dummy");
        assert!(
            help.contains("DISPLAY=:0, WAYLAND_DISPLAY=not set"),
            "{help}"
        );
        assert!(help.contains("It has: KMSDRM, dummy."), "{help}");
    }

    #[test]
    fn leaves_errors_from_a_desktop_alone() {
        let error = "Failed loading libGL.so.1".to_string();
        assert_eq!(with_desktop_help(error.clone(), Some("x11")), error);
    }
}
