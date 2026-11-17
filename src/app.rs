//! Application state: the library, the open note, tools and their colours,
//! undo, saving, and what every key and button does. Drawing the shell
//! lives in `views.rs`, the pages in `canvas.rs`; both record actions as an
//! `Intent`. Input is sorted here into pen, finger and mouse before egui sees it.

use crate::doc::{self, Library, Note, Page, Paper, Stroke, TextBox, Tone};
use crate::pen::{self, Pen, Phase};
use crate::theme::{Palette, Watcher};
use eframe::egui::{self, Pos2, Vec2};
use serde::{Deserialize, Serialize};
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
}

impl Selection {
    pub fn is_empty(&self) -> bool {
        self.strokes.is_empty() && self.texts.is_empty()
    }
}

pub enum Gesture {
    None,
    Draw { page: usize, stroke: Stroke, source: Source },
    Erase { page: usize, source: Source },
    Lasso { page: usize, pts: Vec<Pos2>, source: Source },
    Move { page: usize, last: Pos2, source: Source },
    Pan { last: Pos2 },
}

pub struct View {
    pub zoom: f32,
    /// The document point at the canvas's top-left corner.
    pub off: Vec2,
    /// Go to where the writing starts (when a note opens).
    pub fit: bool,
    /// Zoom out to show all of the writing.
    pub show_all: bool,
}

#[derive(Clone, Debug)]
pub enum Intent {
    NewNote(Option<String>),
    NewNotebook,
    Open(String),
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
    pub prefs: Prefs,
    pub view: View,
    /// The page under the middle of the canvas.
    pub page: usize,
    pub gesture: Gesture,
    pub selection: Option<Selection>,
    clipboard: Option<(Vec<Stroke>, Vec<TextBox>)>,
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
    touch_down: bool,
    rejected: Vec<egui::TouchId>,
    touches: Vec<egui::TouchId>,
    pub pen_seen: bool,
    shot: Option<(PathBuf, u32)>,
    shot_rx: Option<Receiver<Result<(), String>>>,
    quitting: bool,
}

const UNDO_DEPTH: usize = 80;

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, shot: Option<PathBuf>) -> Self {
        crate::views::install_fonts(&cc.egui_ctx);
        let watcher = Watcher::new();
        watcher.palette.apply(&cc.egui_ctx);
        let (lib, errors) = if shot.is_some() { (doc::demo(), vec![]) } else { Library::load(crate::data_dir()) };
        let prefs: Prefs = if shot.is_some() { Prefs::default() } else { std::fs::read(crate::config_file("settings.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default() };
        let cur = prefs.last_note.clone().filter(|id| lib.index(id).is_some()).unwrap_or_else(|| lib.notes[0].id.clone());
        let mut app = Self {
            pal: watcher.palette,
            watcher,
            last_poll: Instant::now(),
            ctx: cc.egui_ctx.clone(),
            lib,
            cur,
            prefs,
            view: View { zoom: 1.0, off: Vec2::ZERO, fit: true, show_all: false },
            page: 0,
            gesture: Gesture::None,
            selection: None,
            clipboard: None,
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
            touch_down: false,
            rejected: vec![],
            touches: vec![],
            pen_seen: false,
            shot: shot.map(|p| (p, 0)),
            shot_rx: None,
            quitting: false,
        };
        app.folder = Some(Folder::Notebook(app.notebook()));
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
        self.finish_edit();
        self.cur = id;
        self.undo.clear();
        self.redo.clear();
        self.selection = None;
        self.gesture = Gesture::None;
        self.view.fit = true;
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
                let path = dir.join(format!("{}.pdf", safe.trim()));
                let r = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&path, doc::pdf(note)));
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
                self.toast(if self.prefs.finger_draws { "Fingers draw now; two fingers still scroll and zoom" } else { "Fingers scroll and zoom; draw with the pen or mouse" }, true);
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
                self.changed();
            }
            Intent::Copy => {
                if let Some(sel) = &self.selection {
                    let pg = &self.note().pages[sel.page];
                    self.clipboard = Some((sel.strokes.iter().map(|&i| pg.strokes[i].clone()).collect(), sel.texts.iter().map(|&i| pg.texts[i].clone()).collect()));
                }
            }
            Intent::Paste | Intent::SelDuplicate => {
                if matches!(intent, Intent::SelDuplicate) {
                    self.apply(Intent::Copy);
                }
                let Some((mut strokes, mut texts)) = self.clipboard.clone() else { return };
                let page = if matches!(intent, Intent::SelDuplicate) { self.selection.as_ref().map(|s| s.page).unwrap_or(self.page) } else { self.page };
                self.snapshot_page(page);
                strokes.iter_mut().for_each(|s| s.translate(24.0, 24.0));
                texts.iter_mut().for_each(|t| {
                    t.pos[0] += 24.0;
                    t.pos[1] += 24.0;
                });
                let pg = &mut self.note_mut().pages[page];
                let sel = Selection { page, strokes: (pg.strokes.len()..pg.strokes.len() + strokes.len()).collect(), texts: (pg.texts.len()..pg.texts.len() + texts.len()).collect() };
                pg.strokes.extend(strokes);
                pg.texts.extend(texts);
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
        self.pen_near || self.last_pen.is_some_and(|t| t.elapsed() < Duration::from_millis(700))
    }

    /// Sort this frame's input into pen, finger and mouse reports for the
    /// canvas; drop touches of a resting palm while the pen is near; let egui
    /// see the pen as a mouse so it can press buttons.
    fn sort_input(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        use egui::{Event, TouchPhase};
        let palm = self.pen_recent();
        let mut out = Vec::with_capacity(raw.events.len());
        // Pointer events egui makes from a touch follow the touch event.
        let (mut tail, mut tail_dropped) = (0, false);
        for ev in std::mem::take(&mut raw.events) {
            match &ev {
                Event::Touch { id, phase, .. } => {
                    match phase {
                        TouchPhase::Start => self.touches.push(*id),
                        TouchPhase::End | TouchPhase::Cancel => self.touches.retain(|t| t != id),
                        TouchPhase::Move => {}
                    }
                    let drop = match phase {
                        TouchPhase::Start if palm => {
                            self.rejected.push(*id);
                            true
                        }
                        TouchPhase::Start => false,
                        TouchPhase::Move => self.rejected.contains(id),
                        TouchPhase::End | TouchPhase::Cancel => {
                            let had = self.rejected.contains(id);
                            self.rejected.retain(|r| r != id);
                            had
                        }
                    };
                    tail = 2;
                    tail_dropped = drop;
                    if !drop {
                        out.push(ev);
                    }
                    continue;
                }
                Event::PointerMoved(_) | Event::PointerButton { .. } | Event::PointerGone if tail > 0 => {
                    tail -= 1;
                    if tail_dropped {
                        continue;
                    }
                    self.pointer_sample(&ev, Source::Touch);
                }
                Event::PointerMoved(_) | Event::PointerButton { .. } | Event::PointerGone => {
                    // A pen the compositor also sends as a mouse is already handled below.
                    if self.pen_near && self.pen_ready() {
                        continue;
                    }
                    self.pointer_sample(&ev, Source::Mouse);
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
            let mods = ctx.input(|i| i.modifiers);
            let evs: Vec<pen::PenEvent> = rx.try_iter().collect();
            for e in evs {
                self.pen_seen = true;
                // The pen wins over a palm that touched down before it came near.
                for t in &self.touches {
                    if !self.rejected.contains(t) {
                        self.rejected.push(*t);
                    }
                }
                if matches!(self.gesture, Gesture::Pan { .. } | Gesture::Draw { source: Source::Touch, .. } | Gesture::Erase { source: Source::Touch, .. } | Gesture::Lasso { source: Source::Touch, .. } | Gesture::Move { source: Source::Touch, .. }) {
                    self.gesture = Gesture::None;
                }
                self.pen_near = e.phase != Phase::Leave;
                self.last_pen = Some(Instant::now());
                let pos = egui::pos2(e.x / zoom, e.y / zoom);
                self.samples.push(Sample { phase: e.phase, pos, pressure: e.pressure, source: Source::Pen, eraser: e.eraser });
                self.hover = (e.phase != Phase::Leave).then_some((pos, Source::Pen, e.eraser));
                out.extend(pen::as_pointer(&e, zoom, mods));
            }
        }
        raw.events = out;
    }

    fn pointer_sample(&mut self, ev: &egui::Event, source: Source) {
        use egui::{Event, PointerButton};
        let down = if source == Source::Touch { &mut self.touch_down } else { &mut self.mouse_down };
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
        ctx.request_repaint_after(Duration::from_secs(2));
        self.screenshot(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let intents = crate::views::draw(self, ui);
        self.samples.clear();
        for it in intents {
            self.apply(it);
        }
    }
}
