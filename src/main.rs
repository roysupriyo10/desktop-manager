use clap::{CommandFactory, Parser};
use desktop_manager::cli::{run, Cli};

fn main() -> anyhow::Result<()> {
    clap_complete::CompleteEnv::with_factory(Cli::command).complete();
    run(Cli::parse())
}
