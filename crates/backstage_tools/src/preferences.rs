//! Editor-wide user preferences, persisted under the platform config folder
//! (`preferences.ron`).
//!
//! Unlike per-project `backstage_core::EditorPrefs` (grid snap, view mode,
//! hidden timeline keys), these belong to the user's editor installation:
//! whether to show a Windows/KDE-style top menu bar (and plain title bar)
//! instead of the header-bar layout, and (on macOS only, where the native OS
//! menu bar always exposes every menu) whether to also show the header bar's
//! hamburger menu button when the top menu bar is off, and the code editor
//! that game code opens in, and whether to look for new builds.

use crate::code_editor::{CodeEditor, EditorPicker};
use backstage_protocol::dirs::{self, Platform};
use gtk::{gdk, glib, prelude::*};
use serde::{Deserialize, Serialize};
use std::cell::{Cell, RefCell};
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;

const PREFS_FILE: &str = "preferences.ron";

/// Editor-wide user preferences, saved to `<config_dir>/preferences.ron`.
///
/// Fields are optional so unset values keep following the current platform
/// and desktop defaults until the user changes them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    /// Show the Windows/KDE-style top menu bar (with a plain title bar above
    /// it) instead of the header-bar layout.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub show_menu_bar: Option<bool>,
    /// macOS-only: show the hamburger menu button in the header bar when
    /// `show_menu_bar` is off. Defaults to `false` on macOS (which uses the
    /// native OS menu bar). Ignored on Linux and Windows, where the hamburger
    /// button is always shown whenever `show_menu_bar` is off.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub show_hamburger_menu: Option<bool>,
    /// What game code opens in. Asked for when it's first needed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code_editor: Option<CodeEditor>,
    /// Look for a newer build once a day (`update.rs`). Off until the user
    /// turns it on.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub check_for_updates: bool,
}

/// Platform and desktop environment facts that determine default menu layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DesktopEnv {
    pub platform: Platform,
    /// Whether an XDG desktop session is KDE Plasma.
    pub is_kde: bool,
}

impl DesktopEnv {
    pub fn current() -> Self {
        let platform = Platform::CURRENT;
        let is_kde = platform == Platform::Xdg
            && is_kde_desktop(
                std::env::var("XDG_CURRENT_DESKTOP").ok().as_deref(),
                std::env::var("DESKTOP_SESSION").ok().as_deref(),
            );
        Self { platform, is_kde }
    }
}

/// Concrete menu-layout choices resolved from [`Preferences`] and [`DesktopEnv`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedMenuPrefs {
    /// Whether the in-window top menu bar (Windows/KDE style) is shown.
    pub show_menu_bar: bool,
    /// Whether the hamburger menu button is enabled for header-bar mode.
    pub show_hamburger_menu: bool,
}

impl ResolvedMenuPrefs {
    /// Whether the header bar's hamburger menu button is actually visible now.
    pub fn hamburger_visible(self) -> bool {
        !self.show_menu_bar && self.show_hamburger_menu
    }

    /// Whether the window should use the OS's native title bar (`set_titlebar(None)`)
    /// at startup instead of GTK's CSD `HeaderBar`.
    ///
    /// On Windows and macOS, omitting a custom `HeaderBar` gives the native
    /// Win32 / Cocoa title bar. On Linux Wayland, GTK 4 always draws CSD
    /// anyway, so keeping our `HeaderBar` (emptied of buttons in menu-bar
    /// mode) looks identical and toggles live without restarting.
    pub fn uses_native_titlebar(self, platform: Platform) -> bool {
        self.show_menu_bar && matches!(platform, Platform::Windows | Platform::Macos)
    }

    /// Whether switching between native title bar and CSD `HeaderBar` requires
    /// restarting the editor on `platform`.
    pub fn needs_restart_for_titlebar(self, platform: Platform, started_native_titlebar: bool) -> bool {
        self.uses_native_titlebar(platform) != started_native_titlebar
    }
}

/// Whether `XDG_CURRENT_DESKTOP` (colon-separated list per FreeDesktop spec)
/// or fallback `DESKTOP_SESSION` indicates a KDE Plasma session.
pub fn is_kde_desktop(current_desktop: Option<&str>, desktop_session: Option<&str>) -> bool {
    if let Some(desktop) = current_desktop.map(str::trim).filter(|s| !s.is_empty()) {
        return desktop.split(':').any(|token| token.trim().eq_ignore_ascii_case("KDE"));
    }
    desktop_session.is_some_and(|session| {
        let lower = session.to_ascii_lowercase();
        lower.contains("kde") || lower.contains("plasma")
    })
}

/// Default value for [`Preferences::show_menu_bar`]: on for Windows and KDE,
/// off for macOS (which uses the OS menu bar) and GNOME / other Linux desktops.
pub fn default_show_menu_bar(env: DesktopEnv) -> bool {
    match env.platform {
        Platform::Windows => true,
        Platform::Xdg => env.is_kde,
        Platform::Macos => false,
    }
}

/// Whether `env` exposes the "Show hamburger menu button" preference.
///
/// Only macOS has an always-present native OS menu bar; on Linux and Windows
/// the header bar's hamburger button is the only menu entry point (including
/// Preferences) when the top menu bar is off, so it is always shown there and
/// not configurable.
pub fn has_hamburger_option(env: DesktopEnv) -> bool {
    matches!(env.platform, Platform::Macos)
}

/// Default value for [`Preferences::show_hamburger_menu`] in header-bar mode:
/// off on macOS (where the OS menu bar already exposes every menu) and always
/// on elsewhere.
pub fn default_show_hamburger_menu(env: DesktopEnv) -> bool {
    !has_hamburger_option(env)
}

impl Preferences {
    /// Where `preferences.ron` lives on this platform.
    pub fn path() -> io::Result<PathBuf> {
        Ok(dirs::config_dir()?.join(PREFS_FILE))
    }

    /// Loads preferences from the platform config path, falling back to
    /// defaults when missing or unreadable.
    pub fn load() -> Self {
        match Self::path() {
            Ok(path) => Self::load_from(&path),
            Err(_) => Self::default(),
        }
    }

    /// Loads preferences from `path`. A missing file yields defaults; a
    /// malformed file logs to stderr and falls back to defaults.
    pub fn load_from(path: &Path) -> Self {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Self::default(),
            Err(e) => {
                eprintln!("preferences: could not read {}: {e}", path.display());
                return Self::default();
            }
        };
        match ron::from_str(&text) {
            Ok(prefs) => prefs,
            Err(e) => {
                eprintln!("preferences: could not parse {}: {e}", path.display());
                Self::default()
            }
        }
    }

    /// Saves preferences to the platform config path.
    pub fn save(&self) -> io::Result<()> {
        let path = Self::path()?;
        self.save_to(&path)
    }

    /// Saves preferences atomically to `path` (canonical LF RON).
    pub fn save_to(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let pretty = ron::ser::PrettyConfig::new().struct_names(false).new_line("\n".to_owned());
        let mut text = ron::ser::to_string_pretty(self, pretty).map_err(io::Error::other)?;
        text.push('\n');
        let tmp = path.with_extension("ron.tmp");
        let mut file = File::create(&tmp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        fs::rename(&tmp, path)
    }

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Resolves unset fields against `env`'s platform and desktop defaults.
    ///
    /// On platforms without the hamburger option (Linux and Windows),
    /// `show_hamburger_menu` always resolves to `true` even if a saved file
    /// contains `Some(false)`, so disabling the top menu bar can never leave
    /// the user without a way to reach Preferences or the menus.
    pub fn resolved(&self, env: DesktopEnv) -> ResolvedMenuPrefs {
        let show_menu_bar = self.show_menu_bar.unwrap_or_else(|| default_show_menu_bar(env));
        let show_hamburger_menu = if has_hamburger_option(env) {
            self.show_hamburger_menu.unwrap_or_else(|| default_show_hamburger_menu(env))
        } else {
            true
        };
        ResolvedMenuPrefs { show_menu_bar, show_hamburger_menu }
    }

    /// Returns a copy with `show_menu_bar` set, or `None` if it already
    /// resolves to `on` and is already stored as `Some(on)` (or matches
    /// when toggling from default).
    pub fn with_menu_bar(&self, env: DesktopEnv, on: bool) -> Option<Self> {
        if self.resolved(env).show_menu_bar == on {
            return None;
        }
        let mut next = self.clone();
        next.show_menu_bar = Some(on);
        Some(next)
    }

    /// Returns a copy with `show_hamburger_menu` set, or `None` if `env` does
    /// not expose the option (non-macOS) or it already resolves to `on`.
    pub fn with_hamburger_menu(&self, env: DesktopEnv, on: bool) -> Option<Self> {
        if !has_hamburger_option(env) || self.resolved(env).show_hamburger_menu == on {
            return None;
        }
        let mut next = self.clone();
        next.show_hamburger_menu = Some(on);
        Some(next)
    }

    /// Returns a copy with `code_editor` set, or `None` if it's that already.
    pub fn with_code_editor(&self, editor: Option<CodeEditor>) -> Option<Self> {
        (self.code_editor != editor).then(|| Self { code_editor: editor, ..self.clone() })
    }

    /// Returns a copy with `check_for_updates` set, or `None` if it's that
    /// already.
    pub fn with_update_check(&self, on: bool) -> Option<Self> {
        (self.check_for_updates != on).then(|| Self { check_for_updates: on, ..self.clone() })
    }

    /// Resets all preferences to platform/desktop defaults, or `None` if
    /// already at defaults.
    pub fn reset(&self) -> Option<Self> {
        if self.is_default() { None } else { Some(Self::default()) }
    }
}

/// Live handle to the Preferences window, kept so opening Preferences again
/// presents the existing window instead of spawning duplicates.
pub struct PreferencesDialog {
    window: gtk::Window,
    menu_bar_switch: gtk::Switch,
    hamburger: Option<(gtk::Box, gtk::Switch)>,
    restart_note: gtk::Label,
    code_editor: EditorPicker,
    /// In builds that can check.
    updates_switch: Option<gtk::Switch>,
    reset_button: gtk::Button,
    env: DesktopEnv,
    started_native_titlebar: bool,
    current: Rc<RefCell<Preferences>>,
    syncing: Rc<Cell<bool>>,
}

impl PreferencesDialog {
    pub fn new(
        parent: &gtk::ApplicationWindow,
        initial: &Preferences,
        env: DesktopEnv,
        started_native_titlebar: bool,
        on_change: impl Fn(Preferences) + 'static,
    ) -> Self {
        let window = gtk::Window::builder()
            .title("Preferences")
            .transient_for(parent)
            .destroy_with_parent(true)
            .hide_on_close(true)
            .resizable(false)
            .default_width(480)
            .build();

        let keys = gtk::EventControllerKey::new();
        let win = window.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key == gdk::Key::Escape {
                win.close();
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        window.add_controller(keys);

        let root = gtk::Box::new(gtk::Orientation::Vertical, 16);
        root.set_margin_top(18);
        root.set_margin_bottom(18);
        root.set_margin_start(18);
        root.set_margin_end(18);

        let heading = gtk::Label::new(Some("Window & Menus"));
        heading.set_halign(gtk::Align::Start);
        heading.add_css_class("heading");
        root.append(&heading);

        let (menu_bar_row, menu_bar_switch) = toggle_row(
            "Show top menu bar",
            "Show a File / Edit / View / Help bar with a plain title bar instead of the header bar layout.",
        );
        root.append(&menu_bar_row);

        let hamburger = has_hamburger_option(env).then(|| {
            let (hamburger_row, hamburger_switch) = toggle_row(
                "Show hamburger menu button",
                "When the top menu bar is off, show the menu button in the header bar alongside the macOS menu bar.",
            );
            root.append(&hamburger_row);
            (hamburger_row, hamburger_switch)
        });

        let restart_note = gtk::Label::new(Some(
            "Restart Backstage2D to switch between the native title bar and the header bar.",
        ));
        restart_note.set_halign(gtk::Align::Start);
        restart_note.set_wrap(true);
        restart_note.set_xalign(0.0);
        restart_note.add_css_class("dim-label");
        restart_note.set_visible(false);
        root.append(&restart_note);

        let on_change: Rc<dyn Fn(Preferences)> = Rc::new(on_change);
        let current = Rc::new(RefCell::new(initial.clone()));
        let heading = gtk::Label::new(Some("Game Code"));
        heading.set_halign(gtk::Align::Start);
        heading.add_css_class("heading");
        root.append(&heading);
        let editor_label = gtk::Label::new(Some("Code editor"));
        editor_label.set_hexpand(true);
        editor_label.set_xalign(0.0);
        editor_label.set_valign(gtk::Align::Start);
        editor_label.set_margin_top(6);
        let code_editor = {
            let (current, on_change) = (current.clone(), on_change.clone());
            EditorPicker::new(true, move |editor| {
                let next = current.borrow().with_code_editor(editor);
                if let Some(next) = next {
                    *current.borrow_mut() = next.clone();
                    on_change(next);
                }
            })
        };
        code_editor.widget().set_size_request(260, -1);
        let editor_row = gtk::Box::new(gtk::Orientation::Horizontal, 16);
        editor_row.append(&editor_label);
        editor_row.append(code_editor.widget());
        root.append(&editor_row);

        let syncing = Rc::new(Cell::new(false));
        let updates_switch = crate::update::available().then(|| {
            let heading = gtk::Label::new(Some("Updates"));
            heading.set_halign(gtk::Align::Start);
            heading.add_css_class("heading");
            root.append(&heading);
            let (row, switch) = toggle_row(
                "Look for new builds",
                "Once a day, ask backstage2d.org for the newest version, and say so if it's newer than this one.",
            );
            root.append(&row);
            let (current, syncing, on_change) = (current.clone(), syncing.clone(), on_change.clone());
            switch.connect_state_set(move |_, active| {
                if syncing.get() {
                    return glib::Propagation::Proceed;
                }
                let next = current.borrow().with_update_check(active);
                if let Some(next) = next {
                    *current.borrow_mut() = next.clone();
                    on_change(next);
                }
                glib::Propagation::Proceed
            });
            switch
        });

        let footer = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        footer.set_margin_top(6);
        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_hexpand(true);
        footer.append(&spacer);

        let reset_button = gtk::Button::with_label("Reset to Defaults");
        footer.append(&reset_button);
        root.append(&footer);

        window.set_child(Some(&root));

        {
            let current = current.clone();
            let syncing = syncing.clone();
            let on_change = on_change.clone();
            menu_bar_switch.connect_state_set(move |_, active| {
                if syncing.get() {
                    return glib::Propagation::Proceed;
                }
                let next = current.borrow().with_menu_bar(env, active);
                if let Some(next) = next {
                    *current.borrow_mut() = next.clone();
                    on_change(next);
                }
                glib::Propagation::Proceed
            });
        }
        if let Some((_, hamburger_switch)) = &hamburger {
            let current = current.clone();
            let syncing = syncing.clone();
            let on_change = on_change.clone();
            hamburger_switch.connect_state_set(move |_, active| {
                if syncing.get() {
                    return glib::Propagation::Proceed;
                }
                let next = current.borrow().with_hamburger_menu(env, active);
                if let Some(next) = next {
                    *current.borrow_mut() = next.clone();
                    on_change(next);
                }
                glib::Propagation::Proceed
            });
        }
        {
            let current = current.clone();
            let on_change = on_change.clone();
            reset_button.connect_clicked(move |_| {
                let next = current.borrow().reset();
                if let Some(next) = next {
                    *current.borrow_mut() = next.clone();
                    on_change(next);
                }
            });
        }

        let dialog = Self {
            window,
            menu_bar_switch,
            hamburger,
            restart_note,
            code_editor,
            updates_switch,
            reset_button,
            env,
            started_native_titlebar,
            current,
            syncing,
        };
        dialog.sync(initial);
        dialog
    }

    pub fn window(&self) -> &gtk::Window {
        &self.window
    }

    pub fn present(&self) {
        // One may have been installed since.
        self.code_editor.look(self.current.borrow().code_editor.as_ref());
        self.window.present();
    }

    /// Updates the widgets to reflect `prefs` without triggering change callbacks.
    pub fn sync(&self, prefs: &Preferences) {
        *self.current.borrow_mut() = prefs.clone();
        let resolved = prefs.resolved(self.env);
        self.syncing.set(true);
        self.menu_bar_switch.set_active(resolved.show_menu_bar);
        self.menu_bar_switch.set_state(resolved.show_menu_bar);
        if let Some((_, switch)) = &self.hamburger {
            switch.set_active(resolved.show_hamburger_menu);
            switch.set_state(resolved.show_hamburger_menu);
        }
        if let Some(switch) = &self.updates_switch {
            switch.set_active(prefs.check_for_updates);
            switch.set_state(prefs.check_for_updates);
        }
        self.syncing.set(false);
        if let Some((row, _)) = &self.hamburger {
            row.set_sensitive(!resolved.show_menu_bar);
        }
        self.restart_note.set_visible(
            resolved.needs_restart_for_titlebar(self.env.platform, self.started_native_titlebar),
        );
        self.code_editor.set(prefs.code_editor.as_ref());
        self.reset_button.set_sensitive(!prefs.is_default());
    }
}

fn toggle_row(title: &str, subtitle: &str) -> (gtk::Box, gtk::Switch) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    let labels = gtk::Box::new(gtk::Orientation::Vertical, 2);
    labels.set_hexpand(true);

    let name = gtk::Label::new(Some(title));
    name.set_halign(gtk::Align::Start);
    name.set_xalign(0.0);
    labels.append(&name);

    let desc = gtk::Label::new(Some(subtitle));
    desc.set_halign(gtk::Align::Start);
    desc.set_wrap(true);
    desc.set_xalign(0.0);
    desc.add_css_class("dim-label");
    desc.add_css_class("caption");
    labels.append(&desc);

    let switch = gtk::Switch::new();
    switch.set_valign(gtk::Align::Center);

    row.append(&labels);
    row.append(&switch);
    (row, switch)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINUX_KDE: DesktopEnv = DesktopEnv { platform: Platform::Xdg, is_kde: true };
    const LINUX_GNOME: DesktopEnv = DesktopEnv { platform: Platform::Xdg, is_kde: false };
    const WINDOWS: DesktopEnv = DesktopEnv { platform: Platform::Windows, is_kde: false };
    const MACOS: DesktopEnv = DesktopEnv { platform: Platform::Macos, is_kde: false };

    #[test]
    fn kde_detection_reads_xdg_current_desktop_and_fallback_session() {
        assert!(is_kde_desktop(Some("KDE"), None));
        assert!(is_kde_desktop(Some("kde"), None));
        assert!(is_kde_desktop(Some("KDE:Wayland"), None));
        assert!(is_kde_desktop(Some("foo:KDE"), None));
        assert!(!is_kde_desktop(Some("GNOME"), Some("plasma")), "XDG_CURRENT_DESKTOP wins when set");
        assert!(!is_kde_desktop(Some("ubuntu:GNOME"), None));
        assert!(!is_kde_desktop(Some("sway"), None));
        assert!(is_kde_desktop(None, Some("plasma")));
        assert!(is_kde_desktop(Some(""), Some("plasmawayland")));
        assert!(is_kde_desktop(None, Some("KDE")));
        assert!(!is_kde_desktop(None, Some("gnome")));
        assert!(!is_kde_desktop(None, None));
    }

    #[test]
    fn defaults_match_each_platform_and_desktop() {
        let prefs = Preferences::default();

        let kde = prefs.resolved(LINUX_KDE);
        assert!(kde.show_menu_bar);
        assert!(kde.show_hamburger_menu);
        assert!(!kde.hamburger_visible(), "hidden while top menu bar is shown");

        let win = prefs.resolved(WINDOWS);
        assert!(win.show_menu_bar);
        assert!(win.show_hamburger_menu);
        assert!(!win.hamburger_visible());

        let gnome = prefs.resolved(LINUX_GNOME);
        assert!(!gnome.show_menu_bar);
        assert!(gnome.show_hamburger_menu);
        assert!(gnome.hamburger_visible());

        let mac = prefs.resolved(MACOS);
        assert!(!mac.show_menu_bar);
        assert!(!mac.show_hamburger_menu);
        assert!(!mac.hamburger_visible());
    }

    #[test]
    fn hamburger_option_is_macos_only_and_forced_on_elsewhere() {
        assert!(has_hamburger_option(MACOS));
        assert!(!has_hamburger_option(LINUX_KDE));
        assert!(!has_hamburger_option(LINUX_GNOME));
        assert!(!has_hamburger_option(WINDOWS));

        // Even if preferences.ron has show_hamburger_menu: Some(false),
        // Linux and Windows always show the hamburger button when the top
        // menu bar is off so menus and Preferences remain reachable.
        let saved = Preferences {
            show_menu_bar: Some(false),
            show_hamburger_menu: Some(false),
            ..Default::default()
        };
        for env in [LINUX_KDE, LINUX_GNOME, WINDOWS] {
            let resolved = saved.resolved(env);
            assert!(!resolved.show_menu_bar);
            assert!(resolved.show_hamburger_menu);
            assert!(resolved.hamburger_visible());
            assert_eq!(saved.with_hamburger_menu(env, false), None);
            assert_eq!(saved.with_hamburger_menu(env, true), None);
        }

        // Disabling the top menu bar on KDE/Windows from defaults shows the
        // hamburger button immediately.
        for env in [LINUX_KDE, WINDOWS] {
            let off = Preferences::default().with_menu_bar(env, false).unwrap();
            assert!(off.resolved(env).hamburger_visible());
        }
    }

    #[test]
    fn macos_can_enable_hamburger_in_header_bar_mode() {
        let prefs = Preferences::default().with_hamburger_menu(MACOS, true).unwrap();
        let resolved = prefs.resolved(MACOS);
        assert!(!resolved.show_menu_bar);
        assert!(resolved.show_hamburger_menu);
        assert!(resolved.hamburger_visible());
    }

    #[test]
    fn toggling_menu_bar_preserves_hamburger_preference_on_macos() {
        let prefs =
            Preferences { show_menu_bar: Some(false), show_hamburger_menu: Some(true), ..Default::default() };
        let with_bar = prefs.with_menu_bar(MACOS, true).unwrap();
        assert_eq!(with_bar.show_hamburger_menu, Some(true));
        assert!(!with_bar.resolved(MACOS).hamburger_visible());

        let back = with_bar.with_menu_bar(MACOS, false).unwrap();
        assert!(back.resolved(MACOS).hamburger_visible(), "kept on");
    }

    #[test]
    fn no_op_edits_return_none() {
        let prefs = Preferences::default();
        assert_eq!(prefs.with_menu_bar(LINUX_KDE, true), None);
        assert_eq!(prefs.with_menu_bar(LINUX_GNOME, false), None);
        assert_eq!(prefs.with_hamburger_menu(MACOS, false), None);
        assert_eq!(prefs.reset(), None);

        let changed = prefs.with_menu_bar(LINUX_KDE, false).unwrap();
        assert_eq!(changed.reset(), Some(Preferences::default()));

        let chosen = prefs.with_code_editor(Some(CodeEditor::System)).unwrap();
        assert_eq!(chosen.with_code_editor(Some(CodeEditor::System)), None);
        assert_eq!(chosen.with_code_editor(None), Some(prefs));
    }

    #[test]
    fn native_titlebar_and_restart_rules_differ_by_platform() {
        let on = ResolvedMenuPrefs { show_menu_bar: true, show_hamburger_menu: true };
        let off = ResolvedMenuPrefs { show_menu_bar: false, show_hamburger_menu: true };

        // Wayland always uses CSD HeaderBar, so toggling never requires restart.
        assert!(!on.uses_native_titlebar(Platform::Xdg));
        assert!(!off.uses_native_titlebar(Platform::Xdg));
        assert!(!on.needs_restart_for_titlebar(Platform::Xdg, false));
        assert!(!off.needs_restart_for_titlebar(Platform::Xdg, false));

        // Windows and macOS use native OS title bars when menu bar is on at startup.
        for platform in [Platform::Windows, Platform::Macos] {
            assert!(on.uses_native_titlebar(platform));
            assert!(!off.uses_native_titlebar(platform));
            assert!(!on.needs_restart_for_titlebar(platform, true));
            assert!(off.needs_restart_for_titlebar(platform, true));
            assert!(on.needs_restart_for_titlebar(platform, false));
            assert!(!off.needs_restart_for_titlebar(platform, false));
        }
    }

    #[test]
    fn save_and_load_round_trip_and_missing_or_corrupt_falls_back() {
        let mut rnd = [0u8; 6];
        getrandom::fill(&mut rnd).unwrap();
        let hex: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
        let dir = std::env::temp_dir().join(format!("bs2d-prefs-test-{hex}"));
        let path = dir.join("preferences.ron");

        // Missing file -> defaults.
        assert_eq!(Preferences::load_from(&path), Preferences::default());

        // Round-trip non-default values.
        let prefs = Preferences {
            show_menu_bar: Some(true),
            show_hamburger_menu: Some(false),
            code_editor: Some(CodeEditor::Command("ed '{file}'".into())),
            check_for_updates: true,
        };
        prefs.save_to(&path).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains('\r'), "canonical LF line endings");
        assert_eq!(Preferences::load_from(&path), prefs);

        // Corrupt file -> defaults (doesn't panic or fail).
        fs::write(&path, "not valid ron {{{").unwrap();
        assert_eq!(Preferences::load_from(&path), Preferences::default());

        let _ = fs::remove_dir_all(&dir);
    }
}
