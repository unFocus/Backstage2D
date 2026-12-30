//! Following the desktop's light or dark preference.
//!
//! Plain GTK (no libadwaita) follows a dark preference through
//! `gtk-interface-color-scheme` (GTK 4.20+) or the older
//! `gtk-application-prefer-dark-theme`. KDE sets that for GTK apps; GNOME
//! only publishes `color-scheme` through the settings portal, so the editor
//! reads it there itself. On macOS it checks `AppleInterfaceStyle`, and on
//! Windows `AppsUseLightTheme`. See ADR 0001.

#[cfg(target_os = "linux")]
use gtk::gio;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
use gtk::glib;
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
use gtk::prelude::*;

#[cfg(target_os = "linux")]
const PORTAL_NAME: &str = "org.freedesktop.portal.Desktop";
#[cfg(target_os = "linux")]
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
#[cfg(target_os = "linux")]
const SETTINGS_IFACE: &str = "org.freedesktop.portal.Settings";
#[cfg(target_os = "linux")]
const NAMESPACE: &str = "org.freedesktop.appearance";
#[cfg(target_os = "linux")]
const KEY: &str = "color-scheme";
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
const COLOR_SCHEME_PROP: &str = "gtk-interface-color-scheme";

/// The portal's `color-scheme`: 0 no preference, 1 prefer dark, 2 prefer
/// light. Anything else is treated as no preference.
pub fn prefers_dark(color_scheme: u32) -> bool {
    color_scheme == 1
}

/// The `GtkInterfaceColorScheme` enum nick for a dark or default preference.
pub fn color_scheme_nick(dark: bool) -> &'static str {
    if dark { "dark" } else { "default" }
}

/// Whether `defaults read -g AppleInterfaceStyle` output asks for dark mode.
pub fn is_macos_dark(output: &str) -> bool {
    output.trim().eq_ignore_ascii_case("dark")
}

/// Whether `reg query … /v AppsUseLightTheme` output asks for dark mode
/// (`AppsUseLightTheme` `REG_DWORD` `0x0`).
pub fn is_windows_dark(output: &str) -> bool {
    output.lines().any(|line| {
        let mut parts = line.split_whitespace();
        let (Some(name), Some(kind), Some(raw)) = (parts.next(), parts.next(), parts.next()) else {
            return false;
        };
        if !name.eq_ignore_ascii_case("AppsUseLightTheme") || !kind.eq_ignore_ascii_case("REG_DWORD") {
            return false;
        }
        let parsed = match raw.strip_prefix("0x").or_else(|| raw.strip_prefix("0X")) {
            Some(hex) => u32::from_str_radix(hex, 16).ok(),
            None => raw.parse::<u32>().ok(),
        };
        parsed == Some(0)
    })
}

/// Applies the portal's preference now and whenever it changes. Without a
/// portal (a bare session) GTK's own default stays.
#[cfg(target_os = "linux")]
pub fn follow_system() {
    let Ok(proxy) = gio::DBusProxy::for_bus_sync(
        gio::BusType::Session,
        gio::DBusProxyFlags::DO_NOT_AUTO_START,
        None,
        PORTAL_NAME,
        PORTAL_PATH,
        SETTINGS_IFACE,
        None::<&gio::Cancellable>,
    ) else {
        return;
    };
    if let Some(scheme) = read_scheme(&proxy) {
        apply(scheme);
    }
    proxy.connect_local("g-signal", false, |args| {
        let signal = args[2].get::<String>().ok()?;
        let params = args[3].get::<glib::Variant>().ok()?;
        if signal == "SettingChanged" {
            let (namespace, key, value) = params.get::<(String, String, glib::Variant)>()?;
            if namespace == NAMESPACE && key == KEY {
                apply(value.get::<u32>()?);
            }
        }
        None
    });
    // The signal handler lives as long as the proxy, which is the app.
    std::mem::forget(proxy);
}

/// Applies macOS's `AppleInterfaceStyle` setting at startup.
#[cfg(target_os = "macos")]
pub fn follow_system() {
    let Ok(output) =
        std::process::Command::new("defaults").args(["read", "-g", "AppleInterfaceStyle"]).output()
    else {
        return;
    };
    if output.status.success()
        && is_macos_dark(&String::from_utf8_lossy(&output.stdout))
        && let Some(settings) = gtk::Settings::default()
    {
        apply_dark(&settings, true);
    }
}

/// Applies Windows's `AppsUseLightTheme` setting (`0` = dark) at startup.
#[cfg(windows)]
pub fn follow_system() {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let Ok(output) = std::process::Command::new("reg")
        .args([
            "query",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
            "/v",
            "AppsUseLightTheme",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
    else {
        return;
    };
    if output.status.success()
        && is_windows_dark(&String::from_utf8_lossy(&output.stdout))
        && let Some(settings) = gtk::Settings::default()
    {
        apply_dark(&settings, true);
        darken_title_bars();
    }
}

/// Makes the title bars Windows draws dark, which GTK leaves light: on every
/// window opened from now on, and on the main one, which is there already.
#[cfg(windows)]
fn darken_title_bars() {
    fn darken(windows: &gtk::gio::ListModel, at: u32, added: u32) {
        for window in (at..at + added).filter_map(|i| windows.item(i).and_downcast::<gtk::Window>()) {
            // Windows knows it once it's realized. It shows after that.
            window.connect_realize(|_| backstage_protocol::title_bar::set_dark_title_bars(true));
        }
    }
    let windows = gtk::Window::toplevels();
    darken(&windows, 0, windows.n_items());
    windows.connect_items_changed(|windows, at, _, added| darken(windows, at, added));
}

/// Keeps GTK's own default on platforms without portal, macOS, or Windows
/// appearance hooks.
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn follow_system() {}

/// `ReadOne` returns `(v)`; the older `Read` wraps the value once more.
#[cfg(target_os = "linux")]
fn read_scheme(proxy: &gio::DBusProxy) -> Option<u32> {
    let call = |method| {
        proxy
            .call_sync(
                method,
                Some(&(NAMESPACE, KEY).to_variant()),
                gio::DBusCallFlags::NONE,
                1000,
                None::<&gio::Cancellable>,
            )
            .ok()
    };
    if let Some(reply) = call("ReadOne") {
        return reply.child_value(0).as_variant()?.get::<u32>();
    }
    let reply = call("Read")?;
    reply.child_value(0).as_variant()?.as_variant()?.get::<u32>()
}

#[cfg(target_os = "linux")]
fn apply(scheme: u32) {
    if let Some(settings) = gtk::Settings::default() {
        apply_dark(&settings, prefers_dark(scheme));
    }
}

/// Prefers GTK 4.20+'s `gtk-interface-color-scheme` property at runtime
/// (without raising the `v4_14` Cargo feature), falling back to the
/// deprecated `gtk-application-prefer-dark-theme` on older GTK builds.
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
fn apply_dark(settings: &gtk::Settings, dark: bool) {
    if let Some(pspec) = settings.find_property(COLOR_SCHEME_PROP)
        && let Some(enum_class) = glib::EnumClass::with_type(pspec.value_type())
        && let Some(value) = enum_class.to_value_by_nick(color_scheme_nick(dark))
    {
        settings.set_property_from_value(COLOR_SCHEME_PROP, &value);
    } else {
        settings.set_gtk_application_prefer_dark_theme(dark);
    }
}

#[cfg(test)]
mod tests {
    use super::{color_scheme_nick, is_macos_dark, is_windows_dark, prefers_dark};

    #[test]
    fn only_prefer_dark_turns_dark() {
        assert!(!prefers_dark(0), "no preference");
        assert!(prefers_dark(1), "prefer dark");
        assert!(!prefers_dark(2), "prefer light");
        assert!(!prefers_dark(7), "unknown");
    }

    #[test]
    fn color_scheme_nick_maps_dark_and_default() {
        assert_eq!(color_scheme_nick(true), "dark");
        assert_eq!(color_scheme_nick(false), "default");
    }

    #[test]
    fn macos_dark_checks_apple_interface_style() {
        assert!(is_macos_dark("Dark\n"));
        assert!(is_macos_dark("dark"));
        assert!(!is_macos_dark(""));
        assert!(!is_macos_dark("Light\n"));
    }

    #[test]
    fn windows_dark_checks_apps_use_light_theme_dword() {
        let dark = "\r\nHKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize\r\n    AppsUseLightTheme    REG_DWORD    0x0\r\n\r\n";
        let light = "\r\nHKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize\r\n    AppsUseLightTheme    REG_DWORD    0x1\r\n\r\n";
        assert!(is_windows_dark(dark));
        assert!(is_windows_dark("    appsuselighttheme REG_DWORD 0X00000000"));
        assert!(is_windows_dark("    AppsUseLightTheme REG_DWORD 0"));
        assert!(!is_windows_dark(light));
        assert!(!is_windows_dark("    AppsUseLightTheme REG_DWORD 1"));
        assert!(!is_windows_dark("    SystemUsesLightTheme REG_DWORD 0x0"));
        assert!(!is_windows_dark("    AppsUseLightTheme REG_SZ 0x0"));
        assert!(!is_windows_dark(""));
    }
}
