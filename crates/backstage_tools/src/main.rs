#![forbid(unsafe_code)]

use backstage_tools::app::{App, PROJECT_ENV, Startup};
use backstage_tools::bundle;
use backstage_tools::cli::{self, Args};
use backstage_tools::direct_composition;
use backstage_tools::preferences::{DesktopEnv, Preferences};

fn main() {
    let mut argv = std::env::args().peekable();
    let program = argv.next().unwrap_or_else(|| "backstage_tools".into());
    let started_by = argv.peek().and_then(|arg| direct_composition::started_by(arg));
    if let Some(port) = started_by {
        argv.next();
        direct_composition::end_with(port);
    }
    let project = match cli::parse_args(argv) {
        Ok(Args::Run { project }) => project,
        Ok(Args::Help) => return println!("{}", cli::USAGE),
        Ok(Args::Version) => return println!("{}", cli::version()),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    let project = cli::startup_project(project, std::env::var_os(PROJECT_ENV).map(Into::into));
    let exe = std::env::current_exe().expect("cannot locate own executable");
    // Not a symlink to it: the stage, the player, and an app's files are beside
    // the real one. (On Windows this would give a `\\?\` path.)
    #[cfg(unix)]
    let exe = exe.canonicalize().unwrap_or(exe);
    if let Err(e) = bundle::relaunch(&exe) {
        eprintln!("Couldn't start again with the app's own GTK files: {e}");
    }
    if started_by.is_none() {
        let desktop = DesktopEnv::current();
        let native_title_bar = Preferences::load().resolved(desktop).uses_native_titlebar(desktop.platform);
        match direct_composition::relaunch(&exe, native_title_bar) {
            Ok(Some(code)) => std::process::exit(code),
            Ok(None) => {}
            Err(e) => eprintln!("Couldn't start again with Direct Composition on: {e}"),
        }
    }
    let (stage_binary, player_binary) = cli::companions(&exe);
    // GTK doesn't see our arguments: it would refuse a project path.
    gtk::glib::set_application_name("Backstage2D");
    relm4::RelmApp::new("org.backstage2d.Backstage2D").with_args(vec![program]).run::<App>(Startup {
        stage_binary,
        player_binary,
        project,
    });
}
