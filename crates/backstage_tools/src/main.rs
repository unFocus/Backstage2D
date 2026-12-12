use backstage_tools::app::{App, PROJECT_ENV, Startup};
use backstage_tools::cli::{self, Args};

fn main() {
    let mut argv = std::env::args();
    let program = argv.next().unwrap_or_else(|| "backstage_tools".into());
    let project = match cli::parse_args(argv) {
        Ok(Args::Run { project }) => project,
        Ok(Args::Help) => return println!("{}", cli::USAGE),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    let project = cli::startup_project(project, std::env::var_os(PROJECT_ENV).map(Into::into));
    let exe = std::env::current_exe().expect("cannot locate own executable");
    let stage_binary = cli::sibling_binary(&exe, "backstage_stage");
    let player_binary = cli::sibling_binary(&exe, "backstage_player");
    // GTK doesn't see our arguments: it would refuse a project path.
    gtk::glib::set_application_name("Backstage2D");
    relm4::RelmApp::new("dev.backstage2d.Tools").with_args(vec![program]).run::<App>(Startup {
        stage_binary,
        player_binary,
        project,
    });
}
