//! Times the engine without the window: cargo run --release --example speed -- FILE TEXT
use bigpeek::{Doc, Search};
use std::{
    path::Path,
    thread::sleep,
    time::{Duration, Instant},
};

fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let [_, path, text] = args.as_slice() else {
        panic!("usage: speed FILE TEXT")
    };
    let start = Instant::now();
    let doc = Doc::open(Path::new(path))?;
    doc.read(0, 100);
    println!("first screen: {:?}", start.elapsed());
    while doc.indexed_in().is_none() {
        sleep(Duration::from_millis(1));
    }
    println!("{} lines counted: {:?}", doc.lines(), doc.indexed_in().unwrap());
    let start = Instant::now();
    let search = Search::start(&doc, text);
    while !search.found.lock().unwrap().done {
        sleep(Duration::from_millis(1));
    }
    println!("{} matches found: {:?}", search.found.lock().unwrap().total, start.elapsed());
    let start = Instant::now();
    let jumps = 1000;
    for n in 0..jumps {
        assert!(!doc.read(doc.rows() / jumps * n, 60).is_empty());
    }
    println!("jump anywhere and read a screen: {:?} on average", start.elapsed() / jumps as u32);
    Ok(())
}
