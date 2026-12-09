//! Application state: the library, the open note, tools and their colours,
//! undo, saving, and what every key and button does. Drawing the shell
//! lives in `views.rs`, the pages in `canvas.rs`; both record actions as an
//! `Intent`. Input is sorted here into pen, finger and mouse before egui sees it.

use crate::doc::{self, Library, Note, Page, Paper, Stroke, TextBox, Tone};
use crate::pen::{self, Pen, Phase};
use crate::touch::{self, FingerMove, Touches};
use crate::theme::{Palette, Watcher};
use eframe::egui::emath::{normalized_angle, Rot2};
use eframe::egui::{self, Pos2, Vec2};
use serde::{Deserialize, Serialize};
use std::f32::consts::FRAC_PI_2;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Tool {
    Pen,
    Marker,
    Eraser,
    Lasso,
    Text,
}

impl Tool {
    pub fn label(self) -> &'static str {
        match self {
            Tool::Pen => "Pen",
            Tool::Marker => "Highlighter",
            Tool::Eraser => "Eraser",
            Tool::Lasso => "Lasso",
            Tool::Text => "Text",
        }
    }
}

/// Which notes the sidebar lists.
#[derive(Clone, PartialEq, Debug)]
pub enum Folder {
    All,
    Favorites,
    Notebook(String),
}

/// Tool settings, kept between runs.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub tool: Tool,
    pub pen_color: [u8; 4],
    pub pen_custom: [u8; 4],
    pub pen_sizes: [f32; 3],
    pub pen_slot: usize,
    pub marker_color: [u8; 4],
    pub marker_custom: [u8; 4],
    pub marker_size: f32,
    pub eraser_size: f32,
    pub erase_whole: bool,
    pub text_size: f32,
    pub pressure: bool,
    pub finger_draws: bool,
    pub paper: Paper,
    pub tone: Tone,
    pub sidebar: bool,
    /// The floating pen palette at the bottom of the page.
    pub tools_shown: bool,
    pub last_note: Option<String>,
    /// How far turned notes are turned, by id, in radians.
    pub turns: std::collections::HashMap<String, f32>,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            tool: Tool::Pen,
            pen_color: doc::AUTO,
            pen_custom: [0x8e, 0x44, 0xad, 0xff],
            pen_sizes: [1.6, 2.6, 5.0],
            pen_slot: 1,
            marker_color: doc::YELLOW_HL,
            marker_custom: [0xff, 0x9f, 0x43, 0xff],
            marker_size: 20.0,
            eraser_size: 14.0,
            erase_whole: true,
            text_size: 20.0,
            pressure: true,
            finger_draws: false,
            paper: Paper::Squared,
            tone: Tone::Dark,
            sidebar: true,
            tools_shown: true,
            last_note: None,
            turns: Default::default(),
        }
    }
}

impl Prefs {
    pub fn pen_size(&self) -> f32 {
        self.pen_sizes[self.pen_slot.min(2)]
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Source {
    Mouse,
    Touch,
    Pen,
}

/// One input report this frame, in egui points.
#[derive(Clone, Copy, Debug)]
pub struct Sample {
    pub phase: Phase,
    pub pos: Pos2,
    pub pressure: f32,
    pub source: Source,
    pub eraser: bool,
}

pub enum Step {
    Page(usize, Page),
}

#[derive(Clone, Default)]
pub struct Selection {
    pub page: usize,
    pub strokes: Vec<usize>,
    pub texts: Vec<usize>,
    pub pictures: Vec<usize>,
}

impl Selection {
    pub fn is_empty(&self) -> bool {
        self.strokes.is_empty() && self.texts.is_empty() && self.pictures.is_empty()
    }
}

pub enum Gesture {
    None,
    Draw { page: usize, stroke: Stroke, source: Source },
    Erase { page: usize, source: Source, whole: bool },
    Lasso { page: usize, pts: Vec<Pos2>, source: Source },
    Move { page: usize, last: Pos2, source: Source },
    /// Growing or shrinking the selection from its corner, from the page as it was.
    Resize { page: usize, anchor: Pos2, corner: Pos2, orig: Box<Page>, source: Source },
}

impl Gesture {
    pub fn source(&self) -> Option<Source> {
        match self {
            Gesture::None => None,
            Gesture::Draw { source, .. } | Gesture::Erase { source, .. } | Gesture::Lasso { source, .. } | Gesture::Move { source, .. } | Gesture::Resize { source, .. } => Some(*source),
        }
    }
}

/// Where a note chosen in the note chooser goes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PickFor {
    /// Next to the open note.
    Beside,
    /// Instead of the note in use, or the other one.
    Live,
    Other,
}

/// One of two notes side by side, while the other one is being used.
pub struct Pane {
    pub cur: String,
    view: View,
    undo: Vec<Step>,
    redo: Vec<Step>,
    selection: Option<Selection>,
}

#[derive(Clone, Copy)]
pub struct View {
    pub zoom: f32,
    /// The document point at the canvas's top-left corner.
    pub off: Vec2,
    /// How far the sheet is turned clockwise, in radians; `twist` is that before it catches on the straight angles.
    pub rot: f32,
    twist: f32,
    /// Go to where the writing starts (when a note opens).
    pub fit: bool,
    /// Zoom out to show all of the writing.
    pub show_all: bool,
}

impl View {
    /// Zooms keeping `at` in place; `origin` is the canvas's corner on screen.
    pub fn zoom_at(&mut self, f: f32, at: Pos2, origin: Pos2) {
        let d = self.off + self.back(at - origin);
        self.zoom = (self.zoom * f).clamp(0.1, 6.0);
        self.off = d - self.back(at - origin);
    }

    /// Turns to an angle keeping `at` in place.
    pub fn turn_to(&mut self, angle: f32, at: Pos2, origin: Pos2) {
        let d = self.off + self.back(at - origin);
        self.rot = normalized_angle(angle);
        self.twist = self.rot;
        self.off = d - self.back(at - origin);
    }

    pub fn turned(&self) -> Rot2 {
        Rot2::from_angle(self.rot)
    }

    /// A distance on screen as one on the sheet.
    pub fn back(&self, d: Vec2) -> Vec2 {
        self.turned().inverse() * d / self.zoom
    }

    pub fn pan(&mut self, by: Vec2) {
        self.off -= self.back(by);
    }

    pub fn finger(&mut self, m: FingerMove, origin: Pos2) {
        self.pan(m.by);
        self.zoom_at(m.zoom, m.at, origin);
        if m.turn != 0.0 {
            // Straight and sideways catch a little.
            let twist = normalized_angle(self.twist + m.turn);
            let straight = (twist / FRAC_PI_2).round() * FRAC_PI_2;
            self.turn_to(if (twist - straight).abs() < SNAP { straight } else { twist }, m.at, origin);
            self.twist = twist;
        }
    }
}

/// This far from straight the sheet is straight.
const SNAP: f32 = 0.07;

#[derive(Clone, Debug)]
pub enum Intent {
    NewNote(Option<String>),
    NewNotebook,
    Open(String),
    /// Open a note next to the open one, or the latest other note, or close the second one.
    OpenBeside(String),
    ToggleSplit,
    /// Choose a note in the big list, to go there.
    Pick(PickFor),
    Chosen(String),
    /// Use the other of two notes side by side.
    OtherPane,
    /// Close one of two notes: the one in use (true) or the other.
    ClosePane(bool),
    Rename(RenameWhat),
    RenameNow(RenameWhat, String),
    DeleteNote(String),
    DeleteNoteNow(String),
    DeleteNotebook(String),
    DeleteNotebookNow(String),
    MoveNote(String, String),
    Favorite(String),
    Export(String),
    OpenExports,
    /// Pick a PDF to write on.
    OpenPdf,
    /// Put a picture in the open note.
    AddPicture,
    /// Pick the pen's (or, true, the highlighter's) colour from anywhere on the screen.
    PickColor(bool),
    /// Try again with this password.
    PdfPassword(PathBuf, String),
    Undo,
    Redo,
    SetTool(Tool),
    SetPaper(Paper),
    Save,
    /// Quitting with unsaved notes: save them, or leave the files as they were.
    QuitSave,
    QuitDiscard,
    ToggleTools,
    /// Show one folder's notes in the sidebar, or the folder list (None).
    ShowFolder(Option<Folder>),
    /// Zoom by a factor, or (None) show all of the writing.
    PageZoom(Option<f32>),
    /// Turn the sheet by an angle, or (None) straight again.
    Turn(Option<f32>),
    ToggleSidebar,
    ToggleFinger,
    TogglePressure,
    ToggleEraseWhole,
    SelDelete,
    SelDuplicate,
    SelRecolor,
    Copy,
    Cut,
    Paste,
    FocusSearch,
    Palette,
    Zoom(f32),
    Quit,
}

#[derive(Clone, Debug)]
pub enum RenameWhat {
    Note(String),
    Notebook(String),
    NewNotebook,
}

pub struct Confirm {
    pub title: String,
    pub body: String,
    pub ok: String,
    pub then: Intent,
}

pub struct App {
    pub pal: Palette,
    watcher: Watcher,
    last_poll: Instant,
    pub ctx: egui::Context,
    pub lib: Library,
    pub cur: String,
    /// The second note, when two are side by side; the one in use comes first or second.
    pub other: Option<Pane>,
    pub first: bool,
    pub other_rect: egui::Rect,
    /// The note chooser is open, and what it's searching for.
    pub pick: Option<PickFor>,
    pub pick_query: String,
    pub prefs: Prefs,
    pub view: View,
    /// The page under the middle of the canvas.
    pub page: usize,
    pub gesture: Gesture,
    pub selection: Option<Selection>,
    clipboard: Option<(Vec<Stroke>, Vec<TextBox>, Vec<doc::Picture>)>,
    /// A picture being chosen for a note, and a colour being picked from the screen (for the highlighter: true).
    picture_job: Option<(String, Receiver<Result<Option<(String, u32, u32)>, String>>)>,
    colour_job: Option<(bool, Receiver<Result<Option<[u8; 4]>, String>>)>,
    pub editing: Option<(usize, usize)>,
    /// Counts text boxes opened for typing, so a new one gets the keyboard.
    pub edit_gen: u64,
    undo: Vec<Step>,
    redo: Vec<Step>,
    pub search: String,
    pub folder: Option<Folder>,
    pub focus_search: bool,
    pub confirm: Option<Confirm>,
    pub rename: Option<(RenameWhat, String)>,
    /// Asking whether to save before quitting.
    pub quit_ask: bool,
    /// A protected PDF waiting for its password: what's typed, and whether the last one was wrong.
    pub pdf_ask: Option<(PathBuf, String, bool)>,
    pdf_job: Option<Receiver<crate::pdf::Msg>>,
    pub pdf: std::cell::RefCell<crate::pdf::Textures>,
    pub palette_open: bool,
    pub palette_query: String,
    pub palette_sel: usize,
    pub toast: Option<(String, bool, Instant)>,
    pub pen: Option<Pen>,
    pub samples: Vec<Sample>,
    /// Where a hovering pen or mouse is, for the brush outline.
    pub hover: Option<(Pos2, Source, bool)>,
    pen_near: bool,
    last_pen: Option<Instant>,
    mouse_down: bool,
    touches: Touches,
    /// While touches on the sheet may still be a palm: the note, its view and undo count before them.
    palm: Option<(String, View, u64)>,
    /// How many times something was put on the undo list.
    pushes: u64,
    focused: bool,
    /// So many fingers just tapped the canvas.
    pub tap: Option<usize>,
    pub finger_moves: Vec<FingerMove>,
    /// Where fingers may move the sheet.
    pub canvas_rect: egui::Rect,
    pub pen_seen: bool,
    /// The phone as a drawing tablet, through Oxidroid.
    pub tablet: Option<crate::tablet::Tablet>,
    shot: Option<(PathBuf, u32)>,
    shot_rx: Option<Receiver<Result<(), String>>>,
    quitting: bool,
}

const UNDO_DEPTH: usize = 80;

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, shot: Option<PathBuf>, open_pdf: Option<PathBuf>) -> Self {
        crate::views::install_fonts(&cc.egui_ctx);
        let watcher = Watcher::new();
        watcher.palette.apply(&cc.egui_ctx);
        let (lib, errors) = if shot.is_some() { (doc::demo(), vec![]) } else { Library::load(crate::data_dir()) };
        let prefs: Prefs = if shot.is_some() { Prefs::default() } else { std::fs::read(crate::config_file("settings.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default() };
        let pdf_dir = lib.pdf_dir();
        let cur = prefs.last_note.clone().filter(|id| lib.index(id).is_some()).unwrap_or_else(|| lib.notes[0].id.clone());
        let mut app = Self {
            pal: watcher.palette,
            watcher,
            last_poll: Instant::now(),
            ctx: cc.egui_ctx.clone(),
            lib,
            cur,
            other: None,
            first: true,
            other_rect: egui::Rect::NOTHING,
            pick: None,
            pick_query: String::new(),
            prefs,
            view: View { zoom: 1.0, off: Vec2::ZERO, rot: 0.0, twist: 0.0, fit: true, show_all: false },
            page: 0,
            gesture: Gesture::None,
            selection: None,
            clipboard: None,
            picture_job: None,
            colour_job: None,
            editing: None,
            edit_gen: 0,
            undo: vec![],
            redo: vec![],
            search: String::new(),
            folder: None,
            focus_search: false,
            confirm: None,
            rename: None,
            quit_ask: false,
            pdf_ask: None,
            pdf_job: None,
            pdf: crate::pdf::Textures::new(pdf_dir).into(),
            palette_open: false,
            palette_query: String::new(),
            palette_sel: 0,
            toast: None,
            pen: pen::start(cc),
            samples: vec![],
            hover: None,
            pen_near: false,
            last_pen: None,
            mouse_down: false,
            touches: Touches::default(),
            palm: None,
            pushes: 0,
            focused: true,
            tap: None,
            finger_moves: vec![],
            canvas_rect: egui::Rect::NOTHING,
            pen_seen: false,
            tablet: shot.is_none().then(|| crate::tablet::Tablet::start(&cc.egui_ctx)),
            shot: shot.map(|p| (p, 0)),
            shot_rx: None,
            quitting: false,
        };
        app.show_turn();
        app.folder = Some(Folder::Notebook(app.notebook()));
        if open_pdf.is_some() {
            app.start_pdf(open_pdf, String::new());
        }
        if let Some(e) = errors.first() {
            app.toast(e.clone(), false);
        }
        app
    }

    pub fn toast(&mut self, text: impl Into<String>, ok: bool) {
        self.toast = Some((text.into(), ok, Instant::now()));
    }

    pub fn note(&self) -> &Note {
        let i = self.lib.index(&self.cur).unwrap_or(0);
        &self.lib.notes[i]
    }

    pub fn note_mut(&mut self) -> &mut Note {
        let i = self.lib.index(&self.cur).unwrap_or(0);
        &mut self.lib.notes[i]
    }

    /// How many fingers are on the canvas.
    pub fn fingers(&self) -> usize {
        self.touches.sheet_fingers()
    }

    /// A dialog is open over everything.
    pub fn modal(&self) -> bool {
        self.confirm.is_some() || self.rename.is_some() || self.palette_open || self.quit_ask || self.pdf_ask.is_some() || self.pick.is_some()
    }

    pub fn pen_ready(&self) -> bool {
        pen::is_ready(&self.pen)
    }

    /// Remember the page as it is, before changing it.
    pub fn snapshot_page(&mut self, page: usize) {
        if let Some(p) = self.note().pages.get(page).cloned() {
            self.push_undo(Step::Page(page, p));
        }
    }

    fn push_undo(&mut self, s: Step) {
        self.pushes += 1;
        self.undo.push(s);
        if self.undo.len() > UNDO_DEPTH {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    fn undo_redo(&mut self, redo: bool) {
        let Some(step) = (if redo { self.redo.pop() } else { self.undo.pop() }) else { return };
        let back = {
            let note = self.note_mut();
            match step {
                Step::Page(i, p) if i < note.pages.len() => Step::Page(i, std::mem::replace(&mut note.pages[i], p)),
                Step::Page(i, p) => Step::Page(i, p),
            }
        };
        if redo { self.undo.push(back) } else { self.redo.push(back) }
        self.selection = None;
        self.editing = None;
        self.changed();
    }

    /// The open note changed: it has unsaved changes now (Ctrl+S, or asked when quitting).
    pub fn changed(&mut self) {
        self.note_mut().touch();
    }

    pub fn prefs_changed(&mut self) {
        self.save_prefs();
    }

    fn save_prefs(&mut self) {
        if self.shot.is_some() {
            return;
        }
        self.prefs.last_note = Some(self.cur.clone());
        let f = crate::config_file("settings.json");
        if let Some(d) = f.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if let Ok(b) = serde_json::to_vec_pretty(&self.prefs) {
            let _ = std::fs::write(f, b);
        }
    }

    pub fn save_all(&mut self) {
        if let Err(e) = self.lib.save_dirty() {
            self.toast(format!("Couldn't save: {e}"), false);
        }
    }

    fn open(&mut self, id: String) {
        if self.lib.index(&id).is_none() {
            return;
        }
        // A note is open once; the other side has it already.
        if self.other.as_ref().is_some_and(|o| o.cur == id) {
            self.use_other();
            return;
        }
        self.finish_edit();
        self.cur = id;
        self.undo.clear();
        self.redo.clear();
        self.selection = None;
        self.gesture = Gesture::None;
        self.view.fit = true;
        self.show_turn();
        self.page = 0;
        self.save_prefs();
    }

    /// Stop typing into a text box; an empty one goes away.
    pub fn finish_edit(&mut self) {
        if let Some((p, t)) = self.editing.take() {
            let note = self.note_mut();
            if note.pages.get(p).and_then(|pg| pg.texts.get(t)).is_some_and(|tb| tb.text.trim().is_empty()) {
                note.pages[p].texts.remove(t);
            }
        }
    }

    pub fn notebook(&self) -> String {
        self.note().notebook.clone()
    }

    /// Puts the other note in place of the one in use.
    fn swap(&mut self) {
        if let Some(o) = &mut self.other {
            std::mem::swap(&mut self.cur, &mut o.cur);
            std::mem::swap(&mut self.view, &mut o.view);
            std::mem::swap(&mut self.undo, &mut o.undo);
            std::mem::swap(&mut self.redo, &mut o.redo);
            std::mem::swap(&mut self.selection, &mut o.selection);
        }
    }

    fn use_other(&mut self) {
        if self.other.is_none() {
            return;
        }
        self.finish_edit();
        self.gesture = Gesture::None;
        self.swap();
        std::mem::swap(&mut self.canvas_rect, &mut self.other_rect);
        self.first = !self.first;
    }

    /// Draws the other note as if it were the open one.
    pub fn with_other(&mut self, draw: impl FnOnce(&mut Self)) {
        let (editing, gesture) = (self.editing.take(), std::mem::replace(&mut self.gesture, Gesture::None));
        self.swap();
        draw(self);
        self.swap();
        (self.editing, self.gesture) = (editing, gesture);
    }

    /// Moves the open note to one side, so another can open next to it.
    fn split(&mut self) {
        self.finish_edit();
        let fresh = View { zoom: 1.0, off: Vec2::ZERO, rot: 0.0, twist: 0.0, fit: true, show_all: false };
        let mut view = std::mem::replace(&mut self.view, fresh);
        view.fit = true;
        self.other = Some(Pane { cur: std::mem::take(&mut self.cur), view, undo: std::mem::take(&mut self.undo), redo: std::mem::take(&mut self.redo), selection: self.selection.take() });
        self.other_rect = egui::Rect::NOTHING;
        self.first = false;
    }

    fn unsplit(&mut self) {
        self.other = None;
        self.other_rect = egui::Rect::NOTHING;
        self.first = true;
        self.view.fit = true;
    }

    /// Something presses or scrolls here: if that's on the other note, it's the one in use now.
    fn aim(&mut self, ctx: &egui::Context, at: Pos2) {
        let busy = !matches!(self.gesture, Gesture::None) || self.touches.busy() || self.samples.iter().any(|s| matches!(s.phase, Phase::Down | Phase::Move));
        if !busy && self.other_rect.contains(at) && ctx.layer_id_at(at).is_none_or(|l| l.order == egui::Order::Background) {
            self.use_other();
        }
    }

    fn start_pdf(&mut self, path: Option<PathBuf>, password: String) {
        if self.pdf_job.is_some() {
            self.toast("A PDF is already being opened", false);
            return;
        }
        self.pdf_job = Some(crate::pdf::open(self.ctx.clone(), self.lib.pdf_dir(), path, password));
    }

    /// A chosen picture goes in the middle of what's on screen, no bigger than most of it, and is selected to move and resize.
    fn poll_picture(&mut self) {
        let Some(r) = self.picture_job.as_ref().and_then(|(_, rx)| rx.try_recv().ok()) else { return };
        let note = self.picture_job.take().map(|j| j.0).unwrap_or_default();
        match r {
            Ok(None) => {}
            Err(e) => self.toast(format!("Couldn't add the picture: {e}"), false),
            Ok(Some(_)) if note != self.cur => self.toast("Another note was opened meanwhile; open it again and add the picture there", false),
            Ok(Some((file, w, h))) => {
                let vis = crate::canvas::on_screen(self);
                let vis = if vis.is_positive() && vis.width().is_finite() { vis } else { egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(doc::PAGE_W, doc::PAGE_H)) };
                let f = (vis.width() * 0.6 / w as f32).min(vis.height() * 0.6 / h as f32).min(1.0);
                let r = egui::Rect::from_center_size(vis.center(), egui::vec2(w as f32 * f, h as f32 * f));
                self.finish_edit();
                self.snapshot_page(0);
                let pg = &mut self.note_mut().pages[0];
                pg.pictures.push(doc::Picture { file, rect: [r.min.x, r.min.y, r.width(), r.height()], px: w });
                let i = pg.pictures.len() - 1;
                self.selection = Some(Selection { page: 0, pictures: vec![i], ..Default::default() });
                self.prefs.tool = Tool::Lasso;
                self.changed();
                self.toast("Drag the picture to move it, its round corner to resize it", true);
            }
        }
    }

    fn poll_colour(&mut self) {
        let Some(r) = self.colour_job.as_ref().and_then(|(_, rx)| rx.try_recv().ok()) else { return };
        let marker = self.colour_job.take().is_some_and(|j| j.0);
        match r {
            Ok(Some(c)) => {
                let p = &mut self.prefs;
                if marker {
                    (p.marker_custom, p.marker_color) = (c, c);
                } else {
                    (p.pen_custom, p.pen_color) = (c, c);
                }
                self.save_prefs();
            }
            Ok(None) => {}
            Err(e) => self.toast(e, false),
        }
    }

    /// Follows a PDF that is being opened.
    fn poll_pdf(&mut self) {
        use crate::pdf::Msg;
        let Some(rx) = &self.pdf_job else { return };
        let msgs: Vec<Msg> = rx.try_iter().collect();
        for m in msgs {
            if !matches!(m, Msg::Progress(..)) {
                self.pdf_job = None;
            }
            match m {
                Msg::Cancelled => {}
                Msg::Progress(k, n) => self.toast(format!("Opening the PDF: page {k} of {n}"), true),
                Msg::Password(path, wrong) => {
                    self.toast = None;
                    self.pdf_ask = Some((path, String::new(), wrong));
                }
                Msg::Failed(e) => self.toast(format!("Couldn't open the PDF: {e}"), false),
                Msg::Done { id, title, pages } => {
                    let nb = self.notebook();
                    let title = self.unique_title(&title, &nb);
                    let mut n = Note::new(&title, &nb, Paper::Blank, self.prefs.tone);
                    n.id = id.clone();
                    n.pages[0].pdf = pages;
                    match self.lib.add_saved(n) {
                        Ok(()) => {
                            self.open(id);
                            self.toast(format!("{title} is in {nb}; write on it, then export it as a PDF again"), true);
                        }
                        Err(e) => self.toast(format!("Couldn't save the PDF: {e}"), false),
                    }
                }
            }
        }
    }

    /// Turn the sheet as the open note was left.
    fn show_turn(&mut self) {
        self.view.rot = self.prefs.turns.get(&self.cur).copied().filter(|a| a.is_finite()).unwrap_or(0.0);
        self.view.twist = self.view.rot;
    }

    /// Remember how the open note is turned; written with the settings.
    pub fn keep_turn(&mut self) {
        if self.view.rot == 0.0 {
            self.prefs.turns.remove(&self.cur);
        } else if self.prefs.turns.get(&self.cur) != Some(&self.view.rot) {
            self.prefs.turns.insert(self.cur.clone(), self.view.rot);
        }
    }

    fn unique_title(&self, base: &str, notebook: &str) -> String {
        let taken = |t: &str| self.lib.notes.iter().any(|n| n.notebook == notebook && n.title == t);
        if !taken(base) {
            return base.into();
        }
        (2..).map(|k| format!("{base} {k}")).find(|t| !taken(t)).unwrap()
    }

    pub fn apply(&mut self, intent: Intent) {
        match intent {
            Intent::NewNote(nb) => {
                let nb = nb.unwrap_or_else(|| self.notebook());
                let title = self.unique_title(&chrono::Local::now().format("Note %b %-d").to_string(), &nb);
                let n = Note::new(&title, &nb, self.prefs.paper, self.prefs.tone);
                let id = n.id.clone();
                self.lib.notes.insert(0, n);
                self.open(id);
                self.toast(format!("New note in {nb}; click its name at the top left to rename it"), true);
            }
            Intent::NewNotebook => self.rename = Some((RenameWhat::NewNotebook, String::new())),
            Intent::Open(id) => self.open(id),
            Intent::OpenBeside(id) => {
                if id == self.cur {
                    self.toast("That note is open already; choose another one to go next to it", true);
                } else if self.other.is_some() {
                    // It replaces the one not in use, unless it's there already.
                    self.use_other();
                    if id != self.cur {
                        self.open(id);
                    }
                } else {
                    self.split();
                    self.open(id);
                }
            }
            Intent::ToggleSplit => {
                if self.other.is_some() {
                    self.unsplit();
                    return;
                }
                // With nothing else to show, a new note goes next to it.
                if self.lib.notes.iter().all(|n| n.id == self.cur) {
                    let nb = self.notebook();
                    self.split();
                    self.apply(Intent::NewNote(Some(nb)));
                } else {
                    self.apply(Intent::Pick(PickFor::Beside));
                }
            }
            Intent::Pick(to) => {
                self.finish_edit();
                self.pick = Some(to);
                self.pick_query.clear();
            }
            Intent::Chosen(id) => {
                let Some(to) = self.pick.take() else { return };
                let other = self.other.as_ref().map(|o| o.cur.clone());
                match to {
                    PickFor::Beside if other.is_none() => self.apply(Intent::OpenBeside(id)),
                    // Chosen for this side from the other one: the two change places.
                    _ if Some(&id) == other.as_ref() && to != PickFor::Other || id == self.cur && to == PickFor::Other => {
                        self.finish_edit();
                        self.gesture = Gesture::None;
                        self.swap();
                    }
                    PickFor::Beside | PickFor::Other => {
                        self.use_other();
                        self.open(id);
                    }
                    PickFor::Live => self.open(id),
                }
            }
            Intent::OtherPane => self.use_other(),
            Intent::ClosePane(mine) => {
                if mine {
                    self.use_other();
                }
                self.unsplit();
            }
            Intent::Rename(w) => {
                let text = match &w {
                    RenameWhat::Note(id) => self.lib.index(id).map(|i| self.lib.notes[i].title.clone()).unwrap_or_default(),
                    RenameWhat::Notebook(n) => n.clone(),
                    RenameWhat::NewNotebook => String::new(),
                };
                self.rename = Some((w, text));
            }
            Intent::RenameNow(w, text) => {
                let text = text.trim().to_string();
                if text.is_empty() {
                    return;
                }
                match w {
                    RenameWhat::Note(id) => {
                        if let Some(i) = self.lib.index(&id) {
                            self.lib.notes[i].title = text;
                            self.lib.notes[i].touch();
                        }
                    }
                    RenameWhat::Notebook(old) => {
                        if self.lib.notebooks.contains(&text) && text != old {
                            self.toast(format!("There is already a notebook called {text}"), false);
                            return;
                        }
                        for n in self.lib.notebooks.iter_mut().filter(|n| **n == old) {
                            *n = text.clone();
                        }
                        for n in self.lib.notes.iter_mut().filter(|n| n.notebook == old) {
                            n.notebook = text.clone();
                            n.touch();
                        }
                    }
                    RenameWhat::NewNotebook => {
                        if !self.lib.notebooks.contains(&text) {
                            self.lib.notebooks.push(text.clone());
                        }
                        self.apply(Intent::NewNote(Some(text)));
                    }
                }
                self.save_meta();
                self.save_all();
            }
            Intent::DeleteNote(id) => {
                let Some(i) = self.lib.index(&id) else { return };
                let n = &self.lib.notes[i];
                self.confirm = Some(Confirm { title: format!("Delete {}?", n.title), body: "Everything written in it will be gone for good.".into(), ok: "Delete".into(), then: Intent::DeleteNoteNow(id) });
            }
            Intent::DeleteNoteNow(id) => {
                self.prefs.turns.remove(&id);
                if id == self.cur {
                    self.editing = None;
                    self.selection = None;
                }
                let nb = self.lib.index(&id).map(|i| self.lib.notes[i].notebook.clone()).unwrap_or_default();
                if let Err(e) = self.lib.delete_note(&id) {
                    self.toast(e, false);
                }
                if self.lib.notes.is_empty() {
                    let nb = if nb.is_empty() { self.lib.notebooks[0].clone() } else { nb.clone() };
                    self.lib.notes.push(Note::new("Untitled", &nb, self.prefs.paper, self.prefs.tone));
                }
                if id == self.cur {
                    let next = self.lib.notes.iter().find(|n| n.notebook == nb).unwrap_or(&self.lib.notes[0]).id.clone();
                    self.cur = String::new();
                    self.open(next);
                }
            }
            Intent::DeleteNotebook(name) => {
                let n = self.lib.notes.iter().filter(|x| x.notebook == name).count();
                if self.lib.notebooks.len() <= 1 {
                    self.toast("Keep at least one notebook", false);
                    return;
                }
                self.confirm = Some(Confirm { title: format!("Delete the notebook {name}?"), body: if n == 0 { "It has no notes.".into() } else { format!("Its {n} note{} will be gone for good.", if n == 1 { "" } else { "s" }) }, ok: "Delete".into(), then: Intent::DeleteNotebookNow(name) });
            }
            Intent::DeleteNotebookNow(name) => {
                let ids: Vec<String> = self.lib.notes.iter().filter(|x| x.notebook == name).map(|x| x.id.clone()).collect();
                self.lib.notebooks.retain(|n| *n != name);
                for id in ids {
                    self.apply(Intent::DeleteNoteNow(id));
                }
                self.save_meta();
            }
            Intent::MoveNote(id, nb) => {
                if let Some(i) = self.lib.index(&id) {
                    self.lib.notes[i].notebook = nb.clone();
                    self.lib.notes[i].touch();
                    self.toast(format!("Moved to {nb}"), true);
                }
            }
            Intent::Favorite(id) => {
                if let Some(i) = self.lib.index(&id) {
                    let n = &mut self.lib.notes[i];
                    n.favorite = !n.favorite;
                    n.dirty = true;
                }
            }
            Intent::Export(id) => {
                let Some(i) = self.lib.index(&id) else { return };
                let note = &self.lib.notes[i];
                let dir = export_dir();
                let safe: String = note.title.chars().map(|c| if c == '/' || c == '\0' { '-' } else { c }).collect();
                // Never over the PDF it was made from.
                let mark = if note.pages.iter().any(|p| !p.pdf.is_empty()) { " (notes)" } else { "" };
                let path = dir.join(format!("{}{mark}.pdf", safe.trim()));
                let r = doc::pdf(note, &self.lib.pdf_dir(), quarter_turns(self.prefs.turns.get(&id).copied().unwrap_or(0.0))).and_then(|b| std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&path, b)).map_err(|e| e.to_string()));
                match r {
                    Ok(()) => self.toast(format!("Exported to {}", crate::views::home_short(&path.display().to_string())), true),
                    Err(e) => self.toast(format!("Couldn't export: {e}"), false),
                }
            }
            Intent::OpenExports => {
                let dir = export_dir();
                let _ = std::fs::create_dir_all(&dir);
                std::process::Command::new("xdg-open").arg(dir).spawn().ok();
            }
            Intent::OpenPdf => self.start_pdf(None, String::new()),
            Intent::AddPicture => {
                if self.picture_job.is_none() {
                    self.picture_job = Some((self.cur.clone(), crate::pdf::pick_picture(self.ctx.clone(), self.lib.pdf_dir(), self.cur.clone())));
                }
            }
            Intent::PickColor(marker) => {
                if self.colour_job.is_none() {
                    self.colour_job = Some((marker, pick_colour(self.ctx.clone())));
                }
            }
            Intent::PdfPassword(path, password) => self.start_pdf(Some(path), password),
            Intent::Undo => self.undo_redo(false),
            Intent::Redo => self.undo_redo(true),
            Intent::SetTool(t) => {
                self.finish_edit();
                if t != Tool::Lasso {
                    self.selection = None;
                }
                self.prefs.tool = t;
                self.save_prefs();
            }
            Intent::SetPaper(paper) => {
                self.snapshot_page(0);
                self.note_mut().pages[0].paper = paper;
                self.prefs.paper = paper;
                self.save_prefs();
                self.changed();
            }
            Intent::ToggleTools => {
                self.prefs.tools_shown = !self.prefs.tools_shown;
                self.save_prefs();
            }
            Intent::ShowFolder(f) => self.folder = f,
            Intent::Save => {
                self.finish_edit();
                let n = self.lib.notes.iter().filter(|n| n.dirty).count();
                self.save_all();
                if !self.lib.notes.iter().any(|n| n.dirty) {
                    self.toast(if n == 0 { "Nothing to save".to_string() } else { format!("Saved {n} note{}", if n == 1 { "" } else { "s" }) }, true);
                }
            }
            Intent::QuitSave => self.quit(),
            Intent::QuitDiscard => {
                // Leave the files as they were last saved.
                self.save_meta();
                self.save_prefs();
                self.close();
            }
            Intent::Turn(by) => {
                let r = self.canvas_rect;
                self.view.turn_to(by.map_or(0.0, |b| self.view.rot + b), r.center(), r.min);
                self.keep_turn();
                self.save_prefs();
            }
            Intent::PageZoom(z) => match z {
                None => self.view.show_all = true,
                Some(f) => {
                    self.view.zoom = (self.view.zoom * f).clamp(0.1, 6.0);
                }
            },
            Intent::ToggleSidebar => {
                self.prefs.sidebar = !self.prefs.sidebar;
                self.save_prefs();
            }
            Intent::ToggleFinger => {
                self.prefs.finger_draws = !self.prefs.finger_draws;
                self.toast(if self.prefs.finger_draws { "Fingers draw now; two fingers still scroll, zoom and turn" } else { "Fingers scroll, zoom and turn; draw with the pen or mouse" }, true);
                self.save_prefs();
            }
            Intent::TogglePressure => {
                self.prefs.pressure = !self.prefs.pressure;
                self.save_prefs();
            }
            Intent::ToggleEraseWhole => {
                self.prefs.erase_whole = !self.prefs.erase_whole;
                self.save_prefs();
            }
            Intent::SelDelete | Intent::Cut => {
                if matches!(intent, Intent::Cut) {
                    self.apply(Intent::Copy);
                }
                let Some(sel) = self.selection.take() else { return };
                self.snapshot_page(sel.page);
                let pg = &mut self.note_mut().pages[sel.page];
                let mut k = 0;
                pg.strokes.retain(|_| {
                    k += 1;
                    !sel.strokes.contains(&(k - 1))
                });
                let mut k = 0;
                pg.texts.retain(|_| {
                    k += 1;
                    !sel.texts.contains(&(k - 1))
                });
                let mut k = 0;
                pg.pictures.retain(|_| {
                    k += 1;
                    !sel.pictures.contains(&(k - 1))
                });
                self.changed();
            }
            Intent::Copy => {
                if let Some(sel) = &self.selection {
                    let pg = &self.note().pages[sel.page];
                    self.clipboard = Some((sel.strokes.iter().map(|&i| pg.strokes[i].clone()).collect(), sel.texts.iter().map(|&i| pg.texts[i].clone()).collect(), sel.pictures.iter().map(|&i| pg.pictures[i].clone()).collect()));
                }
            }
            Intent::Paste | Intent::SelDuplicate => {
                if matches!(intent, Intent::SelDuplicate) {
                    self.apply(Intent::Copy);
                }
                let Some((mut strokes, mut texts, mut pictures)) = self.clipboard.clone() else { return };
                let page = if matches!(intent, Intent::SelDuplicate) { self.selection.as_ref().map(|s| s.page).unwrap_or(self.page) } else { self.page };
                self.snapshot_page(page);
                strokes.iter_mut().for_each(|s| s.translate(24.0, 24.0));
                texts.iter_mut().for_each(|t| {
                    t.pos[0] += 24.0;
                    t.pos[1] += 24.0;
                });
                pictures.iter_mut().for_each(|p| p.translate(24.0, 24.0));
                let pg = &mut self.note_mut().pages[page];
                let sel = Selection { page, strokes: (pg.strokes.len()..pg.strokes.len() + strokes.len()).collect(), texts: (pg.texts.len()..pg.texts.len() + texts.len()).collect(), pictures: (pg.pictures.len()..pg.pictures.len() + pictures.len()).collect() };
                pg.strokes.extend(strokes);
                pg.texts.extend(texts);
                pg.pictures.extend(pictures);
                self.selection = Some(sel);
                self.prefs.tool = Tool::Lasso;
                self.changed();
            }
            Intent::SelRecolor => {
                let Some(sel) = self.selection.clone() else { return };
                self.snapshot_page(sel.page);
                let (pen, marker) = (self.prefs.pen_color, self.prefs.marker_color);
                let pg = &mut self.note_mut().pages[sel.page];
                for &i in &sel.strokes {
                    let s = &mut pg.strokes[i];
                    s.color = if s.marker { marker } else { pen };
                }
                for &i in &sel.texts {
                    pg.texts[i].color = pen;
                }
                self.changed();
            }
            Intent::FocusSearch => {
                self.prefs.sidebar = true;
                self.focus_search = true;
            }
            Intent::Palette => {
                self.palette_open = !self.palette_open;
                self.palette_query.clear();
                self.palette_sel = 0;
            }
            Intent::Zoom(z) => {
                let f = if z == 0.0 { 1.0 } else { (self.ctx.zoom_factor() + z).clamp(0.6, 2.0) };
                self.ctx.set_zoom_factor(f);
            }
            Intent::Quit => {
                self.finish_edit();
                if self.unsaved().is_empty() {
                    self.quit();
                } else {
                    self.quit_ask = true;
                }
            }
        }
    }

    /// Titles of the notes with changes that aren't saved yet.
    pub fn unsaved(&self) -> Vec<String> {
        self.lib.notes.iter().filter(|n| n.dirty).map(|n| n.title.clone()).collect()
    }

    fn save_meta(&mut self) {
        if let Err(e) = self.lib.save_meta() {
            self.toast(format!("Couldn't save the notebooks: {e}"), false);
        }
    }

    fn quit(&mut self) {
        self.finish_edit();
        self.save_all();
        self.save_meta();
        self.save_prefs();
        self.close();
    }

    fn close(&mut self) {
        if let Some(p) = &mut self.pen {
            p.stop();
        }
        self.quitting = true;
        self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    /// Palette commands.
    pub fn commands(&self) -> Vec<(String, Intent)> {
        let id = self.cur.clone();
        let mut v: Vec<(String, Intent)> = vec![
            ("New note (Ctrl+N)".into(), Intent::NewNote(None)),
            ("Open a PDF to write on… (Ctrl+O)".into(), Intent::OpenPdf),
            ("Put a picture in this note…".into(), Intent::AddPicture),
            ("Pick the pen colour from the screen".into(), Intent::PickColor(false)),
            (if self.other.is_some() { "Close the second note" } else { "Two notes side by side" }.into(), Intent::ToggleSplit),
            ("New notebook… (Ctrl+Shift+N)".into(), Intent::NewNotebook),
            ("Pen (P)".into(), Intent::SetTool(Tool::Pen)),
            ("Highlighter (H)".into(), Intent::SetTool(Tool::Marker)),
            ("Eraser (E)".into(), Intent::SetTool(Tool::Eraser)),
            ("Lasso select (L)".into(), Intent::SetTool(Tool::Lasso)),
            ("Text (T)".into(), Intent::SetTool(Tool::Text)),
            ("Undo (Ctrl+Z)".into(), Intent::Undo),
            ("Redo (Ctrl+Y)".into(), Intent::Redo),
            ("Save (Ctrl+S)".into(), Intent::Save),
            ("Show all of this note".into(), Intent::PageZoom(None)),
            ("Turn the page right".into(), Intent::Turn(Some(FRAC_PI_2))),
            ("Turn the page left".into(), Intent::Turn(Some(-FRAC_PI_2))),
            ("Straighten the page".into(), Intent::Turn(None)),
            ("Rename this note (F2)".into(), Intent::Rename(RenameWhat::Note(id.clone()))),
            ("Export this note as PDF (Ctrl+E)".into(), Intent::Export(id.clone())),
            ("Open the export folder".into(), Intent::OpenExports),
            ("Favourite / unfavourite this note".into(), Intent::Favorite(id.clone())),
            ("Delete this note".into(), Intent::DeleteNote(id)),
            ("Show / hide the sidebar (Ctrl+B)".into(), Intent::ToggleSidebar),
            (if self.prefs.finger_draws { "Fingers scroll instead of drawing" } else { "Fingers draw too" }.into(), Intent::ToggleFinger),
            (if self.prefs.pressure { "Turn pen pressure off" } else { "Turn pen pressure on" }.into(), Intent::TogglePressure),
            ("Search notes (Ctrl+F)".into(), Intent::FocusSearch),
            ("Zoom the interface in (Ctrl +)".into(), Intent::Zoom(0.1)),
            ("Zoom the interface out (Ctrl -)".into(), Intent::Zoom(-0.1)),
            ("Reset the interface zoom".into(), Intent::Zoom(0.0)),
            ("Quit (Ctrl+Q)".into(), Intent::Quit),
        ];
        for p in Paper::ALL {
            v.push((format!("Background: {}", p.label()), Intent::SetPaper(p)));
        }
        v.push((if self.prefs.tools_shown { "Hide the drawing tools" } else { "Show the drawing tools" }.into(), Intent::ToggleTools));
        for n in &self.lib.notes {
            v.push((format!("Open: {} ({})", n.title, n.notebook), Intent::Open(n.id.clone())));
        }
        v
    }

    fn screenshot(&mut self, ctx: &egui::Context) {
        let Some((path, frames)) = &mut self.shot else { return };
        *frames += 1;
        ctx.request_repaint();
        if *frames == 120 {
            let (tx, rx) = channel();
            let path = path.clone();
            ctx.request_screenshot(move |img| {
                let bytes: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
                let r = image::save_buffer(&path, &bytes, img.size[0] as u32, img.size[1] as u32, image::ExtendedColorType::Rgba8).map_err(|e| e.to_string());
                tx.send(r).ok();
            });
            self.shot_rx = Some(rx);
        }
        if let Some(r) = self.shot_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            if let Err(e) = r {
                eprintln!("oxinotes: screenshot failed: {e}");
            }
            self.close();
        }
    }

    fn pen_recent(&self) -> bool {
        // A pen near the screen never holds still; if nothing comes it has gone unnoticed.
        let ms = if self.pen_near { 3000 } else { 400 };
        self.last_pen.is_some_and(|t| t.elapsed() < Duration::from_millis(ms))
    }

    /// Sort this frame's input into pen, finger and mouse reports for the
    /// canvas. Touches are sorted in `touch.rs`, which also makes egui's mouse
    /// from them; the toolkit's own mouse made from touches is dropped.
    fn sort_input(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        use egui::Event;
        let now = raw.time.unwrap_or_else(|| ctx.input(|i| i.time));
        let mods = ctx.input(|i| i.modifiers);
        self.touches.mods = mods;
        let mut out = Vec::with_capacity(raw.events.len());
        let mut todo = vec![];
        // Losing the window loses its touches without their ends.
        if raw.focused != self.focused {
            self.focused = raw.focused;
            if !raw.focused {
                self.touches.reset(&mut todo);
            }
        }
        let (later, tap) = self.touches.due(now);
        out.extend(later);
        self.tap = tap.or(self.tap);
        if self.touches.settled(now) {
            self.palm = None;
        }
        let pen_near = self.pen_recent();
        let draws = self.prefs.finger_draws;
        let mut echo: &[touch::Echo] = &[];
        for ev in std::mem::take(&mut raw.events) {
            if let Some((first, rest)) = echo.split_first() {
                if first.fits(&ev) {
                    echo = rest;
                    continue;
                }
                // A release only comes when the toolkit knew where the touch was.
                if *first == touch::Echo::Release && rest.first().is_some_and(|e| e.fits(&ev)) {
                    echo = &rest[1..];
                    continue;
                }
                echo = &[];
            }
            match &ev {
                Event::Touch { id, phase, pos, .. } => {
                    echo = self.touches.echo(*id, *phase);
                    if *phase == egui::TouchPhase::Start {
                        self.aim(ctx, *pos);
                    }
                    let on_sheet = !self.modal() && self.canvas_rect.contains(*pos) && ctx.layer_id_at(*pos).is_none_or(|l| l.order == egui::Order::Background);
                    let grab = on_sheet && *phase == egui::TouchPhase::Start && crate::canvas::grabbable(self, *pos);
                    let outs = self.touches.touch(*id, *phase, *pos, now, on_sheet, pen_near, draws, grab);
                    todo.extend(outs);
                    continue;
                }
                Event::PointerMoved(_) | Event::PointerButton { .. } | Event::PointerGone => {
                    if let Event::PointerButton { pos, pressed: true, .. } = &ev {
                        self.aim(ctx, *pos);
                    }
                    // A pen the compositor also sends as a mouse is already handled below.
                    let release = matches!(ev, Event::PointerButton { pressed: false, .. }) && self.mouse_down;
                    if self.pen_near && pen_near && self.pen_ready() && !release {
                        continue;
                    }
                    self.pointer_sample(&ev, Source::Mouse);
                }
                Event::MouseWheel { .. } => {
                    if let Some(h) = self.hover {
                        self.aim(ctx, h.0);
                    }
                }
                _ => {}
            }
            out.push(ev);
        }
        // Touchpad pinches zoom like Ctrl+wheel and touchscreen pinches do.
        if let Some(p) = &self.pen {
            out.extend(p.pinch.try_iter().map(egui::Event::Zoom));
        }
        if let Some(rx) = self.pen.as_ref().map(|p| &p.rx) {
            let zoom = ctx.zoom_factor();
            let evs: Vec<pen::PenEvent> = rx.try_iter().collect();
            for e in evs {
                self.pen_seen = true;
                // The pen is here: touches on the sheet were a palm, and what they just did goes.
                if self.touches.pen(now, &mut todo) {
                    self.palm_revert();
                }
                self.pen_near = e.phase != Phase::Leave;
                self.last_pen = Some(Instant::now());
                let pos = egui::pos2(e.x / zoom, e.y / zoom);
                if e.phase == Phase::Down {
                    self.aim(ctx, pos);
                }
                self.samples.push(Sample { phase: e.phase, pos, pressure: e.pressure, source: Source::Pen, eraser: e.eraser });
                self.hover = (e.phase != Phase::Leave).then_some((pos, Source::Pen, e.eraser));
                out.extend(pen::as_pointer(&e, zoom, mods));
            }
        }
        for o in todo {
            match o {
                touch::Out::Egui(e) => out.push(e),
                touch::Out::Draw(phase, pos) => self.samples.push(Sample { phase, pos, pressure: 0.5, source: Source::Touch, eraser: false }),
                touch::Out::Move(m) => self.finger_moves.push(m),
                touch::Out::Mark => self.palm = Some((self.cur.clone(), self.view, self.pushes)),
                touch::Out::Stop => {
                    self.finger_moves.clear();
                    self.samples.retain(|s| s.source != Source::Touch);
                    if self.gesture.source() == Some(Source::Touch) {
                        self.gesture = Gesture::None;
                    }
                }
            }
        }
        raw.events = out;
    }

    /// The touches since the mark were a palm: take back what they did to the open note.
    fn palm_revert(&mut self) {
        let Some((note, view, pushes)) = self.palm.take() else { return };
        self.finger_moves.clear();
        if note != self.cur {
            return;
        }
        for _ in 0..self.pushes.saturating_sub(pushes) {
            self.undo_redo(false);
        }
        // What was undone isn't to come back with redo.
        self.redo.truncate(self.redo.len().saturating_sub(self.pushes.saturating_sub(pushes) as usize));
        self.view = view;
        self.keep_turn();
    }

    fn pointer_sample(&mut self, ev: &egui::Event, source: Source) {
        use egui::{Event, PointerButton};
        let down = &mut self.mouse_down;
        let s = |phase, pos| Sample { phase, pos, pressure: 0.5, source, eraser: false };
        let sample = match ev {
            Event::PointerMoved(p) => Some(s(if *down { Phase::Move } else { Phase::Hover }, *p)),
            Event::PointerButton { pos, button: PointerButton::Primary, pressed, .. } => {
                *down = *pressed;
                Some(s(if *pressed { Phase::Down } else { Phase::Up }, *pos))
            }
            Event::PointerGone => {
                let was = std::mem::replace(down, false);
                Some(s(if was { Phase::Up } else { Phase::Leave }, self.hover.map(|h| h.0).unwrap_or_default()))
            }
            _ => None,
        };
        if let Some(sm) = sample {
            self.hover = match sm.phase {
                Phase::Leave => None,
                _ if source == Source::Touch => None,
                _ => Some((sm.pos, source, false)),
            };
            self.samples.push(sm);
        }
    }
}

/// An export is turned like the note when that's straight or sideways.
fn quarter_turns(angle: f32) -> u32 {
    let q = (angle / FRAC_PI_2).round();
    if (angle - q * FRAC_PI_2).abs() < 0.01 { q.rem_euclid(4.0) as u32 } else { 0 }
}

/// Picks a colour anywhere on the screen with hyprpicker, in the background.
fn pick_colour(ctx: egui::Context) -> Receiver<Result<Option<[u8; 4]>, String>> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let r = match std::process::Command::new("hyprpicker").args(["--format=hex", "--no-fancy"]).output() {
            Err(_) => Err("No screen colour picker here: install hyprpicker to pick colours from the screen".to_string()),
            // Nothing printed: it was cancelled.
            Ok(o) => Ok(parse_hex(&String::from_utf8_lossy(&o.stdout))),
        };
        tx.send(r).ok();
        ctx.request_repaint();
    });
    rx
}

/// `#rrggbb` as an opaque colour.
fn parse_hex(s: &str) -> Option<[u8; 4]> {
    let h = s.trim().trim_start_matches('#');
    let v = u32::from_str_radix(h.get(..6)?, 16).ok()?;
    (h.len() == 6).then_some([(v >> 16) as u8, (v >> 8) as u8, v as u8, 255])
}

fn export_dir() -> PathBuf {
    crate::home().join("Documents").join("Oxinotes")
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        self.sort_input(ctx, raw);
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.last_poll.elapsed() >= Duration::from_secs(2) {
            self.last_poll = Instant::now();
            if self.watcher.poll() {
                self.pal = self.watcher.palette;
                self.pal.apply(ctx);
            }
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.quitting {
            // Closing the window asks too when there is unsaved work.
            if self.unsaved().is_empty() {
                self.quit();
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.apply(Intent::Quit);
            }
        }
        self.poll_pdf();
        self.poll_picture();
        self.poll_colour();
        self.pdf.borrow_mut().tidy(ctx);
        // A tap waits a moment, in case the pen comes and shows it was a palm.
        ctx.request_repaint_after(if self.touches.waiting() { Duration::from_millis(60) } else { Duration::from_secs(2) });
        self.screenshot(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let intents = crate::views::draw(self, ui);
        self.samples.clear();
        self.finger_moves.clear();
        for it in intents {
            self.apply(it);
        }
        // Two different notes, both still there.
        if self.other.as_ref().is_some_and(|o| o.cur == self.cur || self.lib.index(&o.cur).is_none()) {
            self.unsplit();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::touch::Fingers;
    use egui::{pos2, vec2, TouchId};

    #[test]
    fn fingers_move_and_zoom() {
        let origin = pos2(50.0, 20.0);
        let on_sheet = |v: &View, p: Pos2| v.off + v.back(p - origin);
        let mut v = View { zoom: 2.0, off: vec2(7.0, 9.0), rot: 0.0, twist: 0.0, fit: false, show_all: false };
        let mut f = Fingers::default();
        f.land(TouchId(1), pos2(100.0, 100.0));
        // One finger: the point under it stays under it.
        let under = on_sheet(&v, pos2(100.0, 100.0));
        v.finger(f.slide(TouchId(1), pos2(130.0, 80.0)).unwrap(), origin);
        assert!((on_sheet(&v, pos2(130.0, 80.0)) - under).length() < 0.01);
        assert_eq!(v.zoom, 2.0);
        // A second one lands without a jump, then they move apart: both points stay under their fingers.
        f.land(TouchId(2), pos2(230.0, 80.0));
        let (a, b) = (on_sheet(&v, pos2(130.0, 80.0)), on_sheet(&v, pos2(230.0, 80.0)));
        v.finger(f.slide(TouchId(1), pos2(80.0, 80.0)).unwrap(), origin);
        v.finger(f.slide(TouchId(2), pos2(280.0, 80.0)).unwrap(), origin);
        assert!((v.zoom - 4.0).abs() < 0.01);
        assert!((on_sheet(&v, pos2(80.0, 80.0)) - a).length() < 0.1 && (on_sheet(&v, pos2(280.0, 80.0)) - b).length() < 0.1);
        // Lifting one leaves the other moving the sheet; unknown fingers do nothing.
        f.lift(TouchId(1));
        let m = f.slide(TouchId(2), pos2(290.0, 85.0)).unwrap();
        assert_eq!((m.fingers, m.by, m.zoom), (1, vec2(10.0, 5.0), 1.0));
        assert!(f.slide(TouchId(9), pos2(0.0, 0.0)).is_none());
    }

    #[test]
    fn picked_colours() {
        assert_eq!(parse_hex("#1A2b3C\n"), Some([0x1a, 0x2b, 0x3c, 255]));
        assert_eq!((parse_hex(""), parse_hex("#12345"), parse_hex("nope!!")), (None, None, None));
    }

    #[test]
    fn fingers_turn() {
        let origin = pos2(50.0, 20.0);
        let mut v = View { zoom: 1.5, off: vec2(7.0, 9.0), rot: 0.0, twist: 0.0, fit: false, show_all: false };
        let mid = pos2(300.0, 300.0);
        let on_sheet = |v: &View| v.off + v.back(mid - origin);
        let still = on_sheet(&v);
        // Twists two fingers clockwise around `mid`, in small steps, to so many degrees.
        let twist = |v: &mut View, deg: i32| {
            let mut f = Fingers::default();
            let at = |d: f32| Vec2::angled(d.to_radians()) * 100.0;
            f.land(TouchId(1), mid + at(0.0));
            f.land(TouchId(2), mid - at(0.0));
            for d in 1..=deg.abs() {
                let d = (d * deg.signum()) as f32;
                v.finger(f.slide(TouchId(1), mid + at(d)).unwrap(), origin);
                v.finger(f.slide(TouchId(2), mid - at(d)).unwrap(), origin);
            }
        };
        twist(&mut v, 8);
        assert_eq!(v.rot, 0.0, "a little twist while zooming doesn't turn it");
        twist(&mut v, 50);
        assert!((v.rot.to_degrees() - 38.0).abs() < 2.0, "{}", v.rot.to_degrees());
        assert!((on_sheet(&v) - still).length() < 1.0, "it turns around the fingers");
        twist(&mut v, 62);
        assert!((v.rot - FRAC_PI_2).abs() < 1e-4, "it catches when sideways");
        assert_eq!((quarter_turns(v.rot), quarter_turns(-FRAC_PI_2), quarter_turns(0.5)), (1, 3, 0));
        // A clockwise quarter turn: the sheet's right points down the screen.
        assert!((v.turned() * vec2(1.0, 0.0) - vec2(0.0, 1.0)).length() < 1e-4);
        // Moving follows the finger however it is turned.
        let was = on_sheet(&v);
        v.pan(vec2(30.0, 0.0));
        assert!((v.off + v.back(mid + vec2(30.0, 0.0) - origin) - was).length() < 0.01);
        v.turn_to(0.0, mid, origin);
        assert_eq!(v.rot, 0.0);
    }
}
