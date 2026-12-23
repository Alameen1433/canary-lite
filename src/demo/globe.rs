//! Orthographic projection of a hand-sketched, two-degree land mask.
//! One terminal cell holds two by four Braille dots.

use super::Site;

fn land(lat: f64, lon: f64) -> bool {
    let x = (lon.to_degrees() + 180.).rem_euclid(360.) / 2.;
    let y = (90. - lat.to_degrees()) / 2.;
    include_bytes!("land.txt").get(y as usize * 181 + x as usize) == Some(&b'#')
}

pub struct Globe {
    pub rows: Vec<String>,
    pub marker: (usize, usize),
}

pub fn project(height: usize, center: f64, site: Site) -> Globe {
    let radius = height as f64 * 2.;
    let mut rows = Vec::with_capacity(height);
    for row in 0..height {
        let mut line = String::new();
        for col in 0..height * 2 {
            let mut dots = 0;
            for (dy, pair) in [[1, 8], [2, 16], [4, 32], [64, 128]].iter().enumerate() {
                let y = 1. - (4 * row + dy) as f64 / radius - 0.5 / radius;
                for (dx, bit) in pair.iter().enumerate() {
                    let x = ((2 * col + dx) as f64 + 0.5) / radius - 1.;
                    let d = x * x + y * y;
                    if d > 1. {
                        continue;
                    }
                    let lon = center + x.atan2((1. - d).sqrt());
                    let grid = (lon * 6.).sin().abs() < 0.09 || (y.asin() * 6.).sin().abs() < 0.09;
                    if d > 1. - 1.6 / radius || land(y.asin(), lon) || grid {
                        dots |= bit;
                    }
                }
            }
            line.push(char::from_u32(0x2800 + dots).unwrap_or(' '));
        }
        rows.push(line);
    }
    let lat = site.lat.to_radians();
    let x = lat.cos() * (site.lon.to_radians() - center).sin();
    let marker = (
        ((1. + x) * radius / 2.) as usize,
        ((1. - lat.sin()) * radius / 4.) as usize,
    );
    Globe { rows, marker }
}
