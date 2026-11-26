//! rookrt, the RookLang runtime's command line: it starts runs of a playbook's compiled program,
//! moves them on from a code agent's hooks, takes the agent's answers, and shows, forks, compares
//! and debugs runs, all from the event log each run keeps.

mod app;
mod cli;
mod hook;
mod tokens;

use app::App;
use clap::Parser;
use std::io::Write;
use std::process::ExitCode;

fn main() -> ExitCode {
    let cli = cli::Cli::parse();
    let app = App::new(cli.state_dir.clone());
    match app.run(cli) {
        Ok(text) => {
            // A closed stdout leaves nothing to tell.
            let _ = std::io::stdout().write_all(text.as_bytes());
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("rookrt: {error}");
            ExitCode::FAILURE
        }
    }
}
