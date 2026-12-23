//! Command-line interface.

use std::{
    io::{IsTerminal, Write, stdout},
    net::SocketAddr,
    path::PathBuf,
};

use anyhow::{Context, bail};
use canary_lite::{
    alert::{self, discord::Webhook},
    config::BaseUrl,
    db::{Db, RevokeOutcome, TokenSummary},
    docx, retention, server,
    token::{Note, Secret, TokenKind},
    visitor::Visitor,
};
use clap::{Args, Parser, Subcommand};
use ipnet::IpNet;
use jiff::Timestamp;
use tokio::net::TcpListener;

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
    /// Replay a simulated incident offline, without opening the configured database
    Demo {
        /// Print the incident transcript instead of starting the interactive display
        #[arg(long)]
        plain: bool,
    },
    /// Run the web server
    Serve {
        /// Address and port to listen on
        #[arg(long, env = "BIND_ADDRESS", default_value = "127.0.0.1:8080")]
        bind: SocketAddr,
        /// Comma-separated proxy ranges allowed to set X-Forwarded-For, such as 10.0.0.0/8
        #[arg(long, env = "TRUSTED_PROXIES", value_delimiter = ',')]
        trusted_proxies: Vec<IpNet>,
        /// Delete hits after this many days
        #[arg(long, env = "HIT_RETENTION_DAYS", default_value_t = 90,
              value_parser = clap::value_parser!(u32).range(1..))]
        hit_retention_days: u32,
    },
    /// Create a token and print its URL
    Create {
        /// Where you are planting the token
        #[arg(long)]
        note: Note,
        /// Write a Word document that triggers the token when opened to standard output
        #[arg(long)]
        docx: bool,
        #[command(flatten)]
        url: UrlArgs,
    },
    /// List all tokens, including revoked ones
    List {
        #[command(flatten)]
        url: UrlArgs,
    },
    /// Show all stored visits to a token, newest first
    Hits {
        /// Token ID, as shown by `list`
        id: i64,
    },
    /// Stop a token from recording hits and sending alerts
    Revoke {
        /// Token ID, as shown by `list`
        id: i64,
    },
    /// Send a test message to the Discord webhook
    TestAlert,
}

#[derive(Debug, Args)]
struct UrlArgs {
    /// Public address of the server, such as https://example.com
    #[arg(long, env = "BASE_URL")]
    base_url: BaseUrl,
}

/// Runs one command, writing its output to `out`.
pub async fn run(cli: Cli, out: &mut impl Write) -> anyhow::Result<()> {
    let db = if matches!(cli.command, Command::Demo { .. }) {
        Db::in_memory().await?
    } else {
        Db::open(&cli.database)
            .await
            .with_context(|| format!("could not open database {}", cli.database.display()))?
    };
    let now = Timestamp::now().as_second();

    match cli.command {
        Command::Demo { plain } => crate::demo::run(out, &db, plain).await?,
        Command::Serve {
            bind,
            trusted_proxies,
            hit_retention_days,
        } => {
            // The level is fixed on purpose: the debug and trace output of the
            // HTTP libraries can include request paths, which contain secrets.
            tracing_subscriber::fmt()
                .with_max_level(tracing::Level::INFO)
                .init();
            let webhook = Webhook::from_env()?;
            let listener = TcpListener::bind(bind)
                .await
                .with_context(|| format!("could not listen on {bind}"))?;
            tracing::info!("listening on {}", listener.local_addr()?);
            // `select!` runs all three in this task, so if the alert worker ever
            // panicked the whole server would stop rather than go silent.
            tokio::select! {
                result = server::serve(listener, db.clone(), trusted_proxies) => result?,
                never = alert::run(db.clone(), webhook) => never,
                never = retention::run(db, hit_retention_days) => never,
            }
        }
        Command::Create { note, docx, url } => {
            if docx && stdout().is_terminal() {
                bail!("--docx writes a file, so add something like `> report.docx`");
            }
            let secret = Secret::generate().context("could not generate a secret")?;
            let token_url = url.base_url.token_url(&secret);
            if docx {
                let document = docx::build(&format!("{token_url}.gif"))?;
                let id = db
                    .create_token(TokenKind::Docx, &secret, &note, now)
                    .await?;
                out.write_all(&document)?;
                eprintln!("Created document token {id}");
            } else {
                let id = db.create_token(TokenKind::Url, &secret, &note, now).await?;
                writeln!(out, "Created token {id}")?;
                writeln!(out, "{token_url}")?;
            }
        }
        Command::List { url } => print_tokens(out, &db.list_tokens().await?, &url.base_url)?,
        Command::Hits { id } => print_hits(out, &db, id).await?,
        Command::Revoke { id } => match db.revoke_token(id, now).await? {
            RevokeOutcome::Revoked => writeln!(out, "Revoked token {id}")?,
            RevokeOutcome::AlreadyRevoked => writeln!(out, "Token {id} was already revoked")?,
            RevokeOutcome::NotFound => bail!("there is no token with ID {id}"),
        },
        Command::TestAlert => {
            let message = "Test alert from canary-lite: the webhook works.";
            Webhook::from_env()?.send(message).await?;
            writeln!(out, "Test alert sent")?;
        }
    }
    Ok(())
}

async fn print_hits(out: &mut impl Write, db: &Db, id: i64) -> anyhow::Result<()> {
    let Some((kind, overflow)) = db.kind_and_overflow(id).await? else {
        bail!("there is no token with ID {id}");
    };

    let mut page = db.list_hits(id, None).await?;
    let mut count = 0;
    if !page.is_empty() {
        // 39 characters fits the longest IPv6 address.
        writeln!(
            out,
            "{:<23}  {:<39}  Likely visitor: user agent",
            "Time (UTC)", "IP address"
        )?;
    }
    while let Some(last) = page.last() {
        for hit in &page {
            // Quote visitor-controlled text so control characters cannot affect the terminal.
            let agent = match &hit.user_agent {
                Some(value) => format!("{value:?}"),
                None => "-".to_owned(),
            };
            let visitor = Visitor::guess(kind, hit.user_agent.as_deref());
            let time = format_time(hit.hit_at)?;
            writeln!(out, "{time}  {:<39}  {visitor}: {agent}", hit.ip)?;
        }
        count += page.len();
        page = db.list_hits(id, Some(last)).await?;
    }
    if count == 0 {
        writeln!(out, "No stored hits for token {id}")?;
    } else {
        writeln!(out, "Token {id}: {count} stored")?;
    }
    if overflow > 0 {
        writeln!(out, "{overflow} over the storage limit (counted only)")?;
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
        let suffix = if token.kind == TokenKind::Docx {
            ".gif"
        } else {
            ""
        };
        writeln!(
            out,
            "  url       {}{suffix}",
            base_url.token_url(&token.secret)
        )?;
        let kind = match token.kind {
            TokenKind::Url => "link",
            TokenKind::Docx => "Word document",
        };
        writeln!(out, "  type      {kind}")?;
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
