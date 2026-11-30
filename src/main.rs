use clap::Parser;

fn main() {
    let cli = ripplediff::Cli::parse();
    std::process::exit(ripplediff::run(cli));
}
