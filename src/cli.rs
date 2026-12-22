//! Command-line interface.

use std::{io::Write, path::PathBuf};

use anyhow::{Context, bail};
use canary_lite::{
    config::BaseUrl,
    db::{Db, RevokeOutcome, TokenSummary},
    token::{Note, Secret},
};
use clap::{Args, Parser, Subcommand};
use jiff::Timestamp;

/// A minimal self-hosted canary token server.
#[derive(Debug, Parser)]
#[command(version)]
pub struct Cli {
    /// Path to the SQLite database, created if missing
    #[arg(long, env = "DATABASE_PATH", default_value = "canary.db")]
    database: PathBuf,

    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Create a token and print its URL
    Create {
        /// Where you are planting the token
        #[arg(long)]
        note: Note,
        #[command(flatten)]
        url: UrlArgs,
    },
    /// List all tokens, including revoked ones
    List {
        #[command(flatten)]
        url: UrlArgs,
    },
    /// Stop a token from recording hits and sending alerts
    Revoke {
        /// Token ID, as shown by `list`
        id: i64,
    },
}

#[derive(Debug, Args)]
struct UrlArgs {
    /// Public address of the server, such as https://example.com
    #[arg(long, env = "BASE_URL")]
    base_url: BaseUrl,
}

/// Runs one command, writing its output to `out`.
pub async fn run(cli: Cli, out: &mut impl Write) -> anyhow::Result<()> {
    let db = Db::open(&cli.database)
        .await
        .with_context(|| format!("could not open database {}", cli.database.display()))?;
    let now = Timestamp::now().as_second();

    match cli.command {
        Command::Create { note, url } => {
            let secret = Secret::generate().context("could not generate a secret")?;
            let id = db.create_token(&secret, &note, now).await?;
            writeln!(out, "Created token {id}")?;
            writeln!(out, "{}", url.base_url.token_url(&secret))?;
        }
        Command::List { url } => print_tokens(out, &db.list_tokens().await?, &url.base_url)?,
        Command::Revoke { id } => match db.revoke_token(id, now).await? {
            RevokeOutcome::Revoked => writeln!(out, "Revoked token {id}")?,
            RevokeOutcome::AlreadyRevoked => writeln!(out, "Token {id} was already revoked")?,
            RevokeOutcome::NotFound => bail!("there is no token with ID {id}"),
        },
    }
    Ok(())
}

fn print_tokens(
    out: &mut impl Write,
    tokens: &[TokenSummary],
    base_url: &BaseUrl,
) -> anyhow::Result<()> {
    if tokens.is_empty() {
        writeln!(out, "No tokens yet")?;
        return Ok(());
    }
    for token in tokens {
        let status = match token.revoked_at {
            Some(at) => format!("revoked {}", format_time(at)?),
            None => "active".to_owned(),
        };
        let last_hit = match token.last_hit_at {
            Some(at) => format_time(at)?,
            None => "never".to_owned(),
        };
        writeln!(out, "#{} {}", token.id, token.note)?;
        writeln!(out, "  url       {}", base_url.token_url(&token.secret))?;
        writeln!(out, "  status    {status}")?;
        writeln!(out, "  created   {}", format_time(token.created_at)?)?;
        writeln!(
            out,
            "  hits      {} stored, {} over the storage limit",
            token.stored_hits, token.overflow_total
        )?;
        writeln!(out, "  last hit  {last_hit}")?;
    }
    Ok(())
}

fn format_time(unix_seconds: i64) -> anyhow::Result<String> {
    let time = Timestamp::from_second(unix_seconds)?;
    Ok(time.strftime("%Y-%m-%d %H:%M:%S UTC").to_string())
}
