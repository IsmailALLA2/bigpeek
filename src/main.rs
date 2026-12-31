#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use bigpeek::{Change, Doc, Row, Search, TAB};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, Event, FontFamily, FontId, Key, Modifiers, Pos2, Rect, RichText, Sense, Stroke, TextFormat, Ui,
    ViewportCommand, pos2, text::LayoutJob, vec2,
};
use std::ops::Range;
use std::path::Path;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

const BACK: Color32 = Color32::from_rgb(5, 23, 28);
const PANEL: Color32 = Color32::from_rgb(10, 36, 43);
const RAISED: Color32 = Color32::from_rgb(18, 52, 61);
const TEXT: Color32 = Color32::from_rgb(222, 236, 234);
const MUTED: Color32 = Color32::from_rgb(134, 166, 171);
const AMBER: Color32 = Color32::from_rgb(255, 181, 71);
const ICE: Color32 = Color32::from_rgb(143, 240, 255);
const GREEN: Color32 = Color32::from_rgb(168, 224, 160);
const RED: Color32 = Color32::from_rgb(255, 122, 110);

const FONT: FontId = FontId::new(14.0, FontFamily::Monospace);
const BAR: f32 = 14.0;
/// The longest slide, in rows. Far jumps land close to the goal and only slide the last bit.
const GLIDE: f64 = 12.0;
/// Larger copies would freeze the clipboard of most programs.
const MAX_COPY: usize = 50_000_000;
const TOO_MUCH: &str = "That is more than 50 MB. Select fewer lines to copy.";
const FIELD: egui::Margin = egui::Margin::symmetric(10, 6);
/// How often to look whether the file has grown.
const LOOK: Duration = Duration::from_millis(if cfg!(test) { 10 } else { 250 });

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([560.0, 320.0])
            .with_drag_and_drop(true)
            .with_icon(eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).expect("the icon is a valid PNG")),
        ..Default::default()
    };
    eframe::run_native(
        "bigpeek",
        options,
        Box::new(|cc| {
            style(&cc.egui_ctx);
            let mut app = App::default();
            if let Some(path) = std::env::args_os().nth(1) {
                app.open(Path::new(&path), &cc.egui_ctx);
            }
            Ok(Box::new(app))
        }),
    )
}

fn style(ctx: &egui::Context) {
    let mut look = egui::Visuals::dark();
    look.override_text_color = Some(TEXT);
    look.panel_fill = PANEL;
    look.window_fill = PANEL;
    look.extreme_bg_color = BACK;
    look.selection.bg_fill = RAISED;
    look.selection.stroke = Stroke::new(1.0, AMBER);
    look.widgets.noninteractive.bg_stroke = Stroke::new(1.0, RAISED);
    for (widget, fill) in [
        (&mut look.widgets.inactive, RAISED),
        (&mut look.widgets.hovered, Color32::from_rgb(28, 70, 80)),
        (&mut look.widgets.active, Color32::from_rgb(38, 88, 100)),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.corner_radius = CornerRadius::same(8);
        widget.bg_stroke = Stroke::NONE;
        widget.expansion = 0.0;
    }
    ctx.set_visuals(look);
    ctx.all_styles_mut(|style| {
        style.spacing.button_padding = vec2(12.0, 6.0);
        style.spacing.item_spacing = vec2(8.0, 6.0);
        style.spacing.interact_size.y = 30.0;
        style.animation_time = 0.15;
        style.interaction.tooltip_delay = 0.4;
    });
    // The font of Windows itself, where there is one, reads better on buttons than the built-in one.
    if let Some(font) = std::env::var_os("WINDIR").and_then(|windows| std::fs::read(Path::new(&windows).join("Fonts/segoeui.ttf")).ok()) {
        let mut fonts = egui::FontDefinitions::default();
        fonts.font_data.insert("system".into(), Arc::new(egui::FontData::from_owned(font)));
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, "system".into());
        ctx.set_fonts(fonts);
    }
    // Drawing a frame twice would also handle its keys twice, so one Enter could skip a match.
    ctx.options_mut(|options| options.max_passes = std::num::NonZeroUsize::MIN);
}

#[derive(Default)]
struct App {
    file: Option<OpenFile>,
    lens: Option<Pos2>,
    query: String,
    /// When the search box last changed, until the search starts.
    typed: Option<Instant>,
    line: String,
    message: Option<String>,
}

struct OpenFile {
    doc: Arc<Doc>,
    changes: Receiver<Change>,
    /// Dropped with the file, which tells its watcher to stop.
    _alive: Arc<()>,
    opened_in: Duration,
    /// The row at the top, with the part of it that is scrolled away. Counts only matching rows while filtering.
    top: f64,
    left: f32,
    /// How far the screen still is from `top`, in rows, while it slides there.
    glide: f64,
    /// Where the rows on screen start in the file. Outlives a new search or filter, so the place is not lost.
    first: usize,
    last: usize,
    search: Option<Arc<Search>>,
    /// The search has not gone to its first match yet.
    fresh: bool,
    match_at: Option<usize>,
    /// Shows only the rows that match the search.
    only: bool,
    /// Stays at the end of the file while it grows.
    following: bool,
    /// Somewhere to go as soon as that part of the file is counted.
    target: Option<Target>,
    selected: Option<Selection>,
}

/// What the person selected: from the first letter, word or line they picked to the last, in either direction.
#[derive(Clone, Copy)]
struct Selection {
    first: (usize, usize),
    last: (usize, usize),
    /// Started on a line number, so it takes whole lines.
    lines: bool,
}

impl Selection {
    fn new(part: Range<usize>, lines: bool) -> Self {
        let part = (part.start, part.end);
        Self {
            first: part,
            last: part,
            lines,
        }
    }

    /// Empty after a simple click, which stands for the line it is on.
    fn range(&self) -> Range<usize> {
        self.first.0.min(self.last.0)..self.first.1.max(self.last.1)
    }
}

#[derive(Clone, Copy)]
enum Target {
    Position(usize),
    Line(u64),
}

impl Drop for OpenFile {
    fn drop(&mut self) {
        self.doc.close();
        if let Some(search) = &self.search {
            search.stop();
        }
    }
}

/// Looks for changes away from the window, which may be asleep, and where a slow network drive cannot freeze it.
fn watch(mut doc: Arc<Doc>, alive: Weak<()>, ctx: egui::Context) -> Receiver<Change> {
    let (send, receive) = channel();
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(LOOK);
            if alive.strong_count() == 0 {
                return;
            }
            // A file that is gone or locked for a moment stays on screen as it was.
            let Ok(Some(change)) = doc.refresh() else { continue };
            let (Change::Grown(new) | Change::Replaced(new)) = &change;
            doc = new.clone();
            if send.send(change).is_err() {
                return;
            }
            ctx.request_repaint();
        }
    });
    receive
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        self.show(ui);
    }
}

impl App {
    fn open(&mut self, path: &Path, ctx: &egui::Context) {
        let started = Instant::now();
        match Doc::open(path) {
            Ok(doc) => {
                doc.read(0, 100);
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                ctx.send_viewport_cmd(ViewportCommand::Title(format!("{name} - bigpeek")));
                let (alive, old) = (Arc::new(()), self.file.take());
                self.file = Some(OpenFile {
                    changes: watch(doc.clone(), Arc::downgrade(&alive), ctx.clone()),
                    _alive: alive,
                    doc,
                    opened_in: started.elapsed(),
                    top: 0.0,
                    left: 0.0,
                    glide: 0.0,
                    first: 0,
                    last: 0,
                    search: None,
                    fresh: false,
                    match_at: None,
                    only: old.is_some_and(|file| file.only),
                    following: false,
                    target: None,
                    selected: None,
                });
                self.typed = (!self.query.is_empty()).then_some(started);
                self.message = None;
            }
            Err(error) => self.message = Some(format!("Could not open {}: {error}", path.display())),
        }
    }

    fn choose(&mut self, ctx: &egui::Context) {
        if let Some(path) = rfd::FileDialog::new().pick_file() {
            self.open(&path, ctx);
        }
    }

    fn show(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        if let Some(path) = ctx.input(|i| i.raw.dropped_files.first().map(|file| file.path().to_owned())) {
            self.open(&path, &ctx);
        }
        // A message has been read once the person does something else.
        if ctx.input(|i| {
            i.events
                .iter()
                .any(|e| matches!(e, Event::Key { pressed: true, .. } | Event::PointerButton { pressed: true, .. }))
        }) {
            self.message = None;
        }
        if let Some(file) = &mut self.file {
            file.catch_up(&self.query, &mut self.message);
        }
        let (find, go, open, only, follow) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::COMMAND, Key::F),
                i.consume_key(Modifiers::COMMAND, Key::G),
                i.consume_key(Modifiers::COMMAND, Key::O),
                i.consume_key(Modifiers::COMMAND, Key::M),
                i.consume_key(Modifiers::COMMAND, Key::E),
            )
        });
        egui::Panel::top("top")
            .frame(egui::Frame::new().fill(PANEL).inner_margin(egui::Margin::symmetric(12, 9)))
            .show(ui, |ui| self.top_bar(ui, find, open, only));
        egui::Panel::bottom("bottom")
            .frame(egui::Frame::new().fill(PANEL).inner_margin(egui::Margin::symmetric(12, 6)))
            .show(ui, |ui| self.bottom_bar(ui, go, follow));
        let mut choose = false;
        egui::CentralPanel::default().frame(egui::Frame::new().fill(BACK)).show(ui, |ui| {
            // Opening a file fades it in over the welcome screen.
            let shown = ui.ctx().animate_bool(ui.scope_id().with("open"), self.file.is_some());
            match &mut self.file {
                Some(file) => {
                    ui.set_opacity(shown.max(0.05));
                    file.show(ui, &mut self.message);
                }
                None if welcome(ui, &mut self.lens) => choose = true,
                None => {}
            }
            if ui.input(|i| !i.raw.hovered_files.is_empty()) {
                drop_hint(ui);
            }
        });
        if choose {
            self.choose(&ctx);
        }
        if self.typed.is_some_and(|at| at.elapsed() >= Duration::from_millis(250)) {
            self.typed = None;
            if let Some(file) = &mut self.file {
                file.find(&self.query);
            }
        }
        let busy = self
            .file
            .as_ref()
            .is_some_and(|f| f.doc.indexed_in().is_none() || f.target.is_some() || f.search.as_ref().is_some_and(|s| !s.covers(&f.doc)));
        if busy || self.typed.is_some() {
            ctx.request_repaint_after(Duration::from_millis(40));
        }
    }

    fn top_bar(&mut self, ui: &mut Ui, find: bool, open: bool, only: bool) {
        ui.horizontal(|ui| {
            if ui.button("Open file").on_hover_text("Ctrl+O").clicked() || open {
                self.choose(ui.ctx());
            }
            if let Some(file) = &self.file {
                ui.label(RichText::new(file.doc.path.file_name().unwrap_or_default().to_string_lossy()).strong());
                ui.label(RichText::new(size(file.doc.bytes().len())).color(MUTED));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let Some(file) = &mut self.file else { return };
                if toggle(ui, file.only, "Only matches", "Hide every line that does not match (Ctrl+M)") || only {
                    file.set_only(!file.only);
                }
                let next =
                    ui.button("Next").on_hover_text("Enter or F3").clicked() || ui.input(|i| i.key_pressed(Key::F3) && !i.modifiers.shift);
                let back = ui.button("Back").on_hover_text("Shift+Enter or Shift+F3").clicked()
                    || ui.input(|i| i.key_pressed(Key::F3) && i.modifiers.shift);
                let field = ui.add(
                    egui::TextEdit::singleline(&mut self.query)
                        .hint_text("Find (Ctrl+F)")
                        .margin(FIELD)
                        .desired_width(220.0),
                );
                if find {
                    field.request_focus();
                }
                if field.changed() {
                    self.typed = Some(Instant::now());
                }
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                if enter {
                    field.request_focus();
                }
                if self.typed.is_none() && (next || back || enter) {
                    file.step(!(back || enter && ui.input(|i| i.modifiers.shift)));
                }
                ui.label(RichText::new(file.match_text()).color(MUTED));
            });
        });
    }

    fn bottom_bar(&mut self, ui: &mut Ui, go: bool, follow: bool) {
        ui.horizontal(|ui| {
            if let Some(message) = &self.message {
                ui.label(RichText::new(message).color(AMBER));
            } else if let Some(file) = &self.file {
                let opened = format!("Opened in {}", time(file.opened_in));
                let status = match file.doc.indexed_in() {
                    Some(took) => format!("{opened}. Counted {} in {}.", lines(file.doc.lines()), time(took)),
                    None => format!(
                        "{opened}. Counting lines: {} so far, {:.0}%",
                        number(file.doc.lines()),
                        file.doc.progress() * 100.0
                    ),
                };
                ui.label(RichText::new(status).color(MUTED));
            } else {
                ui.label(RichText::new(concat!("bigpeek ", env!("CARGO_PKG_VERSION"))).color(MUTED));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let Some(file) = &mut self.file else { return };
                if toggle(ui, file.following, "Follow", "Stay at the end while the file grows (Ctrl+E)") || follow {
                    file.following = !file.following;
                }
                let field = ui.add(
                    egui::TextEdit::singleline(&mut self.line)
                        .hint_text("Line number")
                        .margin(FIELD)
                        .desired_width(110.0),
                );
                if go {
                    field.request_focus();
                }
                if field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    match self.line.replace([',', '.', ' '], "").parse() {
                        Ok(line) => (file.target, self.message) = (Some(Target::Line(line)), None),
                        Err(_) => self.message = Some("Type a line number, such as 1500000.".into()),
                    }
                }
                ui.label(RichText::new("Go to (Ctrl+G)").color(MUTED));
            });
        });
    }
}

fn toggle(ui: &mut Ui, on: bool, text: &str, hint: &str) -> bool {
    let (fill, color) = if on { (AMBER, BACK) } else { (RAISED, TEXT) };
    let button = egui::Button::selectable(on, RichText::new(text).color(color)).fill(fill);
    ui.add(button).on_hover_text(hint).clicked()
}

/// The icon come to life: a lens glides over endless lines of text and lights them up. It follows the mouse, and
/// wanders by itself when there is none. Returns whether the person wants to open a file.
fn welcome(ui: &mut Ui, lens: &mut Option<Pos2>) -> bool {
    let area = ui.max_rect();
    let time = ui.input(|i| i.time) as f32;
    let radius = (area.height() * 0.24).clamp(70.0, 170.0);
    // Around the words, never through them.
    let wander = area.center()
        + vec2(
            (time * 0.35).cos() * area.width() * 0.37,
            (time * 0.35).sin() * area.height() * 0.36,
        );
    let words = Rect::from_center_size(area.center(), vec2(430.0, 210.0));
    let goal = ui.input(|i| i.pointer.hover_pos()).filter(|p| area.contains(*p)).unwrap_or(wander);
    let pace = 1.0 - (-6.0 * ui.input(|i| i.stable_dt).min(0.1)).exp();
    let center = lens.map_or(goal, |at| at + (goal - at) * pace);
    *lens = Some(center);

    let painter = ui.painter().with_clip_rect(area);
    painter.circle_filled(center, radius, Color32::from_rgb(8, 33, 40));
    let (row, scroll) = (22.0, time * 14.0);
    let first = (scroll / row) as u64;
    for n in 0..(area.height() / row) as u64 + 2 {
        let line = first + n;
        let y = area.top() + n as f32 * row - scroll % row + row / 2.0;
        // Half the width of the lens at this height.
        let reach = (radius * radius - (y - center.y).powi(2)).max(0.0).sqrt();
        let mut random = line.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut next = |most: f32| {
            random = random
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (random >> 40) as f32 / (1 << 24) as f32 * most
        };
        let mut x = area.left() + 24.0 + (line % 3) as f32 * 18.0;
        let end = area.right() - 24.0 - next(area.width() * 0.45);
        while x < end {
            let width = 18.0 + next(110.0);
            let color = [TEXT, TEXT, ICE, GREEN, AMBER][next(5.0) as usize % 5];
            let word = |from: f32, to: f32, color: Color32| {
                let beside = if words.y_range().contains(y) {
                    [(from, to.min(words.left())), (from.max(words.right()), to)]
                } else {
                    [(from, to), (0.0, 0.0)]
                };
                for (from, to) in beside.into_iter().filter(|(from, to)| to - from > 1.0) {
                    painter.rect_filled(Rect::from_min_max(pos2(from, y - 3.5), pos2(to, y + 3.5)), 3.5, color);
                }
            };
            word(x, (x + width).min(end), Color32::from_rgb(12, 39, 46));
            word(
                x.max(center.x - reach),
                (x + width).min(end).min(center.x + reach),
                color.gamma_multiply(0.75),
            );
            x += width + 12.0;
        }
    }
    painter.circle_stroke(center, radius, Stroke::new(5.0, AMBER));

    let at = |y: f32| pos2(words.center().x, words.top() + y);
    painter.text(
        at(48.0),
        Align2::CENTER_CENTER,
        "Drop a huge file here",
        FontId::proportional(32.0),
        TEXT,
    );
    painter.text(
        at(88.0),
        Align2::CENTER_CENTER,
        "Logs, JSON, CSV or any other text, of any size.",
        FontId::proportional(15.0),
        MUTED,
    );
    let button = egui::Button::new(RichText::new("Open a file").size(16.0).color(BACK))
        .fill(AMBER)
        .corner_radius(10);
    let clicked = ui.put(Rect::from_center_size(at(136.0), vec2(150.0, 42.0)), button).clicked();
    painter.text(
        at(184.0),
        Align2::CENTER_CENTER,
        "Files are only read, never changed.",
        FontId::proportional(13.0),
        MUTED,
    );

    // Smooth enough to the eye, and it stops when nobody is looking.
    if ui.input(|i| i.focused) {
        ui.ctx().request_repaint_after(Duration::from_millis(25));
    }
    clicked
}

/// Shown while a file is held over the window.
fn drop_hint(ui: &mut Ui) {
    let area = ui.max_rect();
    let painter = ui.painter().with_clip_rect(area);
    painter.rect_filled(area, 0.0, Color32::from_rgba_unmultiplied(5, 23, 28, 225));
    painter.rect_stroke(area.shrink(14.0), 16.0, Stroke::new(3.0, AMBER), egui::StrokeKind::Inside);
    painter.text(
        area.center(),
        Align2::CENTER_CENTER,
        "Let go to open it",
        FontId::proportional(30.0),
        TEXT,
    );
}

impl OpenFile {
    fn find(&mut self, text: &str) {
        if let Some(old) = self.search.take() {
            old.stop();
        }
        self.match_at = None;
        self.search = (!text.is_empty()).then(|| Search::start(&self.doc, text));
        self.fresh = self.search.is_some();
        if self.only && self.search.is_none() {
            self.return_to(self.first);
        }
    }

    fn set_only(&mut self, only: bool) {
        self.only = only;
        // Turning the filter off shows what is around the selected line, if it is on screen.
        let selected = self.selected.map(|selection| self.doc.start_of_row(selection.range().start));
        let selected = selected.filter(|row| (self.first..=self.last).contains(row));
        if self.search.is_some() && !self.following {
            self.return_to(selected.unwrap_or(self.first));
        }
    }

    /// Shows a place again after the rows around it changed.
    fn return_to(&mut self, at: usize) {
        self.top = f64::MIN;
        self.target = Some(Target::Position(at));
    }

    /// Takes in what was added to the file since the last frame.
    fn catch_up(&mut self, query: &str, message: &mut Option<String>) {
        while let Ok(change) = self.changes.try_recv() {
            match change {
                Change::Grown(doc) => self.doc = doc,
                Change::Replaced(doc) => {
                    self.doc.close();
                    self.doc = doc;
                    (self.top, self.first, self.last, self.selected, self.target) = (0.0, 0, 0, None, None);
                    self.find(query);
                    *message = Some("This file was started over. You are looking at the new one.".into());
                }
            }
        }
        if let Some(search) = &self.search {
            search.go_on(&self.doc);
        }
    }

    fn filter(&self) -> Option<&Search> {
        self.search.as_deref().filter(|_| self.only)
    }

    fn rows(&self) -> u64 {
        match self.filter() {
            Some(search) => search.found.lock().unwrap().rows.len() as u64,
            None => self.doc.rows(),
        }
    }

    /// Where a position is on the list of rows, or the closest row before it while filtering.
    fn index_of(&self, at: usize) -> Option<u64> {
        let Some(search) = self.filter() else { return self.doc.row_of(at) };
        let found = search.found.lock().unwrap();
        Some((found.rows.partition_point(|&row| row <= at) as u64).saturating_sub(1))
    }

    /// The starts of the rows to show, while filtering.
    fn matching(&self, first: u64, count: usize) -> Option<Vec<usize>> {
        let found = self.filter()?.found.lock().unwrap();
        Some(found.rows.iter().skip(first as usize).take(count).copied().collect())
    }

    /// Goes to the next or previous match, and around the ends of the file.
    fn step(&mut self, forward: bool) {
        let Some(search) = &self.search else { return };
        let found = search.found.lock().unwrap();
        let count = found.at.len();
        if count == 0 {
            return;
        }
        let next = match (self.match_at, forward) {
            (Some(n), true) => (n + 1) % count,
            (Some(n), false) => (n + count - 1) % count,
            (None, _) => 0,
        };
        self.match_at = Some(next);
        self.target = Some(Target::Position(found.at[next]));
        self.selected = None;
        self.following = false;
    }

    fn match_text(&self) -> String {
        let Some(search) = &self.search else { return String::new() };
        let found = search.found.lock().unwrap();
        let more = if found.done { "" } else { "..." };
        match (self.match_at, found.total) {
            (_, 0) if found.done => "Nothing found".into(),
            (_, 0) => "Searching...".into(),
            _ if self.only => format!("{}{more}", lines(found.rows.len() as u64)),
            (Some(n), total) => format!("{} of {}{more}", number(n as u64 + 1), number(total)),
            (None, total) => format!("{}{more}", number(total)),
        }
    }

    fn show(&mut self, ui: &mut Ui, message: &mut Option<String>) {
        let area = ui.max_rect();
        let row_height = ui.fonts_mut(|f| f.row_height(&FONT)) + 3.0;
        let letter = ui.fonts_mut(|f| f.glyph_width(&FONT, '0'));
        let fits = (area.height() / row_height) as f64;
        let rows = self.rows();
        let last_top = (rows as f64 - fits + 1.0).max(0.0);

        // The first match after what is on screen, as soon as there is one.
        if self.fresh
            && let Some(search) = &self.search
        {
            let found = search.found.lock().unwrap();
            let next = found.at.partition_point(|&at| at < self.first);
            if next < found.at.len() || found.done {
                self.fresh = false;
                if !found.at.is_empty() {
                    let next = next % found.at.len();
                    self.match_at = Some(next);
                    // Someone who watches the end of a filtered log wants to stay there.
                    if !(self.only && self.following) {
                        self.following = false;
                        self.target = Some(Target::Position(found.at[next]));
                    }
                }
            }
        }
        let start = self.top;
        if let Some(target) = self.target {
            let at = match target {
                Target::Position(at) => self.doc.row_of(at).map(|_| at),
                Target::Line(line) => {
                    let row = self.doc.row_of_line(line);
                    row.and_then(|row| self.doc.read(row, 1).first().map(|row| row.start))
                }
            };
            if let Some((at, row)) = at.and_then(|at| Some((at, self.index_of(at)? as f64))) {
                self.target = None;
                self.following = false;
                if row < self.top + 1.0 || row > self.top + fits - 2.0 {
                    self.top = row - (fits / 3.0).floor();
                }
                match target {
                    Target::Position(at) => self.show_column(at, letter, area.width() * 0.8),
                    Target::Line(_) => self.selected = Some(Selection::new(self.doc.read_at(&[at])[0].range(), true)),
                }
            } else if self.doc.indexed_in().is_some() {
                self.target = None;
                *message = Some(format!("This file has {}.", lines(self.doc.lines())));
            }
        }
        // Also the end of the last frame, before anyone scrolls in this one.
        let before = self.top.clamp(0.0, last_top);
        self.top = before;
        // Jumps and keys slide; the wheel and the scroll bar are already smooth.
        let mut slide = if start == f64::MIN {
            0.0
        } else {
            before - start.clamp(0.0, last_top)
        };

        // Scrolling
        let bar = Rect::from_min_max(pos2(area.right() - BAR, area.top()), area.max);
        let content = Rect::from_min_max(area.min, pos2(bar.left(), area.bottom()));
        let body = ui.interact(content, ui.scope_id().with("body"), Sense::click_and_drag());
        let grip = ui.interact(bar, ui.scope_id().with("bar"), Sense::click_and_drag());
        if ui.rect_contains_pointer(area) {
            let wheel = ui.input(|i| i.smooth_scroll_delta());
            self.top -= f64::from(wheel.y / row_height);
            self.left -= wheel.x;
        }
        let grip_height = ((fits / rows as f64) as f32 * bar.height()).clamp(28.0_f32.min(bar.height()), bar.height());
        let travel = (bar.height() - grip_height).max(1.0);
        if let Some(pointer) = grip.interact_pointer_pos()
            && (grip.dragged() || grip.clicked())
        {
            self.top = f64::from((pointer.y - bar.top() - grip_height / 2.0) / travel) * last_top;
        }
        let by_hand = self.top.clamp(0.0, last_top);
        if !ui.ctx().egui_wants_keyboard_input() {
            ui.input(|i| {
                let page = (fits - 2.0).max(1.0);
                for (key, change) in [
                    (Key::ArrowDown, 1.0),
                    (Key::ArrowUp, -1.0),
                    (Key::PageDown, page),
                    (Key::Space, page),
                    (Key::PageUp, -page),
                    (Key::Home, f64::NEG_INFINITY),
                    (Key::End, f64::INFINITY),
                ] {
                    if i.key_pressed(key) {
                        self.top += change;
                    }
                }
                self.left += 40.0 * (i.num_presses(Key::ArrowRight) as f32 - i.num_presses(Key::ArrowLeft) as f32);
            });
        }
        // Scrolling away stops following; reaching the end starts it again.
        if self.top != before {
            self.following = self.top >= last_top;
        }
        self.top = if self.following { last_top } else { self.top.clamp(0.0, last_top) };
        slide += self.top - by_hand;
        self.glide = (self.glide - slide).clamp(-GLIDE, GLIDE) * (-16.0 * f64::from(ui.input(|i| i.stable_dt).min(0.1))).exp();
        if self.glide.abs() < 0.02 {
            self.glide = 0.0;
        } else {
            ui.ctx().request_repaint();
        }
        let view = (self.top + self.glide).clamp(0.0, last_top);
        self.left = self.left.max(0.0);

        // Rows
        let first = view as u64;
        let doc = self.doc.clone();
        let count = fits as usize + 2;
        let shown = match self.matching(first, count) {
            Some(starts) => doc.read_at(&starts),
            None => doc.read(first, count),
        };
        if let (Some(top), Some(bottom)) = (shown.first(), shown.last()) {
            (self.first, self.last) = (top.start, bottom.start);
        } else if self.filter().is_some_and(|search| search.found.lock().unwrap().done) {
            let center = content.center();
            ui.painter()
                .text(center, Align2::CENTER_CENTER, "No line matches", FontId::proportional(22.0), MUTED);
        }
        let digits = number(shown.iter().filter_map(|row| row.line).max().unwrap_or(1).max(1000)).len();
        let gutter = (digits as f32 + 3.0) * letter;
        let text_area = Rect::from_min_max(pos2(content.left() + gutter, content.top()), content.max);
        let y = |n: usize| content.top() + (n as f32 - view.fract() as f32) * row_height;

        let letters = ui.painter().with_clip_rect(text_area);
        let skipped = (self.left / letter) as usize;
        let columns = (text_area.width() / letter) as usize + 2;
        let galleys: Vec<_> = shown
            .iter()
            .map(|row| letters.layout_job(layout(row, self.search.as_deref(), skipped, columns)))
            .collect();
        let text_left = text_area.left() - self.left % letter;
        // The row under the pointer, and the place in the file: between two letters, or on one of them.
        let place = |pointer: Pos2, on_letter: bool| {
            let n = (view.fract() + f64::from((pointer.y - content.top()) / row_height)).max(0.0) as usize;
            let n = n.min(shown.len() - 1);
            let mut cursor = galleys[n].cursor_from_pos(vec2(pointer.x - text_left, 0.0));
            if on_letter && cursor.index.0 > 0 && galleys[n].pos_from_cursor(cursor).left() > pointer.x - text_left {
                cursor.index.0 -= 1;
            }
            (&shown[n], shown[n].at_column(skipped + cursor.index.0))
        };
        if let Some(pointer) = body.interact_pointer_pos()
            && !shown.is_empty()
        {
            let (down, pressed, shift) = ui.input(|i| (i.pointer.primary_down(), i.pointer.primary_pressed(), i.modifiers.shift));
            if body.triple_clicked() {
                self.selected = Some(Selection::new(place(pointer, true).0.range(), false));
            } else if body.double_clicked() {
                let (row, at) = place(pointer, true);
                self.selected = Some(Selection::new(row.word_at(at), false));
            } else if down {
                let extend = self.selected.filter(|_| shift || !pressed);
                let on_number = pointer.x < text_area.left() - letter / 2.0;
                let lines = extend.map_or(on_number, |selection| selection.lines);
                let (row, at) = place(pointer, false);
                let part = Selection::new(if lines { row.range() } else { at..at }, lines);
                self.selected = Some(extend.map_or(part, |selection| Selection {
                    last: part.last,
                    ..selection
                }));
                ui.ctx().memory_mut(|m| m.stop_text_input());
                // Dragging past an edge scrolls on, faster the further it goes.
                let past = pointer - content.clamp(pointer);
                if !pressed && past != egui::Vec2::ZERO {
                    let pace = 12.0 * ui.input(|i| i.stable_dt).min(0.1);
                    self.top = (self.top + f64::from(past.y / row_height * pace)).clamp(0.0, last_top);
                    self.left = (self.left + past.x * pace).max(0.0);
                    ui.ctx().request_repaint();
                }
            }
        }
        if body.secondary_clicked()
            && !shown.is_empty()
            && let Some(pointer) = body.interact_pointer_pos()
        {
            let (_, at) = place(pointer, false);
            if !self.selected.is_some_and(|selection| selection.range().contains(&at)) {
                self.selected = Some(Selection::new(at..at, false));
            }
            ui.ctx().memory_mut(|m| m.stop_text_input());
        }
        let whole_line = self.selected.is_none_or(|selection| selection.range().is_empty());
        let mut copy = ui.input(|i| i.events.iter().any(|e| matches!(e, Event::Copy))) && !ui.ctx().egui_wants_keyboard_input();
        body.context_menu(|ui| {
            let button = egui::Button::new(if whole_line { "Copy line" } else { "Copy" }).shortcut_text("Ctrl+C");
            if ui.add(button).clicked() {
                copy = true;
                ui.close();
            }
        });
        if copy {
            match self.copy() {
                Ok(text) => ui.ctx().copy_text(text),
                Err(problem) => *message = Some(problem.into()),
            }
        }
        if body.hover_pos().is_some_and(|pointer| text_area.contains(pointer)) {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
        }

        let current = self.match_at.zip(self.search.as_ref());
        let match_row = current.and_then(|(n, s)| s.found.lock().unwrap().at.get(n).map(|&at| doc.start_of_row(at)));
        let selected = self.selected.map(|selection| selection.range());
        let selected_line = selected
            .as_ref()
            .filter(|range| range.is_empty())
            .map(|range| doc.start_of_row(range.start));
        let numbers = ui.painter().with_clip_rect(content);
        numbers.rect_filled(
            Rect::from_min_max(content.min, pos2(text_area.left() - letter, content.bottom())),
            0.0,
            Color32::from_rgb(7, 29, 35),
        );
        for (n, row) in shown.iter().enumerate() {
            let strip = Rect::from_min_size(pos2(content.left(), y(n)), vec2(content.width(), row_height));
            if selected_line == Some(row.start) {
                numbers.rect_filled(strip, 0.0, RAISED);
            } else if match_row == Some(row.start) {
                numbers.rect_filled(strip, 0.0, Color32::from_rgb(38, 44, 32));
            } else if body.hover_pos().is_some_and(|pointer| strip.contains(pointer)) {
                numbers.rect_filled(strip, 0.0, Color32::from_rgb(9, 33, 39));
            }
            if let Some(line) = row.line {
                numbers.text(
                    pos2(text_area.left() - letter * 2.0, y(n) + 1.5),
                    Align2::RIGHT_TOP,
                    number(line),
                    FONT,
                    MUTED,
                );
            }
            letters.galley(pos2(text_left, y(n) + 1.5), galleys[n].clone(), TEXT);
            // Drawn over the letters, so it shows on a match too.
            let here = row.range();
            if let Some(range) = selected
                .as_ref()
                .filter(|r| !r.is_empty() && r.start <= here.end && r.end >= here.start)
            {
                let x = |at: usize| {
                    let column = row.column_of(at).saturating_sub(skipped).min(galleys[n].text().chars().count());
                    text_left + galleys[n].pos_from_cursor(egui::text::CCursor::new(column)).left()
                };
                // A little more where the end of the line is selected too.
                let line_end = if range.end > here.end { letter * 0.6 } else { 0.0 };
                let (from, to) = (x(range.start.max(here.start)), x(range.end.min(here.end)) + line_end);
                letters.rect_filled(Rect::from_x_y_ranges(from..=to, strip.y_range()), 0.0, ICE.gamma_multiply(0.28));
            }
        }

        // Scroll bar, with a mark for every match
        let marks = ui.painter().with_clip_rect(bar);
        marks.rect_filled(bar, 0.0, PANEL);
        let place = bar.top() + (view / last_top.max(1.0)) as f32 * travel;
        if let Some(search) = &self.search
            && !self.only
        {
            self.draw_marks(&marks, bar, &search.found.lock().unwrap().at);
        }
        let touched = ui.ctx().animate_bool(grip.id, grip.hovered() || grip.dragged());
        let half = egui::lerp(2.5..=4.5, touched);
        let color = Color32::from_rgb(45, 86, 96).lerp_to_gamma(Color32::from_rgb(96, 158, 172), touched);
        let grip_area = Rect::from_x_y_ranges(
            bar.left() + 5.0 - half..=bar.left() + 5.0 + half,
            place + 2.0..=place + grip_height - 2.0,
        );
        marks.rect_filled(grip_area, half, color);
        self.draw_progress(ui, area);
    }

    /// A thin line along the top that fills while the file is counted, then fades away.
    fn draw_progress(&self, ui: &Ui, area: Rect) {
        let counting = ui
            .ctx()
            .animate_bool_with_time(ui.scope_id().with("counting"), self.doc.indexed_in().is_none(), 0.5);
        let line = Rect::from_min_size(area.min, vec2(area.width() * self.doc.progress(), 3.0));
        ui.painter().rect_filled(line, 0.0, AMBER.gamma_multiply(counting));
    }

    /// One mark per pixel of the bar at most, however many matches there are.
    fn draw_marks(&self, painter: &egui::Painter, bar: Rect, found: &[usize]) {
        let per_pixel = (self.doc.bytes().len() as f64 / f64::from(bar.height())).max(1.0);
        let mut next = 0;
        while let Some(&at) = found.get(next) {
            let pixel = (at as f64 / per_pixel) as usize;
            let y = bar.top() + pixel as f32;
            painter.rect_filled(Rect::from_min_size(pos2(bar.right() - 4.0, y), vec2(4.0, 2.0)), 0.0, AMBER);
            let past = ((pixel + 1) as f64 * per_pixel) as usize;
            next += found[next..].partition_point(|&other| other < past).max(1);
        }
    }

    /// Scrolls sideways if a match is outside the window.
    fn show_column(&mut self, at: usize, letter: f32, width: f32) {
        let Some(row) = self.doc.row_of(at) else { return };
        let Some(row) = self.doc.read(row, 1).pop() else { return };
        let before = at.saturating_sub(row.start).min(row.bytes.len());
        let column = String::from_utf8_lossy(&row.bytes[..before])
            .chars()
            .map(|c| if c == '\t' { 4 } else { 1 })
            .sum::<usize>() as f32
            * letter;
        if column < self.left || column > self.left + width - 20.0 * letter {
            self.left = (column - width / 3.0).max(0.0);
        }
    }

    fn copy(&self) -> Result<String, &'static str> {
        let Some(selection) = self.selected else {
            return Err("Select something first: drag over it, or double-click a word.");
        };
        let mut range = selection.range();
        if range.is_empty() {
            range = self.doc.read_at(&[self.doc.start_of_row(range.start)])[0].range();
        }
        let bytes = self.doc.bytes();
        let Some(search) = self.filter() else {
            if range.len() > MAX_COPY {
                return Err(TOO_MUCH);
            }
            return Ok(String::from_utf8_lossy(&bytes[range]).into_owned());
        };
        // While filtering, only what is on the list, not the hidden lines in between.
        let found = search.found.lock().unwrap();
        let from = found.rows.partition_point(|&row| row < self.doc.start_of_row(range.start));
        let rows = &found.rows[from..found.rows.partition_point(|&row| row < range.end).max(from)];
        let mut text = String::new();
        for &row in rows {
            let here = self.doc.read_at(&[row])[0].range();
            let (from, to) = (here.start.max(range.start), here.end.min(range.end));
            text += &String::from_utf8_lossy(&bytes[from.min(to)..to]);
            if range.end > here.end {
                text.push('\n');
            }
            if text.len() > MAX_COPY {
                return Err(TOO_MUCH);
            }
        }
        Ok(text)
    }
}

/// The visible part of a row, colored. A row can hold 8,000 letters, so only what fits on screen is laid out.
fn layout(row: &Row, search: Option<&Search>, skipped: usize, columns: usize) -> LayoutJob {
    let text = row.text().replace('\t', &" ".repeat(TAB));
    let mut looks = colors(&text);
    if let Some(search) = search {
        for found in search.regex.find_iter(text.as_bytes()) {
            looks[found.range()].iter_mut().for_each(|look| look.1 = true);
        }
    }
    let mut ends = text.char_indices().map(|(at, _)| at).chain([text.len()]).skip(skipped);
    let start = ends.next().unwrap_or(text.len());
    let end = ends.take(columns).last().unwrap_or(start);
    let mut job = LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    let mut from = start;
    while from < end {
        let look = looks[from];
        let mut to = from + looks[from..end].iter().take_while(|other| **other == look).count();
        while !text.is_char_boundary(to) {
            to += 1;
        }
        let (color, background) = if look.1 { (BACK, AMBER) } else { (look.0, Color32::TRANSPARENT) };
        job.append(
            &text[from..to],
            0.0,
            TextFormat {
                font_id: FONT,
                color,
                background,
                ..Default::default()
            },
        );
        from = to;
    }
    job
}

/// A color for every byte: keys, texts, numbers and log levels. Works on one row at a time, for JSON, CSV and logs alike.
fn colors(text: &str) -> Vec<(Color32, bool)> {
    let bytes = text.as_bytes();
    let mut looks = vec![(TEXT, false); bytes.len()];
    let mut at = 0;
    // A row cut out of a long line can start inside a text: then its first quote is a closing one.
    if let Some(quote) = bytes.iter().position(|&b| b == b'"') {
        let after = bytes[quote + 1..].trim_ascii_start().first();
        if quote > 0
            && !matches!(bytes[quote - 1], b':' | b',' | b'{' | b'[' | b' ' | b'=')
            && matches!(after, Some(b',' | b':' | b'}' | b']'))
        {
            at = quote + 1;
            looks[..at].fill((if after == Some(&b':') { ICE } else { GREEN }, false));
        }
    }
    while at < bytes.len() {
        let start = at;
        let color = match bytes[at] {
            b'"' => {
                at += 1;
                while at < bytes.len() && bytes[at] != b'"' {
                    at += if bytes[at] == b'\\' { 2 } else { 1 };
                }
                at = (at + 1).min(bytes.len());
                if bytes[at..].trim_ascii_start().starts_with(b":") {
                    ICE
                } else {
                    GREEN
                }
            }
            b'0'..=b'9' => {
                at += bytes[at..].iter().take_while(|b| b.is_ascii_alphanumeric() || **b == b'.').count();
                AMBER
            }
            b if b.is_ascii_alphabetic() => {
                at += bytes[at..].iter().take_while(|b| b.is_ascii_alphanumeric() || **b == b'_').count();
                match &bytes[start..at] {
                    b"ERROR" | b"FATAL" | b"CRITICAL" | b"PANIC" => RED,
                    b"WARN" | b"WARNING" => AMBER,
                    b"INFO" | b"DEBUG" | b"TRACE" => MUTED,
                    b"true" | b"false" | b"null" => AMBER,
                    _ => TEXT,
                }
            }
            _ => {
                at += 1;
                continue;
            }
        };
        looks[start..at].fill((color, false));
    }
    looks
}

fn lines(n: u64) -> String {
    format!("{} {}", number(n), if n == 1 { "line" } else { "lines" })
}

fn number(n: u64) -> String {
    let digits = n.to_string();
    let mut text = String::with_capacity(digits.len() * 4 / 3);
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

fn size(bytes: usize) -> String {
    match bytes as f64 {
        b if b < 1e3 => format!("{b} bytes"),
        b if b < 1e6 => format!("{:.0} KB", b / 1e3),
        b if b < 1e9 => format!("{:.1} MB", b / 1e6),
        b => format!("{:.2} GB", b / 1e9),
    }
}

fn time(duration: Duration) -> String {
    match duration.as_secs_f64() {
        s if s < 0.001 => "less than 1 ms".into(),
        s if s < 1.0 => format!("{:.0} ms", s * 1e3),
        s => format!("{s:.1} s"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::PointerButton;

    /// The window without a screen: sends input, returns the text that would be drawn.
    struct Window {
        ctx: egui::Context,
        app: App,
        copied: Option<String>,
        drawn: Vec<(Pos2, Arc<egui::Galley>)>,
    }

    impl Window {
        fn open(content: &str) -> (Self, tempfile::NamedTempFile) {
            let file = tempfile::NamedTempFile::new().unwrap();
            std::fs::write(file.path(), content).unwrap();
            let mut window = Self {
                ctx: egui::Context::default(),
                app: App::default(),
                copied: None,
                drawn: vec![],
            };
            style(&window.ctx);
            window.app.open(file.path(), &window.ctx);
            window.settle();
            (window, file)
        }

        fn frame(&mut self, events: Vec<Event>) -> String {
            let modifiers = events.iter().find_map(|e| match e {
                Event::Key { modifiers, .. } | Event::PointerButton { modifiers, .. } => Some(*modifiers),
                _ => None,
            });
            let events = [vec![Event::ModifiersChanged(modifiers.unwrap_or_default())], events].concat();
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 600.0))),
                events,
                ..Default::default()
            };
            let mut output = self.ctx.clone().run_ui(input, |ui| self.app.show(ui));
            output.textures_delta.clear(); // there is no graphics card to send them to
            for command in output.platform_output.commands {
                if let egui::OutputCommand::CopyText(text) = command {
                    self.copied = Some(text);
                }
            }
            fn text(shape: &egui::Shape, all: &mut Vec<(Pos2, Arc<egui::Galley>)>) {
                match shape {
                    egui::Shape::Text(t) => all.push((t.pos, t.galley.clone())),
                    egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| text(s, all)),
                    _ => {}
                }
            }
            self.drawn.clear();
            output.shapes.iter().for_each(|s| text(&s.shape, &mut self.drawn));
            self.drawn.iter().map(|(_, galley)| format!("{}\n", galley.text())).collect()
        }

        /// Lets the background work and any waiting search finish.
        fn settle(&mut self) -> String {
            loop {
                let screen = self.frame(vec![]);
                let file = self.app.file.as_ref().unwrap();
                let searched = file.search.as_ref().is_none_or(|s| s.covers(&file.doc)) && !file.fresh;
                if self.app.typed.is_none() && file.doc.indexed_in().is_some() && searched && file.target.is_none() && file.glide == 0.0 {
                    self.frame(vec![]);
                    return screen + &self.frame(vec![]);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }

        fn key(&mut self, key: Key, modifiers: Modifiers) {
            self.frame(vec![Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }]);
        }

        /// The middle of the left edge of some text on the screen.
        fn find(&self, text: &str) -> Pos2 {
            let (pos, galley, at) = self
                .drawn
                .iter()
                .find_map(|(pos, g)| Some((*pos, g, g.text().find(text)?)))
                .expect(text);
            let column = galley.text()[..at].chars().count();
            pos + galley.pos_from_cursor(egui::text::CCursor::new(column)).left_center().to_vec2()
        }

        fn button(&mut self, at: Pos2, button: PointerButton, pressed: bool, modifiers: Modifiers) {
            self.frame(vec![
                Event::PointerMoved(at),
                Event::PointerButton {
                    pos: at,
                    button,
                    pressed,
                    modifiers,
                },
            ]);
        }

        fn click(&mut self, at: Pos2, modifiers: Modifiers) {
            self.button(at, PointerButton::Primary, true, modifiers);
            self.button(at, PointerButton::Primary, false, modifiers);
        }

        /// Selects by dragging, copies, and returns the copy.
        fn drag(&mut self, from: Pos2, to: Pos2) -> String {
            self.button(from, PointerButton::Primary, true, Modifiers::NONE);
            self.frame(vec![Event::PointerMoved(from.lerp(to, 0.5))]);
            self.frame(vec![Event::PointerMoved(to)]);
            self.button(to, PointerButton::Primary, false, Modifiers::NONE);
            self.copy()
        }

        fn copy(&mut self) -> String {
            self.frame(vec![Event::Copy]);
            // Long enough that the next click is not a double click.
            for _ in 0..40 {
                self.frame(vec![]);
            }
            self.copied.take().expect("nothing was copied")
        }
    }

    fn log(lines: usize) -> String {
        (1..=lines)
            .map(|n| format!("row {n} {}\n", if n % 1000 == 777 { "NEEDLE" } else { "hay" }))
            .collect()
    }

    #[test]
    fn scrolls_to_the_end_and_goes_to_a_line() {
        let (mut window, _file) = Window::open(&log(50_000));
        let screen = window.settle();
        assert!(screen.contains("row 1 hay") && screen.contains("Counted 50,000 lines"), "{screen}");
        window.key(Key::End, Modifiers::NONE);
        assert!(window.settle().contains("row 50000 hay"));
        window.app.line = "12,345".into();
        window.key(Key::G, Modifiers::COMMAND);
        window.frame(vec![]);
        window.key(Key::Enter, Modifiers::NONE);
        assert!(window.settle().contains("row 12345 hay"));
    }

    #[test]
    fn finds_and_steps_through_matches() {
        let (mut window, _file) = Window::open(&log(50_000));
        window.key(Key::F, Modifiers::COMMAND);
        window.frame(vec![Event::Text("needle".into())]);
        let screen = window.settle();
        assert!(screen.contains("row 777 ") && screen.contains("1 of 50"), "{screen}");
        window.key(Key::Enter, Modifiers::NONE);
        let screen = window.settle();
        assert!(screen.contains("row 1777 ") && screen.contains("2 of 50"), "{screen}");
        window.key(Key::Enter, Modifiers::SHIFT);
        window.key(Key::Enter, Modifiers::SHIFT);
        let screen = window.settle();
        assert!(screen.contains("row 49777 ") && screen.contains("50 of 50"), "{screen}");
    }

    /// Adds to the file like another program would, and waits until it shows.
    fn grow(window: &mut Window, file: &tempfile::NamedTempFile, text: &str) -> String {
        use std::io::Write;
        std::fs::OpenOptions::new()
            .append(true)
            .open(file.path())
            .unwrap()
            .write_all(text.as_bytes())
            .unwrap();
        let length = file.path().metadata().unwrap().len() as usize;
        while window.app.file.as_ref().unwrap().doc.bytes().len() != length {
            window.frame(vec![]);
            std::thread::sleep(Duration::from_millis(5));
        }
        window.settle()
    }

    #[test]
    fn follows_a_growing_file_until_someone_scrolls_away() {
        let (mut window, file) = Window::open(&log(5000));
        assert!(
            !grow(&mut window, &file, "quiet news\n").contains("quiet news"),
            "moved without being asked"
        );
        window.key(Key::E, Modifiers::COMMAND);
        assert!(grow(&mut window, &file, "first news\n").contains("first news"));
        assert!(grow(&mut window, &file, "second news\n").contains("second news"));
        window.key(Key::PageUp, Modifiers::NONE);
        let screen = grow(&mut window, &file, "third news\n");
        assert!(!screen.contains("third news") && screen.contains("Counted 5,004 lines"), "{screen}");
        window.key(Key::End, Modifiers::NONE);
        assert!(window.settle().contains("third news"));
        assert!(grow(&mut window, &file, "fourth news\n").contains("fourth news"));
    }

    #[test]
    fn shows_only_matching_lines_and_the_way_back() {
        let (mut window, _file) = Window::open(&log(50_000));
        window.key(Key::F, Modifiers::COMMAND);
        window.frame(vec![Event::Text("needle".into())]);
        window.settle();
        window.key(Key::M, Modifiers::COMMAND);
        let screen = window.settle();
        assert!(
            screen.contains("50 lines") && screen.contains("row 777 ") && screen.contains("row 1777 "),
            "{screen}"
        );
        assert!(!screen.contains("hay"), "{screen}");
        let (first, last) = (
            window.find("NEEDLE"),
            window.drawn.iter().filter(|(_, g)| g.text().contains("NEEDLE")).nth(2).unwrap().0,
        );
        assert_eq!(
            window.drag(first, last + vec2(2.0, 5.0)),
            "NEEDLE\nrow 1777 NEEDLE\n",
            "hidden lines were copied too"
        );
        window.click(window.find("row 1777"), Modifiers::NONE);
        let copied = window.copy();
        assert_eq!(copied, "row 1777 NEEDLE");
        window.key(Key::M, Modifiers::COMMAND);
        let screen = window.settle();
        assert!(screen.contains(&copied) && screen.contains("hay"), "{copied} is lost in {screen}");
    }

    #[test]
    fn filters_and_follows_at_the_same_time() {
        let (mut window, file) = Window::open(&log(5000));
        window.key(Key::E, Modifiers::COMMAND);
        window.key(Key::M, Modifiers::COMMAND);
        window.key(Key::F, Modifiers::COMMAND);
        window.frame(vec![Event::Text("alarm".into())]);
        assert!(window.settle().contains("No line matches"));
        for n in 1..=60 {
            let screen = grow(&mut window, &file, &format!("nothing here\nALARM {n}!\nall fine\n"));
            assert!(
                screen.contains(&format!("ALARM {n}!")) && !screen.contains("nothing here"),
                "{screen}"
            );
        }
    }

    #[test]
    fn slides_a_short_way_and_lands_exactly() {
        let (mut window, _file) = Window::open(&log(50_000));
        window.key(Key::PageDown, Modifiers::NONE);
        let file = window.app.file.as_ref().unwrap();
        assert!(file.top > 5.0 && file.glide < -3.0, "top {} glide {}", file.top, file.glide);
        window.key(Key::End, Modifiers::NONE);
        assert!(window.app.file.as_ref().unwrap().glide.abs() <= GLIDE);
        assert!(window.settle().contains("row 50000 hay"));
        window.key(Key::Home, Modifiers::NONE);
        assert!(window.settle().contains("row 1 hay"));
    }

    #[test]
    fn the_welcome_screen_moves_and_offers_to_open_a_file() {
        let mut window = Window {
            ctx: egui::Context::default(),
            app: App::default(),
            copied: None,
            drawn: vec![],
        };
        style(&window.ctx);
        let screen = window.frame(vec![Event::PointerMoved(pos2(100.0, 200.0))]);
        assert!(
            screen.contains("Drop a huge file here") && screen.contains("Open a file"),
            "{screen}"
        );
        window.frame(vec![Event::PointerMoved(pos2(900.0, 500.0))]);
        let first = window.app.lens.unwrap();
        for _ in 0..200 {
            window.frame(vec![]);
        }
        let last = window.app.lens.unwrap();
        assert!(first.x < 400.0 && last.distance(pos2(900.0, 500.0)) < 2.0, "{first} {last}");
    }

    #[test]
    fn copies_exactly_what_was_dragged_over() {
        let (mut window, _file) = Window::open("id=42 user=amina ok\n\ttab é🔑漢 end\nlast\n");
        let (user, ok, tab, end) = (window.find("user"), window.find(" ok"), window.find("tab"), window.find(" end"));
        assert_eq!(window.drag(user, ok), "user=amina");
        assert_eq!(window.drag(ok, user), "user=amina", "backwards");
        assert_eq!(window.drag(ok, tab), " ok\n\t");
        assert_eq!(window.drag(window.find("é"), end), "é🔑漢");
        assert_eq!(
            window.drag(user, window.find("last") + vec2(900.0, 300.0)),
            "user=amina ok\n\ttab é🔑漢 end\nlast"
        );
    }

    #[test]
    fn clicks_pick_words_and_lines() {
        let (mut window, _file) = Window::open("{\"id\":\"a1b2-c3d4\",\"v\":0.50}\nsecond line\nthird line\n");
        let inside = window.find("2-c3") + vec2(3.0, 0.0);
        window.click(inside, Modifiers::NONE);
        window.click(inside, Modifiers::NONE);
        assert_eq!(window.copy(), "a1b2-c3d4");
        for _ in 0..3 {
            window.click(inside, Modifiers::NONE);
        }
        assert_eq!(window.copy(), "{\"id\":\"a1b2-c3d4\",\"v\":0.50}");
        window.click(window.find("nd line"), Modifiers::NONE);
        assert_eq!(window.copy(), "second line", "a simple click stands for its line");
        window.click(window.find("nd line"), Modifiers::NONE);
        window.click(window.find("ird"), Modifiers::SHIFT);
        assert_eq!(window.copy(), "nd line\nth");
        // On the line numbers, whole lines.
        let number = |window: &Window, text: &str| pos2(12.0, window.find(text).y);
        window.click(number(&window, "second"), Modifiers::NONE);
        window.click(number(&window, "third"), Modifiers::SHIFT);
        assert_eq!(window.copy(), "second line\nthird line");
    }

    #[test]
    fn the_right_mouse_button_offers_to_copy() {
        let (mut window, _file) = Window::open("one two three\nfour\n");
        assert_eq!(window.drag(window.find("two"), window.find(" three")), "two");
        for (at, label, expected) in [("wo", "Copy", "two"), ("our", "Copy line", "four")] {
            let at = window.find(at);
            window.button(at, PointerButton::Secondary, true, Modifiers::NONE);
            window.button(at, PointerButton::Secondary, false, Modifiers::NONE);
            for _ in 0..20 {
                window.frame(vec![]);
            }
            let item = window
                .drawn
                .iter()
                .rev()
                .find(|(_, g)| g.text() == label)
                .map(|(p, _)| *p)
                .expect(label);
            window.click(item + vec2(4.0, 6.0), Modifiers::NONE);
            assert_eq!(window.copied.take().as_deref(), Some(expected));
            for _ in 0..40 {
                window.frame(vec![]);
            }
        }
    }

    #[test]
    fn dragging_past_the_edge_scrolls_on() {
        let (mut window, _file) = Window::open(&log(5000));
        window.button(window.find("row 1 "), PointerButton::Primary, true, Modifiers::NONE);
        for _ in 0..120 {
            window.frame(vec![Event::PointerMoved(pos2(400.0, 590.0))]);
        }
        window.button(pos2(400.0, 590.0), PointerButton::Primary, false, Modifiers::NONE);
        let copied = window.copy();
        assert!(
            copied.starts_with("row 1 hay\nrow 2 hay\n") && copied.lines().count() > 40,
            "{}",
            copied.lines().count()
        );
    }

    #[test]
    fn a_row_that_starts_inside_a_text_keeps_the_right_colors() {
        let text = r#"mina","city":"Oslo""#;
        let color = |part: &str| colors(text)[text.find(part).unwrap()].0;
        assert_eq!((color("mina"), color("city"), color("Oslo")), (GREEN, ICE, GREEN));
    }

    #[test]
    fn colors_never_split_a_letter_or_run_past_the_end() {
        for text in ["", "\"", "\"\\", "\"é\\é\": 12é", "漢ERROR 1.5x\"", "{\"a\" : true}"] {
            assert_eq!(colors(text).len(), text.len());
            for skipped in 0..5 {
                layout(
                    &Row {
                        start: 0,
                        at: 0,
                        bytes: text.as_bytes(),
                        line: None,
                    },
                    None,
                    skipped,
                    3,
                );
            }
        }
    }
}
