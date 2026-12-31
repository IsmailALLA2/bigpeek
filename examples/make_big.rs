//! Writes a huge file to try bigpeek on: cargo run --release --example make_big -- log|json|csv FILE GIGABYTES
//! The JSON is one single line, the hardest case for most editors.
use rayon::prelude::*;
use std::fmt::Write as _;
use std::io::Write as _;

fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let [_, kind, path, gigabytes] = args.as_slice() else {
        panic!("usage: make_big log|json|csv FILE GIGABYTES")
    };
    let goal = (gigabytes.parse::<f64>().expect("a number of gigabytes") * 1e9) as u64;
    let mut file = std::fs::File::create(path)?;
    let (open, close) = match kind.as_str() {
        "json" => ("[", "{}]"),
        "csv" => ("id,name,city,amount\n", ""),
        _ => ("", ""),
    };
    file.write_all(open.as_bytes())?;
    let (mut written, mut next) = (0, 0);
    while written < goal {
        let parts: Vec<String> = (next..next + 32).into_par_iter().map(|part| part_of(kind, part * 50_000)).collect();
        for part in parts {
            file.write_all(part.as_bytes())?;
            written += part.len() as u64;
        }
        next += 32;
    }
    file.write_all(close.as_bytes())
}

fn part_of(kind: &str, first: u64) -> String {
    let (cities, names) = (
        ["Rabat", "Paris", "Tokyo", "Lima", "Oslo"],
        ["Amina", "Yuki", "Omar", "Lena", "Diego", "Sara"],
    );
    let mut text = String::with_capacity(6_000_000);
    for n in first..first + 50_000 {
        let r = n.wrapping_mul(0x9E3779B97F4A7C15) >> 20;
        let (city, name) = (cities[r as usize % 5], names[r as usize / 5 % 6]);
        match kind {
            "json" => write!(
                text,
                "{{\"id\":{n},\"name\":\"{name}\",\"city\":\"{city}\",\"active\":{},\"amount\":{}.{:02}}},",
                r % 3 == 0,
                r % 9000,
                r % 100
            ),
            "csv" => writeln!(text, "{n},{name},{city},{}.{:02}", r % 9000, r % 100),
            _ => {
                let level = match r % 200 {
                    0 => "ERROR",
                    1..=9 => "WARN",
                    _ => "INFO",
                };
                writeln!(
                    text,
                    "2026-12-31 {:02}:{:02}:{:02}.{:03} {level} request {n} from {city} by {name} took {} ms",
                    n / 3_600_000 % 24,
                    n / 60_000 % 60,
                    n / 1000 % 60,
                    n % 1000,
                    r % 900
                )
            }
        }
        .unwrap();
    }
    text
}
