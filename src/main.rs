mod cli;
mod demo;

use clap::Parser;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = cli::Cli::parse();
    cli::run(cli, &mut std::io::stdout()).await
}
