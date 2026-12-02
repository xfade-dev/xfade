use clap::Parser;

mod args;
mod commands;
mod daemon;
mod tui;

pub(crate) use commands::parse_since;

fn main() {
    let cli = args::Cli::parse();
    if let Err(e) = commands::dispatch::run(cli) {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests;
