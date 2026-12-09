//! Notes, pages and strokes; where they live on disk; erasing, lasso and
//! smoothing geometry; and the PDF export. A note is one endless sheet in
//! CSS pixels (96 dpi); older notes' A4 pages (794 × 1123) are laid out on it.

use eframe::egui::{pos2, Color32, Pos2, Rect};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const PAGE_W: f32 = 794.0;
pub const PAGE_H: f32 = 1123.0;
pub const GAP: f32 = 28.0;
/// 5 mm squares and dots, 8 mm lines; the sample writing sits 16 mm in.
pub const SQUARE: f32 = 18.9;
pub const LINE: f32 = 30.2;
/// Where the sample writing starts, on a line.
pub const LINES_TOP: f32 = LINE * 4.0;
pub const INDENT: f32 = 60.0;
/// A stroke colour that is black on light paper and white on dark paper.
pub const AUTO: [u8; 4] = [0, 0, 0, 0];

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, Debug)]
pub enum Paper {
    Blank,
    Lined,
    #[default]
    Squared,
    Dotted,
}

impl Paper {
    pub const ALL: [Paper; 4] = [Paper::Blank, Paper::Lined, Paper::Squared, Paper::Dotted];
    pub fn label(self) -> &'static str {
        match self {
            Paper::Blank => "Blank",
            Paper::Lined => "Lined",
            Paper::Squared => "Squared",
            Paper::Dotted => "Dotted",
        }
    }
    pub fn icon(self) -> &'static str {
        match self {
            Paper::Blank => "\u{f15b}",
            Paper::Lined => "\u{f0c9}",
            Paper::Squared => "\u{f00a}",
            Paper::Dotted => "\u{f141}",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, Debug)]
pub enum Tone {
    #[default]
    White,
    Cream,
    Dark,
}

/// Paper tones of older notes; exported PDFs use the dark one.
impl Tone {
    pub fn bg(self) -> Color32 {
        Color32::BLACK
    }
    pub fn rule(self) -> Color32 {
        Color32::from_rgb(0x33, 0x33, 0x37)
    }
    pub fn ink(self, c: [u8; 4]) -> Color32 {
        if c == AUTO { Color32::from_rgb(0xf2, 0xf2, 0xf7) } else { Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3]) }
    }
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct Stroke {
    pub color: [u8; 4],
    pub width: f32,
    #[serde(default)]
    pub marker: bool,
    /// x, y, pressure (0..1; 0.5 draws the chosen width).
    pub pts: Vec<[f32; 3]>,
}

/// How much of the chosen width a pressure draws.
pub fn factor(p: f32) -> f32 {
    (0.25 + 1.25 * p.clamp(0.0, 1.0).powf(0.8)).min(1.6)
}

impl Stroke {
    pub fn half(&self, p: f32) -> f32 {
        if self.marker { self.width / 2.0 } else { self.width * factor(p) / 2.0 }
    }

    pub fn bbox(&self) -> Rect {
        let mut r = Rect::NOTHING;
        for p in &self.pts {
            r.extend_with(pos2(p[0], p[1]));
        }
        r.expand(self.width)
    }

    pub fn hits(&self, at: Pos2, r: f32) -> bool {
        if !self.bbox().expand(r).contains(at) {
            return false;
        }
        if self.pts.len() == 1 {
            return pos2(self.pts[0][0], self.pts[0][1]).distance(at) <= r + self.half(self.pts[0][2]);
        }
        self.pts.windows(2).any(|w| dist_seg(at, pos2(w[0][0], w[0][1]), pos2(w[1][0], w[1][1])) <= r + self.half(w[0][2]))
    }

    pub fn translate(&mut self, dx: f32, dy: f32) {
        for p in &mut self.pts {
            p[0] += dx;
            p[1] += dy;
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct TextBox {
    pub pos: [f32; 2],
    pub text: String,
    pub color: [u8; 4],
    pub size: f32,
}

impl TextBox {
    /// Roughly where the text sits; good enough to hit, select and export it.
    pub fn rect(&self) -> Rect {
        let lines = self.text.split('\n').count().max(1) as f32;
        let longest = self.text.split('\n').map(|l| l.chars().count()).max().unwrap_or(0).max(2) as f32;
        Rect::from_min_size(pos2(self.pos[0], self.pos[1]), eframe::egui::vec2(longest * self.size * 0.52, lines * self.size * 1.3))
    }
}

/// A page of an opened PDF, as a picture lying on the sheet.
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct PdfPage {
    /// Its picture, in the library's `pdf` folder.
    pub file: String,
    /// Left, top, width, height.
    pub rect: [f32; 4],
}

impl PdfPage {
    pub fn rect(&self) -> Rect {
        let [x, y, w, h] = self.rect;
        Rect::from_min_size(pos2(x, y), eframe::egui::vec2(w, h))
    }
}

/// A picture put in a note: its file in the library's `pdf` folder (beside the
/// pictures of opened PDFs), where it lies on the sheet, and how many pixels wide
/// the file is.
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct Picture {
    pub file: String,
    /// Left, top, width, height.
    pub rect: [f32; 4],
    pub px: u32,
}

impl Picture {
    pub fn rect(&self) -> Rect {
        let [x, y, w, h] = self.rect;
        Rect::from_min_size(pos2(x, y), eframe::egui::vec2(w, h))
    }

    pub fn translate(&mut self, dx: f32, dy: f32) {
        self.rect[0] += dx;
        self.rect[1] += dy;
    }
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Default)]
pub struct Page {
    pub paper: Paper,
    #[serde(default)]
    pub strokes: Vec<Stroke>,
    #[serde(default)]
    pub texts: Vec<TextBox>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pdf: Vec<PdfPage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pictures: Vec<Picture>,
}

impl Page {
    pub fn new(paper: Paper) -> Self {
        Self { paper, ..Default::default() }
    }

    /// Is this on a PDF's (white) page? Automatic ink is black there.
    pub fn on_pdf(&self, x: f32, y: f32) -> bool {
        self.pdf.iter().any(|p| p.rect().contains(pos2(x, y)))
    }

    /// Where something is, written or a PDF's page, if anything is.
    pub fn bounds(&self) -> Option<Rect> {
        let r = self.strokes.iter().map(Stroke::bbox).chain(self.texts.iter().map(TextBox::rect)).chain(self.pdf.iter().map(PdfPage::rect)).chain(self.pictures.iter().map(Picture::rect)).fold(Rect::NOTHING, |a, b| a.union(b));
        r.is_positive().then_some(r)
    }

    /// What a PDF of it shows: the writing with a border, or an empty A4 sheet.
    pub fn area(&self) -> Rect {
        self.bounds().map(|b| b.expand(40.0)).unwrap_or(Rect::from_min_size(Pos2::ZERO, eframe::egui::vec2(PAGE_W, PAGE_H)))
    }

    /// Erase around `at`: whole strokes, or only the touched part. Returns true when something went.
    pub fn erase(&mut self, at: Pos2, r: f32, whole: bool) -> bool {
        let before = self.strokes.len();
        if whole {
            self.strokes.retain(|s| !s.hits(at, r));
            return self.strokes.len() != before;
        }
        let mut changed = false;
        let mut out = Vec::with_capacity(self.strokes.len());
        for s in self.strokes.drain(..) {
            if !s.hits(at, r) {
                out.push(s);
                continue;
            }
            changed = true;
            let dense = densify(&s.pts, (r / 2.0).max(0.5));
            let mut run: Vec<[f32; 3]> = vec![];
            for p in dense {
                if pos2(p[0], p[1]).distance(at) <= r + s.half(p[2]) * 0.5 {
                    if run.len() >= 2 {
                        out.push(Stroke { pts: std::mem::take(&mut run), ..s.clone() });
                    }
                    run.clear();
                } else {
                    run.push(p);
                }
            }
            if run.len() >= 2 {
                out.push(Stroke { pts: run, ..s.clone() });
            }
        }
        self.strokes = out;
        changed
    }
}

fn densify(pts: &[[f32; 3]], step: f32) -> Vec<[f32; 3]> {
    let mut out = Vec::with_capacity(pts.len());
    for (i, p) in pts.iter().enumerate() {
        if let Some(q) = i.checked_sub(1).map(|j| pts[j]) {
            let d = ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2)).sqrt();
            let n = (d / step).floor() as usize;
            for k in 1..n.min(400) {
                let t = k as f32 / n as f32;
                out.push([q[0] + (p[0] - q[0]) * t, q[1] + (p[1] - q[1]) * t, q[2] + (p[2] - q[2]) * t]);
            }
        }
        out.push(*p);
    }
    out
}

pub fn dist_seg(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let len = ab.length_sq();
    if len < 1e-6 {
        return p.distance(a);
    }
    let t = ((p - a).dot(ab) / len).clamp(0.0, 1.0);
    p.distance(a + ab * t)
}

pub fn point_in_poly(p: Pos2, poly: &[Pos2]) -> bool {
    let mut inside = false;
    let mut j = poly.len().wrapping_sub(1);
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[j]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// One pass of neighbour averaging takes the jitter out of a hand-drawn line.
pub fn smooth(pts: &mut [[f32; 3]]) {
    if pts.len() < 3 {
        return;
    }
    let src = pts.to_vec();
    for i in 1..src.len() - 1 {
        pts[i][0] = (src[i - 1][0] + 2.0 * src[i][0] + src[i + 1][0]) / 4.0;
        pts[i][1] = (src[i - 1][1] + 2.0 * src[i][1] + src[i + 1][1]) / 4.0;
    }
}

/// The endless paper's pattern: lines every `step`, columns too for squares
/// and dots. Lines sit on whole multiples of the step, so they continue in
/// every direction.
pub struct Rules {
    pub step: f32,
    pub cols: bool,
    pub dots: bool,
}

pub fn rules(paper: Paper) -> Option<Rules> {
    match paper {
        Paper::Blank => None,
        Paper::Lined => Some(Rules { step: LINE, cols: false, dots: false }),
        Paper::Squared => Some(Rules { step: SQUARE, cols: true, dots: false }),
        Paper::Dotted => Some(Rules { step: SQUARE, cols: true, dots: true }),
    }
}

/// The multiples of `step` between `from` and `to`.
pub fn grid(from: f32, to: f32, step: f32) -> impl Iterator<Item = f32> {
    let first = (from / step).ceil() as i64;
    let last = (to / step).floor() as i64;
    (first..=last.min(first + 20_000)).map(move |k| k as f32 * step)
}

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct Note {
    pub id: String,
    pub title: String,
    pub notebook: String,
    pub created: i64,
    pub modified: i64,
    #[serde(default)]
    pub tone: Tone,
    #[serde(default)]
    pub favorite: bool,
    pub pages: Vec<Page>,
    #[serde(skip)]
    pub dirty: bool,
}

pub fn now() -> i64 {
    chrono::Local::now().timestamp()
}

pub fn new_id() -> String {
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{nanos:x}{:x}", N.fetch_add(1, Ordering::Relaxed))
}

impl Note {
    pub fn new(title: &str, notebook: &str, paper: Paper, tone: Tone) -> Self {
        let t = now();
        Self { id: new_id(), title: title.into(), notebook: notebook.into(), created: t, modified: t, tone, favorite: false, pages: vec![Page::new(paper)], dirty: true }
    }

    pub fn touch(&mut self) {
        self.dirty = true;
        self.modified = now();
    }

    /// A note is one endless sheet: pages from older versions are laid
    /// out one under the other on the first, as they used to show.
    pub fn flatten(&mut self) {
        if self.pages.len() <= 1 {
            return;
        }
        let rest: Vec<Page> = self.pages.drain(1..).collect();
        for (k, mut p) in rest.into_iter().enumerate() {
            let dy = (k + 1) as f32 * (PAGE_H + GAP);
            p.strokes.iter_mut().for_each(|s| s.translate(0.0, dy));
            p.texts.iter_mut().for_each(|t| t.pos[1] += dy);
            self.pages[0].strokes.extend(p.strokes);
            self.pages[0].texts.extend(p.texts);
        }
    }

    /// Everything typed on its pages, for search.
    pub fn typed(&self) -> String {
        self.pages.iter().flat_map(|p| p.texts.iter().map(|t| t.text.as_str())).collect::<Vec<_>>().join(" ")
    }
}

#[derive(Serialize, Deserialize, Default)]
struct Meta {
    notebooks: Vec<String>,
}

pub struct Library {
    pub notebooks: Vec<String>,
    pub notes: Vec<Note>,
    /// False for the built-in demo: nothing is written.
    pub persist: bool,
    dir: PathBuf,
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes).and_then(|_| std::fs::rename(&tmp, path)).map_err(|e| format!("{}: {e}", path.display()))
}

impl Library {
    pub fn load(dir: PathBuf) -> (Self, Vec<String>) {
        let mut errors = vec![];
        let meta: Meta = std::fs::read(dir.join("library.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let mut notes = vec![];
        if let Ok(rd) = std::fs::read_dir(dir.join("notes")) {
            for e in rd.flatten().filter(|e| e.path().extension().is_some_and(|x| x == "json")) {
                match std::fs::read(e.path()).map_err(|e| e.to_string()).and_then(|b| serde_json::from_slice::<Note>(&b).map_err(|e| e.to_string())) {
                    Ok(mut n) => {
                        n.flatten();
                        notes.push(n);
                    }
                    Err(err) => errors.push(format!("Couldn't read {}: {err}", e.path().display())),
                }
            }
        }
        notes.sort_by(|a: &Note, b: &Note| b.modified.cmp(&a.modified));
        let mut lib = Self { notebooks: meta.notebooks, notes, persist: true, dir };
        for n in &lib.notes {
            if !lib.notebooks.contains(&n.notebook) {
                lib.notebooks.push(n.notebook.clone());
            }
        }
        if lib.notebooks.is_empty() {
            lib.notebooks.push("My notes".into());
        }
        if lib.notes.is_empty() {
            let nb = lib.notebooks[0].clone();
            let mut first = Note::new("First note", &nb, Paper::Squared, Tone::Dark);
            // An untouched starter note isn't worth asking about when quitting.
            first.dirty = false;
            lib.notes.push(first);
        }
        (lib, errors)
    }

    pub fn note_path(&self, id: &str) -> PathBuf {
        self.dir.join("notes").join(format!("{id}.json"))
    }

    pub fn save_meta(&self) -> Result<(), String> {
        if !self.persist {
            return Ok(());
        }
        let b = serde_json::to_vec_pretty(&Meta { notebooks: self.notebooks.clone() }).map_err(|e| e.to_string())?;
        write_atomic(&self.dir.join("library.json"), &b)
    }

    /// Where the pictures of opened PDFs are.
    pub fn pdf_dir(&self) -> PathBuf {
        self.dir.join("pdf")
    }

    /// Adds a note made from a PDF and writes it at once, as its pictures are already there.
    pub fn add_saved(&mut self, mut note: Note) -> Result<(), String> {
        if self.persist {
            let b = serde_json::to_vec(&note).map_err(|e| e.to_string())?;
            write_atomic(&self.note_path(&note.id), &b)?;
        }
        note.dirty = false;
        self.notes.insert(0, note);
        Ok(())
    }

    /// Writes every note with changes. Returns how many were written.
    pub fn save_dirty(&mut self) -> Result<usize, String> {
        let mut n = 0;
        let mut err = None;
        for i in 0..self.notes.len() {
            if !self.notes[i].dirty {
                continue;
            }
            if !self.persist {
                self.notes[i].dirty = false;
                continue;
            }
            let path = self.note_path(&self.notes[i].id);
            match serde_json::to_vec(&self.notes[i]).map_err(|e| e.to_string()).and_then(|b| write_atomic(&path, &b)) {
                Ok(()) => {
                    self.notes[i].dirty = false;
                    n += 1;
                }
                Err(e) => err = Some(e),
            }
        }
        err.map_or(Ok(n), Err)
    }

    pub fn delete_note(&mut self, id: &str) -> Result<(), String> {
        let pictures = self.notes.iter().any(|n| n.id == id && n.pages.iter().any(|p| !p.pdf.is_empty() || !p.pictures.is_empty()));
        self.notes.retain(|n| n.id != id);
        if self.persist {
            // Only a plain id names a folder of ours.
            let d = self.pdf_dir().join(id);
            if pictures && id.chars().all(|c| c.is_ascii_alphanumeric()) && d.exists() {
                std::fs::remove_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
            }
            let p = self.note_path(id);
            if p.exists() {
                std::fs::remove_file(&p).map_err(|e| format!("{}: {e}", p.display()))?;
            }
        }
        Ok(())
    }

    pub fn index(&self, id: &str) -> Option<usize> {
        self.notes.iter().position(|n| n.id == id)
    }
}

// ---------- PDF ----------

fn num(v: f32) -> String {
    let s = format!("{v:.2}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.into() }
}

fn rgb(c: Color32) -> String {
    format!("{} {} {}", num(c.r() as f32 / 255.0), num(c.g() as f32 / 255.0), num(c.b() as f32 / 255.0))
}

/// Text for Helvetica's WinAnsi encoding; characters it lacks become `?`.
fn pdf_text(s: &str) -> Vec<u8> {
    let mut out = vec![b'('];
    for ch in s.chars() {
        let b = match ch {
            '(' | ')' | '\\' => {
                out.push(b'\\');
                ch as u8
            }
            c if (c as u32) >= 32 && (c as u32) < 256 => c as u32 as u8,
            _ => b'?',
        };
        out.push(b);
    }
    out.push(b')');
    out
}

const K: f32 = 0.75;

/// What each PDF page of the export shows: the whole note, or for an opened
/// PDF each of its pages with the writing nearest to it, however far out.
fn export_pages(page: &Page) -> Vec<(Page, Rect)> {
    if page.pdf.is_empty() {
        return vec![(page.clone(), page.area())];
    }
    let mut out: Vec<(Page, Rect)> = page.pdf.iter().map(|p| (Page { paper: page.paper, pdf: vec![p.clone()], ..Default::default() }, p.rect())).collect();
    let nearest = |r: Rect| {
        let gap = |p: &PdfPage| p.rect().distance_to_pos(r.center());
        (0..page.pdf.len()).min_by(|&a, &b| gap(&page.pdf[a]).total_cmp(&gap(&page.pdf[b]))).unwrap_or(0)
    };
    for s in &page.strokes {
        let o = &mut out[nearest(s.bbox())];
        o.1 = o.1.union(s.bbox());
        o.0.strokes.push(s.clone());
    }
    for t in &page.texts {
        let o = &mut out[nearest(t.rect())];
        o.1 = o.1.union(t.rect());
        o.0.texts.push(t.clone());
    }
    for p in &page.pictures {
        let o = &mut out[nearest(p.rect())];
        o.1 = o.1.union(p.rect());
        o.0.pictures.push(p.clone());
    }
    out
}

fn page_content(page: &Page, tone: Tone, area: Rect) -> Vec<u8> {
    // An opened PDF's pages, and the margins written in beside them, are white.
    let white = !page.pdf.is_empty();
    let ink = |c: [u8; 4]| if c == AUTO && white { Color32::BLACK } else { tone.ink(c) };
    let (bg, rule) = if white { (Color32::WHITE, Color32::from_gray(0xdd)) } else { (tone.bg(), tone.rule()) };
    let (w, h) = (area.width() * K, area.height() * K);
    let x = |v: f32| num((v - area.min.x) * K);
    let y = |v: f32| num(h - (v - area.min.y) * K);
    let mut c: Vec<u8> = vec![];
    let mut put = |s: String| {
        c.extend_from_slice(s.as_bytes());
        c.push(b'\n');
    };
    put(format!("{} rg 0 0 {} {} re f", rgb(bg), num(w), num(h)));
    put(format!("{} RG {} rg 0.5 w", rgb(rule), rgb(rule)));
    if let Some(r) = rules(page.paper) {
        if r.dots {
            for ry in grid(area.min.y, area.max.y, r.step) {
                for cx in grid(area.min.x, area.max.x, r.step) {
                    put(format!("{} {} 0.9 0.9 re f", num((cx - area.min.x) * K - 0.45), num(h - (ry - area.min.y) * K - 0.45)));
                }
            }
        } else {
            for ry in grid(area.min.y, area.max.y, r.step) {
                put(format!("0 {} m {} {} l S", y(ry), num(w), y(ry)));
            }
            for cx in grid(area.min.x, area.max.x, r.step).filter(|_| r.cols) {
                put(format!("{} 0 m {} {} l S", x(cx), x(cx), num(h)));
            }
        }
    }
    for p in &page.pdf {
        let r = p.rect();
        put(format!("q {} 0 0 {} {} {} cm /Im Do Q", num(r.width() * K), num(r.height() * K), x(r.min.x), y(r.max.y)));
    }
    for (k, p) in page.pictures.iter().enumerate() {
        let r = p.rect();
        put(format!("q {} 0 0 {} {} {} cm /P{k} Do Q", num(r.width() * K), num(r.height() * K), x(r.min.x), y(r.max.y)));
    }
    put("1 J 1 j".into());
    // Highlighter under the ink, see-through, one path each so it doesn't darken where it overlaps itself.
    put("/GSm gs".into());
    for s in page.strokes.iter().filter(|s| s.marker) {
        put(format!("{} RG {} w", rgb(ink(s.color)), num(s.width * K)));
        let mut path = String::new();
        for (i, p) in s.pts.iter().enumerate() {
            path += &format!("{} {} {} ", x(p[0]), y(p[1]), if i == 0 { "m" } else { "l" });
        }
        if s.pts.len() == 1 {
            path += &format!("{} {} l ", num((s.pts[0][0] - area.min.x) * K + 0.01), y(s.pts[0][1]));
        }
        put(path + "S");
    }
    put("/GSn gs".into());
    for s in page.strokes.iter().filter(|s| !s.marker) {
        put(format!("{} RG", rgb(ink(s.color))));
        if s.pts.len() == 1 {
            let p = s.pts[0];
            put(format!("{} w {} {} m {} {} l S", num(s.half(p[2]) * 2.0 * K), x(p[0]), y(p[1]), num((p[0] - area.min.x) * K + 0.01), y(p[1])));
            continue;
        }
        // Segments that round to the same width share one path.
        let mut width = -1.0f32;
        let mut path = String::new();
        for wn in s.pts.windows(2) {
            let wd = ((s.half(wn[0][2]) + s.half(wn[1][2])) * K * 10.0).round() / 10.0;
            if (wd - width).abs() > 0.01 {
                if !path.is_empty() {
                    put(std::mem::take(&mut path) + "S");
                }
                width = wd;
                path = format!("{} w {} {} m ", num(wd), x(wn[0][0]), y(wn[0][1]));
            }
            path += &format!("{} {} l ", x(wn[1][0]), y(wn[1][1]));
        }
        put(path + "S");
    }
    for t in &page.texts {
        c.extend_from_slice(format!("BT /F1 {} Tf {} rg\n", num(t.size * K), rgb(ink(t.color))).as_bytes());
        for (i, line) in t.text.split('\n').enumerate() {
            let base = t.pos[1] + t.size * (0.95 + 1.3 * i as f32);
            c.extend_from_slice(format!("1 0 0 1 {} {} Tm ", x(t.pos[0]), y(base)).as_bytes());
            c.extend_from_slice(&pdf_text(line));
            c.extend_from_slice(b" Tj\n");
        }
        c.extend_from_slice(b"ET\n");
    }
    c
}

/// A picture as a PDF object: its pixels as a PNG compresses them, and what's see-through in it.
fn image_object(w: u32, h: u32, colors: u8, data: &[u8], mask: Option<usize>) -> Vec<u8> {
    let space = if colors == 1 { "/DeviceGray" } else { "/DeviceRGB" };
    let mask = mask.map(|m| format!(" /SMask {m} 0 R")).unwrap_or_default();
    let mut o = format!("<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace {space} /BitsPerComponent 8 /Interpolate true{mask} /Filter /FlateDecode /DecodeParms << /Predictor 15 /Colors {colors} /BitsPerComponent 8 /Columns {w} >> /Length {} >>\nstream\n", data.len()).into_bytes();
    o.extend_from_slice(data);
    o.extend_from_slice(b"\nendstream");
    o
}

/// A vector PDF of the note: one page as large as what is written on it, or an
/// opened PDF's pages (pictures from `pictures`) with the writing on them, turned
/// clockwise by quarters.
pub fn pdf(note: &Note, pictures: &Path, quarter_turns: u32) -> Result<Vec<u8>, String> {
    let mut objs: Vec<Vec<u8>> = vec![];
    let pages: Vec<(Page, Rect)> = note.pages.iter().flat_map(export_pages).collect();
    let n = pages.len();
    // 1 catalog, 2 page tree, 3 font, 4 resources, then a page, its content and its picture (or nothing) per page.
    objs.push(b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());
    let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", 5 + 3 * i)).collect();
    objs.push(format!("<< /Type /Pages /Kids [{}] /Count {n} >>", kids.join(" ")).into_bytes());
    objs.push(b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".to_vec());
    objs.push(b"<< /Font << /F1 3 0 R >> /ExtGState << /GSm << /CA 0.4 /ca 0.4 >> /GSn << /CA 1 /ca 1 >> >> >>".to_vec());
    // Pictures put in notes come after the pages' objects, numbered from here.
    let (mut extra, mut next) = (vec![], 5 + 3 * n);
    for (i, (page, area)) in pages.iter().enumerate() {
        let area = *area;
        let picture = match page.pdf.first() {
            Some(p) => {
                let bytes = std::fs::read(pictures.join(&p.file)).map_err(|e| format!("a page of the PDF is missing: {e}"))?;
                Some(crate::pdf::png_parts(&bytes).ok_or("a page of the PDF couldn't be read")?)
            }
            None => None,
        };
        let mut xobjects = if picture.is_some() { format!("/Im {} 0 R ", 7 + 3 * i) } else { String::new() };
        for (k, p) in page.pictures.iter().enumerate() {
            let bytes = std::fs::read(pictures.join(&p.file)).map_err(|e| format!("a picture is missing: {e}"))?;
            let (w, h, colour, alpha) = crate::pdf::picture_parts(&bytes).ok_or("a picture couldn't be read")?;
            let mask = alpha.map(|a| {
                extra.push(image_object(w, h, 1, &a, None));
                next += 1;
                next - 1
            });
            extra.push(image_object(w, h, 3, &colour, mask));
            xobjects += &format!("/P{k} {next} 0 R ");
            next += 1;
        }
        let res = if xobjects.is_empty() { "4 0 R".into() } else { format!("<< /Font << /F1 3 0 R >> /ExtGState << /GSm << /CA 0.4 /ca 0.4 >> /GSn << /CA 1 /ca 1 >> >> /XObject << {xobjects}>> >>") };
        objs.push(format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Rotate {} /Resources {res} /Contents {} 0 R >>", num(area.width() * K), num(area.height() * K), quarter_turns * 90, 6 + 3 * i).into_bytes());
        let content = page_content(page, note.tone, area);
        let mut o = format!("<< /Length {} >>\nstream\n", content.len()).into_bytes();
        o.extend_from_slice(&content);
        o.extend_from_slice(b"\nendstream");
        objs.push(o);
        objs.push(match picture {
            Some((w, h, colors, data)) => image_object(w, h, colors, &data, None),
            None => b"null".to_vec(),
        });
    }
    objs.extend(extra);
    let mut out = b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n".to_vec();
    let mut offsets = vec![];
    for (i, o) in objs.iter().enumerate() {
        offsets.push(out.len());
        out.extend_from_slice(format!("{} 0 obj\n", i + 1).as_bytes());
        out.extend_from_slice(o);
        out.extend_from_slice(b"\nendobj\n");
    }
    let xref = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
    for off in offsets {
        out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    let title: Vec<u8> = pdf_text(&note.title);
    out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R /Info << /Producer (Oxinotes) /Title ", objs.len() + 1).as_bytes());
    out.extend_from_slice(&title);
    out.extend_from_slice(format!(" >> >>\nstartxref\n{xref}\n%%EOF\n").as_bytes());
    Ok(out)
}

// ---------- Demo library for --screenshot ----------

/// Cursive-looking loops along a line, as sample handwriting.
fn scribble(x0: f32, y: f32, width: f32, seed: &mut u32, color: [u8; 4], size: f32) -> Vec<Stroke> {
    let mut rnd = || {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 17;
        *seed ^= *seed << 5;
        (*seed % 1000) as f32 / 1000.0
    };
    let mut out = vec![];
    let mut x = x0;
    while x < x0 + width - 40.0 {
        let letters = 2 + (rnd() * 6.0) as usize;
        let mut pts = vec![];
        let (a, mut t) = (2.4, 0.0f32);
        let end = letters as f32 * std::f32::consts::TAU;
        let mut b = 5.5;
        while t <= end {
            if (t / std::f32::consts::TAU).fract() < 0.05 {
                b = if rnd() < 0.18 { 10.0 } else { 4.5 + rnd() * 2.5 };
            }
            let px = x + a * t + b * 0.62 * t.sin();
            let py = y - (a + b * (1.0 - t.cos())) * 0.9 + 6.0;
            pts.push([px, py, 0.42 + 0.18 * (t * 0.6).sin()]);
            t += 0.22;
        }
        x = pts.last().map(|p| p[0]).unwrap_or(x) + 12.0 + rnd() * 8.0;
        if x > x0 + width {
            break;
        }
        out.push(Stroke { color, width: size, marker: false, pts });
    }
    out
}

fn line(pts: &[(f32, f32)], color: [u8; 4], width: f32, marker: bool) -> Stroke {
    Stroke { color, width, marker, pts: pts.iter().map(|&(x, y)| [x, y, 0.5]).collect() }
}

fn circle(cx: f32, cy: f32, rx: f32, ry: f32, color: [u8; 4], width: f32) -> Stroke {
    let pts: Vec<(f32, f32)> = (0..=60).map(|k| k as f32 / 56.0 * std::f32::consts::TAU).map(|t| (cx + rx * t.cos(), cy + ry * t.sin() + t * 0.6)).collect();
    line(&pts, color, width, false)
}

pub const BLUE: [u8; 4] = [0x0a, 0x84, 0xff, 0xff];
pub const RED: [u8; 4] = [0xff, 0x45, 0x3a, 0xff];
pub const YELLOW_HL: [u8; 4] = [0xff, 0xe0, 0x3d, 0xff];
pub const GREEN_HL: [u8; 4] = [0x7c, 0xe8, 0x8a, 0xff];

pub fn demo() -> Library {
    let mut seed = 0x2545_f491u32;
    let mut page = Page::new(Paper::Blank);
    page.texts.push(TextBox { pos: [INDENT + 14.0, 50.0], text: "Project kickoff".into(), color: AUTO, size: 30.0 });
    page.texts.push(TextBox { pos: [560.0, 62.0], text: "Tue 17 Nov".into(), color: BLUE, size: 18.0 });
    for (k, row) in [1usize, 2, 3, 5, 6, 8, 9, 10, 12].iter().enumerate() {
        let y = LINES_TOP + LINE * *row as f32 - 4.0;
        let ink = if k == 5 { BLUE } else { AUTO };
        let w = if *row == 12 { 330.0 } else { PAGE_W - INDENT - 70.0 };
        page.strokes.extend(scribble(INDENT + 16.0, y, w, &mut seed, ink, 2.4));
    }
    let hy = LINES_TOP + LINE * 5.0 - 12.0;
    page.strokes.insert(0, line(&[(INDENT + 10.0, hy), (INDENT + 400.0, hy + 1.5)], YELLOW_HL, 22.0, true));
    let gy = LINES_TOP + LINE * 9.0 - 12.0;
    page.strokes.insert(0, line(&[(INDENT + 10.0, gy), (INDENT + 250.0, gy - 1.0)], GREEN_HL, 22.0, true));
    page.strokes.push(circle(INDENT + 470.0, LINES_TOP + LINE * 12.0 - 10.0, 70.0, 22.0, RED, 2.6));
    page.strokes.push(line(&[(INDENT + 548.0, LINES_TOP + LINE * 12.0 - 8.0), (INDENT + 640.0, LINES_TOP + LINE * 14.0)], RED, 2.6, false));
    page.strokes.push(line(&[(INDENT + 620.0, LINES_TOP + LINE * 14.0 - 2.0), (INDENT + 640.0, LINES_TOP + LINE * 14.0), (INDENT + 636.0, LINES_TOP + LINE * 13.0 - 6.0)], RED, 2.6, false));
    page.texts.push(TextBox { pos: [INDENT + 470.0, LINES_TOP + LINE * 14.0 + 6.0], text: "ship by Friday!".into(), color: RED, size: 20.0 });
    for row in [16usize, 17, 18] {
        let y = LINES_TOP + LINE * row as f32 - 4.0;
        page.strokes.push(line(&[(INDENT + 18.0, y - 12.0), (INDENT + 30.0, y - 12.0), (INDENT + 30.0, y), (INDENT + 18.0, y), (INDENT + 18.0, y - 12.0)], AUTO, 2.0, false));
        page.strokes.extend(scribble(INDENT + 44.0, y, 380.0, &mut seed, AUTO, 2.4));
    }
    let mut chart = Page::new(Paper::Squared);
    chart.texts.push(TextBox { pos: [57.0, 40.0], text: "Sign-ups per week".into(), color: AUTO, size: 26.0 });
    chart.strokes.push(line(&[(76.0, 120.0), (76.0, 420.0), (600.0, 420.0)], AUTO, 2.4, false));
    for (k, h) in [90.0, 140.0, 120.0, 210.0, 260.0].iter().enumerate() {
        let x = 110.0 + k as f32 * 95.0;
        chart.strokes.push(line(&[(x, 420.0), (x, 420.0 - h), (x + 56.0, 420.0 - h), (x + 56.0, 420.0)], BLUE, 2.2, false));
    }
    let mut lib = Library { notebooks: vec!["Work".into(), "Uni".into(), "Personal".into()], notes: vec![], persist: false, dir: std::env::temp_dir().join("oxinotes-demo") };
    let mut kickoff = Note::new("Project kickoff", "Work", Paper::Blank, Tone::Dark);
    // The chart sits off to the right: the sheet goes on in every direction.
    chart.strokes.iter_mut().for_each(|s| s.translate(PAGE_W + 40.0, LINE * 2.0));
    chart.texts.iter_mut().for_each(|t| {
        t.pos[0] += PAGE_W + 40.0;
        t.pos[1] += LINE * 2.0;
    });
    page.strokes.extend(chart.strokes);
    page.texts.extend(chart.texts);
    kickoff.pages = vec![page];
    kickoff.favorite = true;
    lib.notes.push(kickoff);
    for (t, nb, paper) in [("Sprint review", "Work", Paper::Dotted), ("Linear algebra", "Uni", Paper::Squared), ("Physics lab", "Uni", Paper::Squared), ("Ideas", "Personal", Paper::Blank), ("Groceries", "Personal", Paper::Lined)] {
        let mut n = Note::new(t, nb, paper, Tone::Dark);
        n.pages[0].strokes = scribble(INDENT + 16.0, LINES_TOP + LINE, 400.0, &mut seed, AUTO, 2.4);
        lib.notes.push(n);
    }
    for n in &mut lib.notes {
        n.dirty = false;
    }
    lib
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_pages_become_one_sheet() {
        let mut n = Note::new("Old", "Work", Paper::Lined, Tone::Dark);
        n.pages.push(Page::new(Paper::Lined));
        n.pages[0].strokes.push(line(&[(10.0, 10.0), (20.0, 10.0)], AUTO, 2.0, false));
        n.pages[1].strokes.push(line(&[(10.0, 10.0), (20.0, 10.0)], AUTO, 2.0, false));
        n.pages[1].texts.push(TextBox { pos: [5.0, 5.0], text: "two".into(), color: AUTO, size: 20.0 });
        n.flatten();
        assert_eq!(n.pages.len(), 1);
        let p = &n.pages[0];
        assert_eq!((p.strokes.len(), p.texts.len()), (2, 1), "nothing lost");
        assert_eq!(p.strokes[1].pts[0][1], 10.0 + PAGE_H + GAP, "second page sits under the first");
        assert_eq!(p.texts[0].pos[1], 5.0 + PAGE_H + GAP);
        let r: Vec<f32> = grid(-1.0, 61.0, LINE).collect();
        assert_eq!(r, vec![0.0, LINE, LINE * 2.0], "the pattern runs on in every direction");
    }

    #[test]
    fn erase_split_and_lasso() {
        let mut p = Page::new(Paper::Blank);
        p.strokes.push(line(&[(0.0, 0.0), (100.0, 0.0)], AUTO, 2.0, false));
        assert!(p.erase(pos2(50.0, 0.0), 5.0, false));
        assert_eq!(p.strokes.len(), 2, "cut in two");
        assert!(p.strokes.iter().all(|s| s.pts.iter().all(|q| (q[0] - 50.0).abs() > 4.0)));
        assert!(!p.erase(pos2(50.0, 50.0), 5.0, true));
        assert!(p.erase(pos2(10.0, 0.0), 2.0, true));
        assert_eq!(p.strokes.len(), 1);
        let sq = [pos2(0.0, 0.0), pos2(10.0, 0.0), pos2(10.0, 10.0), pos2(0.0, 10.0)];
        assert!(point_in_poly(pos2(5.0, 5.0), &sq) && !point_in_poly(pos2(15.0, 5.0), &sq));
    }

    #[test]
    fn pdf_is_well_formed() {
        let lib = demo();
        let b = pdf(&lib.notes[0], Path::new(""), 0).unwrap();
        let s = String::from_utf8_lossy(&b);
        assert!(s.starts_with("%PDF-1.4") && s.ends_with("%%EOF\n"));
        assert_eq!(s.matches("/Type /Page ").count(), 1, "one sheet");
        let xref: usize = s.rsplit("startxref\n").next().unwrap().lines().next().unwrap().parse().unwrap();
        assert!(b[xref..].starts_with(b"xref"));
        std::fs::write(std::env::temp_dir().join("oxinotes-demo.pdf"), &b).unwrap();
    }

    /// A picture keeps its place through saving, older notes without pictures still
    /// load, and the export carries it with what's see-through in it.
    #[test]
    fn pictures_save_load_and_export() {
        let dir = std::env::temp_dir().join(format!("oxinotes-pics-{}", std::process::id()));
        let (mut lib, _) = Library::load(dir.clone());
        let id = lib.notes[0].id.clone();
        // A 4×2 picture, its right half see-through.
        let px: Vec<u8> = (0..8).flat_map(|i| [200, 10, 10, if i % 4 < 2 { 255 } else { 0 }]).collect();
        std::fs::create_dir_all(lib.pdf_dir().join(&id)).unwrap();
        image::save_buffer(lib.pdf_dir().join(&id).join("pic.png"), &px, 4, 2, image::ExtendedColorType::Rgba8).unwrap();
        let pic = Picture { file: format!("{id}/pic.png"), rect: [10.0, 20.0, 400.0, 200.0], px: 4 };
        lib.notes[0].pages[0].pictures.push(pic.clone());
        lib.notes[0].touch();
        lib.save_dirty().unwrap();
        let (again, errors) = Library::load(dir.clone());
        assert!(errors.is_empty());
        assert_eq!(again.notes[0].pages[0].pictures, vec![pic]);
        assert_eq!(again.notes[0].pages[0].bounds(), Some(Rect::from_min_size(pos2(10.0, 20.0), eframe::egui::vec2(400.0, 200.0))));
        // A note written before pictures existed.
        let old: Note = serde_json::from_str(r#"{"id":"a","title":"Old","notebook":"N","created":1,"modified":1,"pages":[{"paper":"Lined","strokes":[],"texts":[]}]}"#).unwrap();
        assert!(old.pages[0].pictures.is_empty());
        assert!(!serde_json::to_string(&old).unwrap().contains("pictures"), "nothing new is written for notes without pictures");
        let b = pdf(&again.notes[0], &again.pdf_dir(), 0).unwrap();
        let s = String::from_utf8_lossy(&b);
        assert!(s.contains("/P0 ") && s.contains("/P0 Do") && s.contains("/SMask") && s.contains("/DeviceGray"), "the picture and its see-through part");
        let xref: usize = s.rsplit("startxref\n").next().unwrap().lines().next().unwrap().parse().unwrap();
        assert!(b[xref..].starts_with(b"xref"));
        // Deleting the note takes its pictures with it.
        let mut again = again;
        again.delete_note(&id).unwrap();
        assert!(!again.pdf_dir().join(&id).exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn save_and_load_again() {
        let dir = std::env::temp_dir().join(format!("oxinotes-lib-{}", std::process::id()));
        let (mut lib, errors) = Library::load(dir.clone());
        assert!(errors.is_empty());
        assert_eq!((lib.notebooks.len(), lib.notes.len()), (1, 1), "a first notebook and note");
        lib.notes[0].pages = demo().notes[0].pages.clone();
        lib.notes[0].touch();
        assert_eq!(lib.save_dirty(), Ok(1));
        assert_eq!(lib.save_dirty(), Ok(0), "nothing left to write");
        lib.save_meta().unwrap();
        let (again, _) = Library::load(dir.clone());
        assert_eq!(again.notes[0].pages, lib.notes[0].pages);
        assert_eq!(again.notes[0].title, "First note");
        let id = again.notes[0].id.clone();
        let mut again = again;
        again.delete_note(&id).unwrap();
        assert!(!again.note_path(&id).exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
