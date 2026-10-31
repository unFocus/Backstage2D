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
    let stage_binary =
        std::env::current_exe().expect("cannot locate own executable").with_file_name("backstage_stage");
    // GTK doesn't see our arguments: it would refuse a project path.
    relm4::RelmApp::new("dev.backstage2d.Tools")
        .with_args(vec![program])
        .run::<App>(Startup { stage_binary, project });
}
