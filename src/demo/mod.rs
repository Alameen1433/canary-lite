//! A deterministic offline incident. Build the tape once so seeking never
//! replays writes or changes which visits qualify for alerts.

mod globe;
mod screen;

use std::io::{self, IsTerminal, Write};

use canary_lite::{
    db::Db,
    token::{Secret, TokenKind},
    visitor::Visitor,
};

const FILES: &[&str] = &[
    "People/Payroll.docx",
    "People/Offers.docx",
    "Finance/Forecast.docx",
    "Finance/Board-pack.docx",
    "Platform/Runbook.url",
    "Platform/Backups.url",
];

#[derive(Clone, Copy)]
struct Site {
    city: &'static str,
    ip: &'static str,
    lat: f64,
    lon: f64,
}

const LONDON: Site = Site {
    city: "London",
    ip: "192.0.2.17",
    lat: 51.5,
    lon: -0.1,
};
const KOCHI: Site = Site {
    city: "Kochi",
    ip: "198.51.100.8",
    lat: 10.,
    lon: 76.3,
};
const TOKYO: Site = Site {
    city: "Tokyo",
    ip: "203.0.113.4",
    lat: 35.7,
    lon: 139.7,
};
const SYDNEY: Site = Site {
    city: "Sydney",
    ip: "203.0.113.61",
    lat: -33.9,
    lon: 151.2,
};

struct Visit {
    at: u32,
    site: Site,
    path: &'static str,
    visitor: Visitor,
    alert: bool,
}

impl Visit {
    fn status(&self) -> &'static str {
        if self.alert { "ALERT" } else { "HELD" }
    }
}

const END: u32 = 34;

async fn simulate(db: &Db) -> anyhow::Result<Vec<Visit>> {
    let mut files = Vec::new();
    for &path in FILES {
        let kind = if path.ends_with(".url") {
            TokenKind::Url
        } else {
            TokenKind::Docx
        };
        let id = db
            .create_token(kind, &Secret::generate()?, &path.parse()?, 0)
            .await?;
        files.push((id, kind, path));
    }

    let mut visits = Vec::new();
    for (at, site, file, agent) in [
        (0, LONDON, 4, "Slackbot"),
        (3, LONDON, 4, "Mozilla/5.0"),
        (6, LONDON, 5, "Mozilla/5.0"),
        (10, KOCHI, 0, "Office"),
        (13, KOCHI, 1, "Office"),
        (16, KOCHI, 0, "Office"),
        (20, TOKYO, 5, "curl/8"),
        (23, TOKYO, 2, "Office"),
        (27, SYDNEY, 3, "Office"),
        (30, SYDNEY, 2, "Office"),
    ] {
        let &(id, kind, path) = files
            .get(file)
            .ok_or_else(|| anyhow::anyhow!("missing demo file"))?;
        let now = i64::from(at);
        db.record_hit(id, site.ip.parse()?, Some(agent), now)
            .await?;
        let alert = db.next_alert(now).await?;
        if let Some(alert) = &alert {
            db.mark_alerted(alert, now).await?;
        }
        visits.push(Visit {
            at,
            site,
            path,
            visitor: Visitor::guess(kind, Some(agent)),
            alert: alert.is_some(),
        });
    }
    Ok(visits)
}

pub async fn run(out: &mut impl Write, db: &Db, plain: bool) -> anyhow::Result<()> {
    let visits = simulate(db).await?;
    if !plain
        && io::stdin().is_terminal()
        && io::stdout().is_terminal()
        && std::env::var("TERM").as_deref() != Ok("dumb")
    {
        return screen::play(out, &visits).map_err(Into::into);
    }
    writeln!(out, "CANARY LITE / NORTHSTAR / OFFLINE DEMO")?;
    writeln!(
        out,
        "Synthetic visits | ALERT = simulated delivery | HELD = cooldown"
    )?;
    for v in &visits {
        writeln!(
            out,
            "00:{:02}  {:5}  {:7} {:15} {:24} {}",
            v.at,
            v.status(),
            v.site.city,
            v.site.ip,
            v.path,
            v.visitor
        )?;
    }
    writeln!(
        out,
        "{} visits / {} simulated alerts",
        visits.len(),
        visits.iter().filter(|v| v.alert).count()
    )?;
    Ok(())
}
