use std::{
    io::{self, Write},
    time::{Duration, Instant},
};

use crossterm::{
    cursor::{Hide, MoveTo, Show},
    event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    execute, queue,
    style::{Color, Print, ResetColor, SetBackgroundColor, SetForegroundColor},
    terminal::{
        self, BeginSynchronizedUpdate, Clear, ClearType, EndSynchronizedUpdate,
        EnterAlternateScreen, LeaveAlternateScreen,
    },
};

use super::{END, FILES, Visit, globe};

const GOLD: Color = Color::AnsiValue(221);
const ICE: Color = Color::AnsiValue(87);
const WHITE: Color = Color::AnsiValue(255);
const MUTED: Color = Color::AnsiValue(110);
const SEA: Color = Color::AnsiValue(31);
const INK: Color = Color::AnsiValue(233);

struct Screen<'a, W: Write>(&'a mut W);

impl<W: Write> Drop for Screen<'_, W> {
    fn drop(&mut self) {
        let _ = execute!(self.0, ResetColor, Show, LeaveAlternateScreen);
        let _ = terminal::disable_raw_mode();
    }
}

struct Player {
    time: f64,
    speed: u8,
    paused: bool,
}

impl Player {
    fn advance(&mut self, elapsed: Duration) {
        if !self.paused {
            self.time = (self.time + elapsed.as_secs_f64() * f64::from(self.speed)).min(END.into());
            self.paused = self.time >= END.into();
        }
    }

    fn key(&mut self, key: KeyEvent, visits: &[Visit]) -> bool {
        if key.kind == KeyEventKind::Release {
            return true;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q' | 'Q') => return false,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => return false,
            KeyCode::Char('r' | 'R') | KeyCode::Home => {
                self.time = 0.;
                self.paused = false;
            }
            KeyCode::Char(' ') => {
                if self.time >= END.into() {
                    self.time = 0.;
                }
                self.paused = !self.paused;
            }
            KeyCode::Char('+' | '=') => self.speed = (self.speed * 2).min(8),
            KeyCode::Char('-') => self.speed = (self.speed / 2).max(1),
            KeyCode::Left | KeyCode::Right => {
                let seen = visits.partition_point(|v| f64::from(v.at) <= self.time);
                self.time = if key.code == KeyCode::Right {
                    visits.get(seen).map_or(END.into(), |v| v.at.into())
                } else {
                    visits
                        .get(seen.saturating_sub(2))
                        .map_or(0., |v| v.at.into())
                };
                self.paused = true;
            }
            _ => {}
        }
        true
    }
}

pub fn play(out: &mut impl Write, visits: &[Visit]) -> io::Result<()> {
    terminal::enable_raw_mode()?;
    let screen = Screen(out);
    execute!(screen.0, EnterAlternateScreen, Hide)?;
    let mut player = Player {
        time: 0.,
        speed: 1,
        paused: false,
    };

    let mut frame = Vec::new();
    loop {
        let (w, h) = terminal::size()?;
        let start = Instant::now();
        let fits = w >= 78 && h >= 23;
        frame.clear();
        // Terminals that support this show the frame all at once, without flicker.
        queue!(
            frame,
            BeginSynchronizedUpdate,
            SetBackgroundColor(INK),
            Clear(ClearType::All),
            MoveTo(0, 0)
        )?;
        if !fits {
            queue!(
                frame,
                SetForegroundColor(GOLD),
                Print("Resize to 78x23 or larger | q quit")
            )?;
        } else {
            draw(&mut frame, &player, visits, w.min(116), h.min(36))?;
        }
        queue!(frame, EndSynchronizedUpdate)?;
        screen.0.write_all(&frame)?;
        screen.0.flush()?;
        let ready = player.paused || !fits || event::poll(Duration::from_millis(60))?;
        if fits {
            player.advance(start.elapsed());
        }
        if ready
            && let Event::Key(key) = event::read()?
            && !player.key(key, visits)
        {
            break;
        }
    }
    Ok(())
}

fn draw(out: &mut impl Write, player: &Player, visits: &[Visit], w: u16, h: u16) -> io::Result<()> {
    let seen = visits.partition_point(|v| f64::from(v.at) <= player.time);
    let Some(history) = visits.get(..seen) else {
        return Ok(());
    };
    let Some(current) = history.last() else {
        return Ok(());
    };
    let alerts = history.iter().filter(|v| v.alert).count();
    let state = if player.time >= END.into() {
        "COMPLETE"
    } else if player.paused {
        "PAUSED"
    } else {
        "PLAYING"
    };
    let split = w / 2;
    let size = (h - 11).min(split / 2 - 2);
    let left = split / 2 - size;
    let top = 2 + (h - 11 - size) / 2;
    let right = split + 3;
    let feed = h - 8;
    macro_rules! put {
        ($x:expr, $y:expr, $color:expr, $value:expr) => {
            queue!(
                out,
                MoveTo($x, $y),
                SetForegroundColor($color),
                Print($value)
            )?
        };
    }
    put!(2, 0, GOLD, "◆  CANARY LITE");
    put!(20, 0, WHITE, "NORTHSTAR  /  OFFLINE DEMO");
    put!(w - 20, 0, ICE, format!("{state:>8}   {}x", player.speed));
    put!(2, 1, SEA, "─".repeat(usize::from(w - 4)));

    let age = player.time - f64::from(current.at);
    let site = current.site;
    let previous = history.iter().rev().nth(1).map_or(site.lon, |v| v.site.lon);
    let t = (age / 1.5).min(1.);
    let center =
        previous + (site.lon - previous) * t * t * (3. - 2. * t) + 15. * (player.time * 0.8).sin();
    let globe = globe::project(size.into(), center.to_radians(), site);
    for (i, line) in globe.rows.iter().enumerate() {
        put!(left, top + i as u16, ICE, line);
    }
    let (x, y) = globe.marker;
    if (site.lon - center).abs() < 90. {
        let pulse = if ((age * 3.) as u32).is_multiple_of(2) {
            "(●)"
        } else {
            " ● "
        };
        put!(left + x as u16 - 1, top + y as u16, GOLD, pulse);
    }
    put!(
        3,
        feed - 1,
        GOLD,
        format!("●  {}  /  {}", site.city, site.ip)
    );
    for y in 2..feed {
        put!(split, y, SEA, "│");
    }
    let mut row = 2 + (feed - 15) / 2;
    put!(right, row, WHITE, "HONEYDRIVE  /  NORTHSTAR");
    row += 1;
    let mut folder = "";
    for path in FILES {
        let Some((dir, name)) = path.split_once('/') else {
            continue;
        };
        if folder != dir {
            row += 1;
            put!(right, row, MUTED, format!("{dir}/"));
            folder = dir;
        }
        row += 1;
        let count = history.iter().filter(|v| v.path == *path).count();
        let (color, mark) = if current.path == *path {
            (GOLD, "▶")
        } else if count > 0 {
            (ICE, "•")
        } else {
            (MUTED, "·")
        };
        put!(
            right,
            row,
            color,
            format!("  {mark}  {name:<19} {count:02}")
        );
    }
    put!(
        right,
        feed - 1,
        WHITE,
        format!(
            "{seen:02} visits   {alerts:02} alerts   {:02} held",
            seen - alerts
        )
    );
    put!(2, feed, SEA, "─".repeat(usize::from(w - 4)));
    put!(
        2,
        feed + 1,
        MUTED,
        "TIME    ACTION   SOURCE     FILE                      VISITOR"
    );
    for (i, v) in history.iter().rev().take(4).enumerate() {
        let y = feed + 2 + i as u16;
        put!(
            2,
            y,
            if i == 0 { WHITE } else { MUTED },
            format!(
                "00:{:02}            {:11}{:26}{}",
                v.at, v.site.city, v.path, v.visitor
            )
        );
        put!(10, y, if v.alert { GOLD } else { ICE }, v.status());
    }
    let length = usize::from(w - 22);
    let done = (length as f64 * player.time / f64::from(END)) as usize;
    put!(2, h - 2, SEA, "─".repeat(length));
    put!(2, h - 2, GOLD, "━".repeat(done));
    for visit in visits {
        let x = 2 + (visit.at * length as u32 / END) as u16;
        put!(
            x,
            h - 2,
            if visit.at as f64 <= player.time {
                GOLD
            } else {
                MUTED
            },
            "┃"
        );
    }
    put!(2 + done as u16, h - 2, WHITE, "◆");
    put!(
        w - 17,
        h - 2,
        WHITE,
        format!("00:{:02} / 00:{END}", player.time as u32)
    );
    put!(
        2,
        h - 1,
        MUTED,
        "SPACE play/pause    ← → step    +/- speed    R replay    Q quit"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::demo::simulate;
    use canary_lite::db::Db;

    #[tokio::test]
    async fn stepping_pauses_and_replay_resets_the_clock() {
        let visits = simulate(&Db::in_memory().await.unwrap()).await.unwrap();
        let mut player = Player {
            time: 0.,
            speed: 1,
            paused: false,
        };
        player.key(KeyCode::Right.into(), &visits);
        player.advance(Duration::from_secs(5));
        assert_eq!(player.time, 3.);
        player.key(KeyCode::Left.into(), &visits);
        assert_eq!(player.time, 0.);
        player.key(KeyCode::Char(' ').into(), &visits);
        player.key(KeyCode::Char('+').into(), &visits);
        player.advance(Duration::from_secs(3));
        assert_eq!(player.time, 6.);
        player.advance(Duration::from_secs(60));
        assert!(player.paused);
        assert_eq!(player.time, f64::from(END));
        player.key(KeyCode::Char('r').into(), &visits);
        assert!(!player.paused);
        assert_eq!(player.time, 0.);
    }
}
