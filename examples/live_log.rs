//! Adds lines to a log until you press Ctrl+C, to watch it grow in bigpeek: cargo run --example live_log -- FILE
use std::io::Write;
use std::{thread::sleep, time::Duration};

fn main() -> std::io::Result<()> {
    let path = std::env::args().nth(1).expect("usage: live_log FILE");
    let mut file = std::fs::OpenOptions::new().append(true).create(true).open(path)?;
    for n in 1u64.. {
        let level = if n % 7 == 0 { "ERROR" } else { "INFO" };
        writeln!(file, "live {level} event {n} took {} ms", n * 37 % 900)?;
        sleep(Duration::from_millis(100));
    }
    Ok(())
}
