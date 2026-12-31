//! Reads files far larger than memory, one screen at a time.
//!
//! The file is mapped, not loaded. The screen shows *rows*: a row ends at a newline, or at the end of a 4 KB page
//! that has no newline at all. That second rule keeps a 5 GB JSON on a single line as easy to scroll as a log, and
//! because it depends on nothing outside the page, every part of the file can be counted at the same time.

use memchr::{memchr, memchr_iter, memrchr};
use rayon::prelude::*;
use regex::bytes::{Regex, RegexBuilder};
use std::borrow::Cow;
use std::fs::File;
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

const PAGE: usize = 4096;
const BLOCK: usize = 256 * PAGE;
/// Columns a tab takes on screen.
pub const TAB: usize = 4;
/// Blocks counted before the result is shown, so a slow disk still gives steady progress.
const BATCH: usize = 256;
/// shortcut: remembers the first five million matches and only counts the rest; page through them if people need more.
const MAX_MATCHES: usize = 5_000_000;
/// How much of both ends of a file is compared to tell a file that grew from a new one with the same name.
const EDGE: usize = 64;

/// How many rows and lines end before a block.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct Before {
    rows: u64,
    lines: u64,
}

pub struct Doc {
    pub path: PathBuf,
    data: Data,
    /// One entry per finished block, plus the first.
    index: RwLock<Vec<Before>>,
    indexed_in: RwLock<Option<Duration>>,
    closed: AtomicBool,
}

enum Data {
    Map(memmap2::Mmap),
    Bytes(Vec<u8>),
}

impl Data {
    fn of(file: &File) -> io::Result<Self> {
        if file.metadata()?.len() == 0 {
            return Ok(Self::Bytes(Vec::new())); // an empty file cannot be mapped
        }
        // SAFETY: the bytes are only ever read. Windows refuses to shorten a mapped file; elsewhere another
        // program that cuts the file short while it is open can still crash this one, as in any mapped reader.
        Ok(Self::Map(unsafe { memmap2::Mmap::map(file)? }))
    }

    fn bytes(&self) -> &[u8] {
        match self {
            Self::Map(map) => map,
            Self::Bytes(bytes) => bytes,
        }
    }
}

/// What became of a file since it was opened.
pub enum Change {
    Grown(Arc<Doc>),
    /// A new file with the same name, as when a log is started over.
    Replaced(Arc<Doc>),
}

#[derive(Debug, PartialEq)]
pub struct Row<'a> {
    pub start: usize,
    /// Where `bytes` begin: at `start`, or just after it if the row was cut inside a character.
    pub at: usize,
    pub bytes: &'a [u8],
    /// The line number, only on the row where the line starts.
    pub line: Option<u64>,
}

impl Row<'_> {
    pub fn text(&self) -> Cow<'_, str> {
        String::from_utf8_lossy(self.bytes)
    }

    /// The part of the file this row shows.
    pub fn range(&self) -> Range<usize> {
        self.at..self.at + self.bytes.len()
    }

    /// Every letter on screen: where it is in the file, and how many columns it takes. Damaged text shows as one sign.
    fn letters(&self) -> impl Iterator<Item = (usize, usize)> {
        let mut at = self.at;
        self.bytes.utf8_chunks().flat_map(move |chunk| {
            let start = at;
            at += chunk.valid().len() + chunk.invalid().len();
            let damaged = (!chunk.invalid().is_empty()).then_some((start + chunk.valid().len(), 1));
            let valid = chunk.valid().char_indices();
            valid
                .map(move |(i, letter)| (start + i, if letter == '\t' { TAB } else { 1 }))
                .chain(damaged)
        })
    }

    /// The place in the file closest to the left edge of a column.
    pub fn at_column(&self, column: usize) -> usize {
        let mut left = 0;
        for (at, width) in self.letters() {
            if left + width.div_ceil(2) > column {
                return at;
            }
            left += width;
        }
        self.at + self.bytes.len()
    }

    /// The column where a place in the file is shown.
    pub fn column_of(&self, at: usize) -> usize {
        self.letters().take_while(|&(letter, _)| letter < at).map(|(_, width)| width).sum()
    }

    /// The word around a place in this row. Dots and dashes inside it belong to it, as in 10.0.0.1 or a1b2-c3d4.
    pub fn word_at(&self, at: usize) -> Range<usize> {
        let word = |b: u8| b.is_ascii_alphanumeric() || b >= 0x80 || matches!(b, b'_' | b'-' | b'.');
        let joint = |b: u8| matches!(b, b'-' | b'.');
        let Some(at) = at.checked_sub(self.at).filter(|&at| at < self.bytes.len()) else {
            return at..at;
        };
        let (mut from, mut to) = (at, at + 1);
        if word(self.bytes[at]) {
            from -= self.bytes[..at].iter().rev().take_while(|b| word(**b)).count();
            to += self.bytes[to..].iter().take_while(|b| word(**b)).count();
            from += self.bytes[from..at].iter().take_while(|b| joint(**b)).count();
            to -= self.bytes[at + 1..to].iter().rev().take_while(|b| joint(**b)).count();
        }
        self.at + from..self.at + to
    }
}

impl Doc {
    pub fn open(path: &Path) -> io::Result<Arc<Self>> {
        let data = Data::of(&File::open(path)?)?;
        Ok(Self::start(path.to_owned(), data))
    }

    fn start(path: PathBuf, data: Data) -> Arc<Self> {
        let doc = Arc::new(Self {
            path,
            data,
            index: RwLock::new(vec![Before::default()]),
            indexed_in: RwLock::new(None),
            closed: AtomicBool::new(false),
        });
        let worker = doc.clone();
        std::thread::spawn(move || worker.build_index());
        doc
    }

    /// Stops the background work, so its thread lets go of the file.
    pub fn close(&self) {
        self.closed.store(true, Relaxed);
    }

    pub fn bytes(&self) -> &[u8] {
        self.data.bytes()
    }

    /// Looks at the file again, and returns `None` if nothing changed. It only comes back once the new part is
    /// counted, so nobody ever sees fewer lines than before.
    pub fn refresh(&self) -> io::Result<Option<Change>> {
        let old = self.bytes();
        let Some(indexed_in) = self.indexed_in() else { return Ok(None) };
        let file = File::open(&self.path)?;
        if file.metadata()?.len() == old.len() as u64 {
            return Ok(None);
        }
        let data = Data::of(&file)?;
        let new = data.bytes();
        let edge = old.len().min(EDGE);
        let end = old.len() - edge..old.len();
        if new.get(..edge) != Some(&old[..edge]) || new.get(end.clone()) != Some(&old[end]) {
            return Ok(Some(Change::Replaced(Self::start(self.path.clone(), data))));
        }
        // Everything before the block that held the old end stays as it was.
        let kept = self.index.read().unwrap()[..=old.len().saturating_sub(1) / BLOCK].to_vec();
        let doc = Self {
            path: self.path.clone(),
            data,
            index: RwLock::new(kept),
            indexed_in: RwLock::new(None),
            closed: AtomicBool::new(false),
        };
        doc.build_index();
        *doc.indexed_in.write().unwrap() = Some(indexed_in);
        Ok(Some(Change::Grown(Arc::new(doc))))
    }

    fn build_index(&self) {
        let started = Instant::now();
        let blocks = self.bytes().len().div_ceil(BLOCK);
        let counted = self.index.read().unwrap().len() - 1;
        for first in (counted..blocks).step_by(BATCH) {
            if self.closed.load(Relaxed) {
                return;
            }
            let last = (first + BATCH).min(blocks);
            let counts: Vec<Before> = (first..last).into_par_iter().map(|b| self.count(b)).collect();
            let mut index = self.index.write().unwrap();
            let mut total = *index.last().unwrap();
            for count in counts {
                total.rows += count.rows;
                total.lines += count.lines;
                index.push(total);
            }
        }
        *self.indexed_in.write().unwrap() = Some(started.elapsed());
    }

    /// `None` while the file is still being counted.
    pub fn indexed_in(&self) -> Option<Duration> {
        *self.indexed_in.read().unwrap()
    }

    /// From 0 to 1.
    pub fn progress(&self) -> f32 {
        let blocks = self.bytes().len().div_ceil(BLOCK).max(1);
        (self.index.read().unwrap().len() - 1) as f32 / blocks as f32
    }

    /// Rows known so far. The empty row after a final newline does not count.
    pub fn rows(&self) -> u64 {
        let index = self.index.read().unwrap();
        self.total(&index, index.last().unwrap().rows)
    }

    /// Lines known so far.
    pub fn lines(&self) -> u64 {
        let index = self.index.read().unwrap();
        self.total(&index, index.last().unwrap().lines)
    }

    fn total(&self, index: &[Before], ends: u64) -> u64 {
        let bytes = self.bytes();
        let finished = (index.len() - 1) * BLOCK >= bytes.len();
        // Until the count is finished, the last row may still go on in the next block.
        if finished && bytes.last().is_some_and(|&b| b != b'\n') {
            ends + 1
        } else {
            ends.max(1)
        }
    }

    fn page_end(&self, at: usize) -> usize {
        ((at / PAGE + 1) * PAGE).min(self.bytes().len())
    }

    /// Whether the row is cut at the end of this page: it has no newline, and the file goes on.
    fn is_cut(&self, page_start: usize) -> bool {
        let end = self.page_end(page_start);
        end < self.bytes().len() && memchr(b'\n', &self.bytes()[page_start..end]).is_none()
    }

    fn pages(&self, block: usize) -> impl Iterator<Item = usize> {
        (block * BLOCK..((block + 1) * BLOCK).min(self.bytes().len())).step_by(PAGE)
    }

    fn count(&self, block: usize) -> Before {
        let mut before = Before::default();
        for page in self.pages(block) {
            let end = self.page_end(page);
            let newlines = memchr_iter(b'\n', &self.bytes()[page..end]).count() as u64;
            before.lines += newlines;
            before.rows += if newlines == 0 {
                u64::from(end < self.bytes().len())
            } else {
                newlines
            };
        }
        before
    }

    /// Where a row starts, or `None` if it is not counted yet or does not exist.
    fn row_start(&self, row: u64) -> Option<usize> {
        if row == 0 {
            return Some(0);
        }
        let (block, mut left) = {
            let index = self.index.read().unwrap();
            let next = index.partition_point(|before| before.rows < row);
            if next == index.len() {
                return None;
            }
            (next - 1, row - index[next - 1].rows)
        };
        for page in self.pages(block) {
            let end = self.page_end(page);
            if self.is_cut(page) {
                left -= 1;
                if left == 0 {
                    return Some(end);
                }
                continue;
            }
            for newline in memchr_iter(b'\n', &self.bytes()[page..end]) {
                left -= 1;
                if left == 0 {
                    return Some(page + newline + 1);
                }
            }
        }
        None
    }

    /// The end of the row that starts at `start`, and where the next one starts.
    fn row_end(&self, start: usize) -> (usize, usize) {
        let bytes = self.bytes();
        let mut at = start;
        while at < bytes.len() {
            let end = self.page_end(at);
            if let Some(newline) = memchr(b'\n', &bytes[at..end]) {
                return (at + newline, at + newline + 1);
            }
            if self.is_cut(at / PAGE * PAGE) {
                return (end, end);
            }
            at = end;
        }
        (bytes.len(), bytes.len())
    }

    /// Newlines before a position, or `None` if that part is not counted yet.
    fn lines_before(&self, at: usize) -> Option<u64> {
        let block = at / BLOCK;
        let before = self.index.read().unwrap().get(block)?.lines;
        Some(before + memchr_iter(b'\n', &self.bytes()[block * BLOCK..at]).count() as u64)
    }

    /// Up to `count` rows for the screen.
    pub fn read(&self, first: u64, count: usize) -> Vec<Row<'_>> {
        let Some(mut start) = self.row_start(first) else {
            return Vec::new();
        };
        let Some(mut lines) = self.lines_before(start) else {
            return Vec::new();
        };
        let mut rows = Vec::with_capacity(count);
        while rows.len() < count && (start < self.bytes().len() || (start == 0 && rows.is_empty())) {
            let (row, next) = self.row_at(start, Some(lines));
            lines += u64::from(next > start && self.bytes()[next - 1] == b'\n');
            rows.push(row);
            start = next;
        }
        rows
    }

    /// The rows that start at these positions.
    pub fn read_at(&self, starts: &[usize]) -> Vec<Row<'_>> {
        starts.iter().map(|&start| self.row_at(start, self.lines_before(start)).0).collect()
    }

    /// One row, and where the next one starts.
    fn row_at(&self, start: usize, lines_before: Option<u64>) -> (Row<'_>, usize) {
        let bytes = self.bytes();
        let (end, next) = self.row_end(start);
        let new_line = start == 0 || bytes[start - 1] == b'\n';
        // A cut can fall inside a character: give the whole character to the first of the two rows.
        let from = if new_line { start } else { skip_partial(bytes, start) };
        let to = if end == next { skip_partial(bytes, end) } else { end };
        let to = if end < next && to > from && bytes[to - 1] == b'\r' {
            to - 1
        } else {
            to
        };
        let line = lines_before.filter(|_| new_line).map(|lines| lines + 1);
        (
            Row {
                start,
                at: from.min(to),
                bytes: &bytes[from.min(to)..to],
                line,
            },
            next,
        )
    }

    /// Where the row that holds a position starts.
    pub fn start_of_row(&self, at: usize) -> usize {
        let page = at / PAGE * PAGE;
        if let Some(newline) = memrchr(b'\n', &self.bytes()[page..at]) {
            return page + newline + 1;
        }
        if page == 0 || self.is_cut(page - PAGE) {
            return page;
        }
        memrchr(b'\n', &self.bytes()[page - PAGE..page]).map_or(page, |newline| page - PAGE + newline + 1)
    }

    /// The row that holds a position, or `None` if that part is not counted yet.
    pub fn row_of(&self, at: usize) -> Option<u64> {
        let block = at / BLOCK;
        let mut row = self.index.read().unwrap().get(block)?.rows;
        for page in self.pages(block).take_while(|&page| page <= at) {
            let end = self.page_end(page);
            if self.is_cut(page) {
                row += u64::from(end <= at);
            } else {
                row += memchr_iter(b'\n', &self.bytes()[page..end.min(at)]).count() as u64;
            }
        }
        Some(row)
    }

    /// The row where a line starts; lines count from 1. `None` if it is not counted yet or does not exist.
    pub fn row_of_line(&self, line: u64) -> Option<u64> {
        if line <= 1 {
            return Some(0);
        }
        let (block, left) = {
            let index = self.index.read().unwrap();
            let next = index.partition_point(|before| before.lines < line - 1);
            if next == index.len() {
                return None;
            }
            (next - 1, line - 1 - index[next - 1].lines)
        };
        let from = block * BLOCK;
        let newline = memchr_iter(b'\n', &self.bytes()[from..]).nth(left as usize - 1)?;
        self.row_of(from + newline + 1)
    }
}

fn skip_partial(bytes: &[u8], at: usize) -> usize {
    let tail = bytes[at..].iter().take(3).take_while(|&&b| b & 0b1100_0000 == 0b1000_0000).count();
    at + tail
}

/// Matches found so far, in file order.
#[derive(Default)]
pub struct Found {
    pub at: Vec<usize>,
    /// Where the rows with a match start, each row once.
    pub rows: Vec<usize>,
    pub total: u64,
    /// Whether the file was searched to its end at least once.
    pub done: bool,
    /// How long the file was when it was last searched to its end.
    searched: usize,
    /// Where to go on when the file grows.
    next: usize,
}

pub struct Search {
    text: String,
    pub regex: Regex,
    pub found: Mutex<Found>,
    running: AtomicBool,
    stopped: AtomicBool,
}

impl Search {
    /// Finds plain text. Capital letters only matter if the search has any.
    pub fn start(doc: &Arc<Doc>, text: &str) -> Arc<Self> {
        let regex = RegexBuilder::new(&regex::escape(text))
            .unicode(!text.is_ascii())
            .case_insensitive(text.is_ascii() && !text.bytes().any(|b| b.is_ascii_uppercase()))
            .size_limit(usize::MAX)
            .build()
            .expect("escaped text is a valid pattern");
        let search = Arc::new(Self {
            text: text.to_owned(),
            regex,
            found: Mutex::default(),
            running: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
        });
        search.go_on(doc);
        search
    }

    /// Searches the part of a file that is new since the last time. Does nothing while a search is running.
    pub fn go_on(self: &Arc<Self>, doc: &Arc<Doc>) {
        if self.covers(doc) || self.running.swap(true, Relaxed) {
            return;
        }
        let (worker, doc) = (self.clone(), doc.clone());
        std::thread::spawn(move || worker.run(&doc));
    }

    /// Whether the whole file is searched, up to its current end.
    pub fn covers(&self, doc: &Doc) -> bool {
        let found = self.found.lock().unwrap();
        found.done && found.searched == doc.bytes().len()
    }

    pub fn stop(&self) {
        self.stopped.store(true, Relaxed);
    }

    fn run(&self, doc: &Doc) {
        let bytes = doc.bytes();
        let start = self.found.lock().unwrap().next;
        // Never two matches inside each other, not even across blocks.
        let mut free_from = start;
        let blocks = bytes.len().div_ceil(BLOCK);
        for first in (start / BLOCK..blocks).step_by(BATCH) {
            if self.stopped.load(Relaxed) || doc.closed.load(Relaxed) {
                return;
            }
            let hits: Vec<Vec<(usize, usize)>> = (first..(first + BATCH).min(blocks))
                .into_par_iter()
                .map(|block| {
                    let from = (block * BLOCK).max(start);
                    // A little of the next block, for a match that starts in this one.
                    let to = ((block + 1) * BLOCK + self.text.len() - 1).min(bytes.len());
                    let matches = self.regex.find_iter(&bytes[from.min(to)..to]);
                    matches.map(|m| from + m.start()).map(|at| (at, doc.start_of_row(at))).collect()
                })
                .collect();
            let mut found = self.found.lock().unwrap();
            for (at, row) in hits.into_iter().flatten() {
                if at < free_from {
                    continue;
                }
                free_from = at + self.text.len();
                found.total += 1;
                if found.at.len() < MAX_MATCHES {
                    found.at.push(at);
                    if found.rows.last() != Some(&row) {
                        found.rows.push(row);
                    }
                }
            }
        }
        let mut found = self.found.lock().unwrap();
        // A match may have begun in the last few letters, and end in what is still to come.
        found.next = free_from.max((bytes.len() + 1).saturating_sub(self.text.len()));
        found.searched = bytes.len();
        found.done = true;
        self.running.store(false, Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: usize = 100_000;

    fn doc(bytes: Vec<u8>) -> Arc<Doc> {
        let doc = Doc::start(PathBuf::new(), Data::Bytes(bytes));
        while doc.indexed_in().is_none() {
            std::thread::yield_now();
        }
        doc
    }

    fn search(doc: &Arc<Doc>, text: &str) -> Vec<usize> {
        let search = Search::start(doc, text);
        while !search.found.lock().unwrap().done {
            std::thread::yield_now();
        }
        let found = search.found.lock().unwrap();
        assert_eq!(found.total as usize, found.at.len());
        found.at.clone()
    }

    /// The same rules, written the slow and obvious way.
    fn slow_starts(bytes: &[u8]) -> Vec<usize> {
        let mut starts = vec![0];
        for (n, page) in bytes.chunks(PAGE).enumerate() {
            if page.contains(&b'\n') {
                starts.extend(page.iter().enumerate().filter(|(_, b)| **b == b'\n').map(|(i, _)| n * PAGE + i + 1));
            } else if (n + 1) * PAGE < bytes.len() {
                starts.push((n + 1) * PAGE);
            }
        }
        starts.retain(|&s| s < bytes.len() || s == 0);
        starts
    }

    /// A repeatable mix of short lines, long lines and lines that end exactly on a page or block edge.
    fn sample(seed: u64, size: usize) -> Vec<u8> {
        let mut state = seed;
        let mut random = move || {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            state >> 33
        };
        let mut bytes = Vec::new();
        while bytes.len() < size {
            let length = match random() % 20 {
                0 => random() as usize % 30_000,
                1 => PAGE - bytes.len() % PAGE - 1,
                2 => PAGE - bytes.len() % PAGE,
                3 => 0,
                _ => random() as usize % 120,
            };
            bytes.extend((0..length).map(|i| b'a' + (i % 26) as u8));
            bytes.push(b'\n');
        }
        bytes.truncate(size);
        bytes
    }

    #[test]
    fn every_row_and_line_is_where_it_should_be() {
        for (seed, size) in [
            (1, 0),
            (2, 1),
            (3, PAGE),
            (4, PAGE + 1),
            (5, 3 * PAGE - 1),
            (6, BLOCK),
            (7, 2 * BLOCK + 777),
        ] {
            let bytes = sample(seed, size);
            let starts = slow_starts(&bytes);
            let doc = doc(bytes.clone());
            assert_eq!(doc.rows(), starts.len() as u64, "rows of {size}");
            let rows = doc.read(0, ALL);
            assert_eq!(rows.iter().map(|r| r.start).collect::<Vec<_>>(), starts, "starts of {size}");
            assert_eq!(
                rows.iter().flat_map(|r| r.bytes).count(),
                bytes.iter().filter(|b| **b != b'\n').count()
            );
            for n in (0..starts.len()).step_by(starts.len() / 200 + 1) {
                assert_eq!(doc.read(n as u64, 1)[0], rows[n]);
                assert_eq!(doc.row_of(starts[n]), Some(n as u64));
                assert_eq!(doc.row_of(starts[n] + rows[n].bytes.len().saturating_sub(1)), Some(n as u64));
                if let Some(line) = rows[n].line {
                    assert_eq!(doc.row_of_line(line), Some(n as u64), "line {line}");
                }
            }
            assert!(doc.read(starts.len() as u64, 1).is_empty());
            assert_eq!(doc.row_of_line(doc.lines() + 2), None);
        }
    }

    #[test]
    fn every_position_knows_its_row() {
        let bytes = sample(11, BLOCK + 5000);
        let doc = doc(bytes.clone());
        let starts = slow_starts(&bytes);
        for at in (0..bytes.len()).step_by(97).chain((0..bytes.len()).step_by(PAGE)) {
            let start = starts[starts.partition_point(|&s| s <= at) - 1];
            assert_eq!(doc.start_of_row(at), start, "position {at}");
        }
        assert_eq!(doc.read_at(&starts), doc.read(0, ALL));
    }

    #[test]
    fn a_growing_file_ends_up_the_same_as_one_opened_later() {
        use std::io::Write;
        let all = sample(12, 3 * BLOCK + 321);
        let steps = [
            0,
            1,
            100,
            PAGE,
            PAGE + 1,
            5 * PAGE,
            BLOCK - 1,
            BLOCK,
            BLOCK + 1,
            2 * BLOCK,
            3 * BLOCK - 7,
            all.len(),
        ];
        let mut file = tempfile::NamedTempFile::new().unwrap();
        let mut live = Doc::open(file.path()).unwrap();
        let settle = |doc: &Doc| {
            while doc.indexed_in().is_none() {
                std::thread::yield_now()
            }
        };
        settle(&live);
        let search = Search::start(&live, "xyzab");
        for pair in steps.windows(2) {
            assert!(live.refresh().unwrap().is_none());
            file.write_all(&all[pair[0]..pair[1]]).unwrap();
            let Some(Change::Grown(grown)) = live.refresh().unwrap() else {
                panic!("did not grow to {}", pair[1])
            };
            live = grown;
            let fresh = doc(all[..pair[1]].to_vec());
            assert_eq!((live.rows(), live.lines()), (fresh.rows(), fresh.lines()), "at {}", pair[1]);
            assert_eq!(*live.index.read().unwrap(), *fresh.index.read().unwrap());
            while !search.covers(&live) {
                search.go_on(&live);
                std::thread::yield_now();
            }
            assert_eq!(
                search.found.lock().unwrap().at,
                super::tests::search(&fresh, "xyzab"),
                "at {}",
                pair[1]
            );
        }
        let found = search.found.lock().unwrap();
        let mut rows: Vec<usize> = found.at.iter().map(|&at| live.start_of_row(at)).collect();
        rows.dedup();
        assert!(rows.len() > 100 && rows == found.rows);
    }

    #[test]
    fn a_log_that_is_started_over_is_noticed() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("app.log");
        for new in ["10:00 new day\n".to_owned(), "10:00 new day\n".repeat(50)] {
            std::fs::write(&path, "09:00 old day\n".repeat(20)).unwrap();
            let old = Doc::open(&path).unwrap();
            while old.indexed_in().is_none() {
                std::thread::yield_now();
            }
            std::fs::rename(&path, folder.path().join("old.log")).unwrap();
            assert!(old.refresh().is_err(), "a missing file is not an empty one");
            std::fs::write(&path, &new).unwrap();
            let Some(Change::Replaced(doc)) = old.refresh().unwrap() else {
                panic!("not noticed")
            };
            assert_eq!(doc.bytes(), new.as_bytes());
            assert_eq!(old.bytes().len(), 280);
            drop((old, doc));
            std::fs::remove_file(&path).unwrap();
        }
    }

    #[test]
    fn one_endless_line_is_cut_into_rows_without_losing_a_character() {
        let text = "é漢🔑x".repeat(200_000);
        let doc = doc(text.clone().into_bytes());
        let rows = doc.read(0, ALL);
        assert!(rows.len() > 400 && rows.iter().all(|r| r.bytes.len() <= 2 * PAGE + 3));
        assert_eq!(rows.iter().map(|r| r.text()).collect::<String>(), text);
        assert_eq!(rows.iter().filter(|r| r.line.is_some()).count(), 1);
        assert_eq!(doc.lines(), 1);
    }

    #[test]
    fn columns_and_places_agree_whatever_is_in_the_row() {
        let doc = doc(b"a\tb\xff\xff\xc3\xa9\xf0\x9f\x94\x91c\n".to_vec());
        let row = &doc.read(0, 1)[0];
        let shown = row.text().replace('\t', &" ".repeat(TAB));
        let letters: Vec<_> = row.letters().collect();
        assert_eq!(letters.iter().map(|l| l.1).sum::<usize>(), shown.chars().count());
        assert_eq!(letters.iter().map(|l| l.0).collect::<Vec<_>>(), [0, 1, 2, 3, 4, 5, 7, 11]);
        for &(at, _) in &letters {
            assert_eq!(row.at_column(row.column_of(at)), at);
        }
        assert_eq!(
            (row.at_column(2), row.at_column(3)),
            (1, 2),
            "the middle of a tab goes to its closest side"
        );
        assert_eq!((row.at_column(99), row.column_of(12)), (12, shown.chars().count()));
    }

    #[test]
    fn a_word_is_what_people_expect() {
        let text = r#"{"id":"a1b2-c3d4","ip":10.0.0.1} done. café_9 -- "#;
        let doc = doc(text.into());
        let row = &doc.read(0, 1)[0];
        let word = |inside: &str| &text[row.word_at(text.find(inside).unwrap())];
        assert_eq!(
            ["b2-c", "0.0.1", "one", "fé", "{"].map(word),
            ["a1b2-c3d4", "10.0.0.1", "done", "café_9", "{"]
        );
        assert_eq!(row.word_at(text.len()), text.len()..text.len());
    }

    #[test]
    fn windows_line_ends_are_hidden_and_broken_text_is_still_shown() {
        let doc = doc(b"one\r\ntwo\r\n\xff\xfe\n".to_vec());
        let rows = doc.read(0, 10);
        assert_eq!(
            rows.iter().map(|r| r.text().into_owned()).collect::<Vec<_>>(),
            ["one", "two", "\u{fffd}\u{fffd}"]
        );
    }

    #[test]
    fn search_finds_every_match_once_even_across_block_edges() {
        let mut bytes = sample(9, 2 * BLOCK + 500);
        for at in [0, BLOCK - 3, 2 * BLOCK - 1, 2 * BLOCK + 490] {
            bytes[at..at + 6].copy_from_slice(b"NeedLe");
        }
        let doc = doc(bytes);
        let expected = vec![0, BLOCK - 3, 2 * BLOCK - 1, 2 * BLOCK + 490];
        assert_eq!(search(&doc, "needle"), expected);
        assert_eq!(search(&doc, "NeedLe"), expected);
        assert!(search(&doc, "Needle").is_empty());
        assert!(search(&doc, ".*").is_empty());
    }

    #[test]
    fn overlapping_matches_do_not_double_count_at_a_block_edge() {
        let doc = doc(vec![b'a'; BLOCK + 9]);
        let found = search(&doc, "aaaa");
        assert!(found.windows(2).all(|pair| pair[1] - pair[0] >= 4));
        assert!(found.len() >= (BLOCK + 9) / 4 - 1);
    }
}
