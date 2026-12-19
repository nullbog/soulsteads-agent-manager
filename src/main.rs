mod node;
use anyhow::{Result, ensure};
use clap::{Parser, Subcommand};
use std::{io::Read, path::PathBuf};

#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    /// Read a single request on stdin, using only local grants.
    Node { config: PathBuf },
}
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Node { config } => {
            let mut bytes = Vec::new();
            std::io::stdin().take(4097).read_to_end(&mut bytes)?;
            ensure!(bytes.len() <= 4096, "request too large");
            let request =
                serde_json::from_slice(&bytes).map_err(|_| anyhow::anyhow!("invalid request"))?;
            let response = node::dispatch(&config, request).await?;
            println!("{}", serde_json::to_string(&response)?);
        }
    }
    Ok(())
}
