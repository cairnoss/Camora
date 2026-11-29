use clap::Parser;

#[derive(Parser)]
#[command(
    version,
    about = "Publish an explicitly selected Camora source over SRT"
)]
struct Cli {
    #[arg(long)]
    server: String,
    #[command(flatten)]
    capture: camora_agent::Options,
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    camora_agent::run(cli.capture, cli.server)
}
