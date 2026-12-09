//! Opening PDFs to write on: every page becomes a picture kept with the note
//! (so a PDF's password is needed once and never stored), and the pictures
//! currently on screen.

use crate::doc::{PdfPage, GAP};
use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use hayro::hayro_syntax::{DecryptionError, LoadPdfError, Pdf};
use hayro::{RenderCache, RenderSettings};
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::ImageEncoder;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};

/// Sheet pixels (96 dpi) per PDF point.
const PX: f32 = 96.0 / 72.0;
/// Picture pixels per sheet pixel: 240 dpi.
// fixed resolution, soft beyond about 2x zoom; keep the PDF and render per zoom if that matters.
pub const SCALE: f32 = 2.5;
const MAX_SIDE: f32 = 4096.0;

pub enum Msg {
    /// The file picker was closed.
    Cancelled,
    Progress(usize, usize),
    /// Needs a password; true when the one given was wrong.
    Password(PathBuf, bool),
    Failed(String),
    Done { id: String, title: String, pages: Vec<PdfPage> },
}

/// Picks (when `path` is none) and opens a PDF in the background.
pub fn open(ctx: egui::Context, store: PathBuf, path: Option<PathBuf>, password: String) -> Receiver<Msg> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let send = |m| {
            tx.send(m).ok();
            ctx.request_repaint();
        };
        let Some(path) = path.or_else(|| rfd::FileDialog::new().set_title("Open a PDF to write on").add_filter("PDF", &["pdf", "PDF"]).pick_file()) else {
            return send(Msg::Cancelled);
        };
        let id = crate::doc::new_id();
        let dir = store.join(&id);
        // A broken file must not take the app down.
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| import(&path, &password, &id, &dir, &|k, n| send(Msg::Progress(k, n)))));
        if !matches!(done, Ok(Ok(_))) {
            let _ = std::fs::remove_dir_all(&dir);
        }
        send(match done {
            Ok(Ok(pages)) => Msg::Done { id, title: path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "PDF".into()), pages },
            Ok(Err(Error::Password)) => Msg::Password(path, !password.is_empty()),
            Ok(Err(Error::Other(e))) => Msg::Failed(e),
            Err(_) => Msg::Failed("it is damaged or uses something unsupported".into()),
        });
    });
    rx
}

#[derive(Debug, PartialEq)]
enum Error {
    Password,
    Other(String),
}

fn import(path: &Path, password: &str, id: &str, dir: &Path, progress: &dyn Fn(usize, usize)) -> Result<Vec<PdfPage>, Error> {
    let io = |e: std::io::Error| Error::Other(e.to_string());
    let data = std::fs::read(path).map_err(io)?;
    // PDFs that only forbid changes or printing open with the empty password.
    let pdf = Pdf::new_with_password(data, password).map_err(|e| match e {
        LoadPdfError::Decryption(DecryptionError::PasswordProtected) => Error::Password,
        LoadPdfError::Decryption(_) => Error::Other("its kind of protection isn't supported".into()),
        LoadPdfError::Invalid => Error::Other("it isn't a PDF that can be read".into()),
    })?;
    let (settings, cache) = (Default::default(), RenderCache::new());
    std::fs::create_dir_all(dir).map_err(io)?;
    let n = pdf.pages().len();
    let mut out: Vec<PdfPage> = vec![];
    let mut y = 0.0;
    for (k, page) in pdf.pages().iter().enumerate() {
        progress(k + 1, n);
        let (w, h) = page.render_dimensions();
        let (w, h) = (w.max(1.0), h.max(1.0));
        let s = (PX * SCALE).min(MAX_SIDE / w.max(h));
        // Very long, thin pages still get a pixel across.
        let look = hayro::PixmapSettings { x_scale: s.max(1.0 / w), y_scale: s.max(1.0 / h), bg_color: hayro::vello_cpu::color::palette::css::WHITE };
        let px = hayro::render(page, &cache, &settings, &RenderSettings::default(), &look);
        let rgb: Vec<u8> = px.data_as_u8_slice().chunks_exact(4).flat_map(|c| [c[0], c[1], c[2]]).collect();
        let name = format!("{:04}.png", k + 1);
        // Text pages shrink to a quarter with more than the quick compression.
        let png = std::fs::File::create(dir.join(&name)).map_err(io)?;
        PngEncoder::new_with_quality(std::io::BufWriter::new(png), CompressionType::Default, FilterType::Adaptive)
            .write_image(&rgb, px.width() as u32, px.height() as u32, image::ExtendedColorType::Rgb8)
            .map_err(|e| Error::Other(e.to_string()))?;
        out.push(PdfPage { file: format!("{id}/{name}"), rect: [0.0, y, w * PX, h * PX] });
        y += h * PX + GAP;
    }
    if out.is_empty() { Err(Error::Other("it has no pages".into())) } else { Ok(out) }
}

/// A picture's size, colours per pixel and its compressed pixels as they are in
/// the PNG, which is also how a PDF stores them.
pub fn png_parts(bytes: &[u8]) -> Option<(u32, u32, u8, Vec<u8>)> {
    let be = |at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    // 8-bit RGB or grey, not interlaced: what `import` and `picture_parts` write.
    let colors = match bytes.get(24..29)? {
        [8, 2, 0, 0, 0] => 3,
        [8, 0, 0, 0, 0] => 1,
        _ => return None,
    };
    if bytes.get(12..16)? != b"IHDR" {
        return None;
    }
    let (w, h) = (be(16)?, be(20)?);
    let mut at = 8;
    let mut data = vec![];
    while let Some(len) = be(at) {
        let len = len as usize;
        if bytes.get(at + 4..at + 8)? == b"IDAT" {
            data.extend_from_slice(bytes.get(at + 8..at + 8 + len)?);
        }
        at += len + 12;
    }
    Some((w, h, colors, data))
}

/// A PNG as quickly made as it is read back.
fn png(pixels: &[u8], w: u32, h: u32, kind: image::ExtendedColorType) -> Option<Vec<u8>> {
    let mut out = vec![];
    PngEncoder::new_with_quality(&mut out, CompressionType::Default, FilterType::Adaptive).write_image(pixels, w, h, kind).ok()?;
    Some(out)
}

/// A picture put in a note, for a PDF: its size, its colours compressed, and how
/// see-through it is (none when it's solid).
pub fn picture_parts(bytes: &[u8]) -> Option<(u32, u32, Vec<u8>, Option<Vec<u8>>)> {
    let img = image::load_from_memory(bytes).ok()?.into_rgba8();
    let (w, h) = img.dimensions();
    let colour: Vec<u8> = img.pixels().flat_map(|p| [p[0], p[1], p[2]]).collect();
    let alpha: Vec<u8> = img.pixels().map(|p| p[3]).collect();
    let (_, _, _, colour) = png_parts(&png(&colour, w, h, image::ExtendedColorType::Rgb8)?)?;
    let alpha = if alpha.iter().all(|&a| a == 255) { None } else { Some(png_parts(&png(&alpha, w, h, image::ExtendedColorType::L8)?)?.3) };
    Some((w, h, colour, alpha))
}

/// Longest side a picture is kept at.
const PICTURE_SIDE: u32 = 2048;

/// Asks for a picture and copies it into `store`/`note`, as a PNG no larger than
/// it needs to be. Sends its file (inside `store`) and size in pixels, or nothing
/// when no picture was chosen.
pub fn pick_picture(ctx: egui::Context, store: PathBuf, note: String) -> Receiver<Result<Option<(String, u32, u32)>, String>> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let r = (|| {
            let Some(path) = rfd::FileDialog::new().set_title("Put a picture in the note").add_filter("Pictures", &["png", "jpg", "jpeg", "PNG", "JPG", "JPEG"]).pick_file() else { return Ok(None) };
            let img = image::open(&path).map_err(|e| format!("it can't be read ({e})"))?;
            let img = if img.width().max(img.height()) > PICTURE_SIDE { img.thumbnail(PICTURE_SIDE, PICTURE_SIDE) } else { img };
            let img = img.into_rgba8();
            let name = format!("pic-{}.png", crate::doc::new_id());
            let dir = store.join(&note);
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let bytes = png(&img, img.width(), img.height(), image::ExtendedColorType::Rgba8).ok_or("it couldn't be stored")?;
            std::fs::write(dir.join(&name), bytes).map_err(|e| e.to_string())?;
            Ok(Some((format!("{note}/{name}"), img.width(), img.height())))
        })();
        tx.send(r).ok();
        ctx.request_repaint();
    });
    rx
}

enum Tex {
    Loading,
    Ready(TextureHandle),
    Missing,
}

/// A page's picture at one size: each level is half as large as the one before.
type Key = (String, u8);
const LEVELS: u8 = 5;

/// The page pictures on screen, loaded in the background at about the size
/// they show at and dropped again once they're out of sight.
pub struct Textures {
    store: PathBuf,
    map: HashMap<Key, (Tex, u64)>,
    loading: usize,
    tx: Sender<(Key, Option<ColorImage>)>,
    rx: Receiver<(Key, Option<ColorImage>)>,
}

pub enum Shown {
    Picture(egui::TextureId),
    Loading,
    Missing,
}

impl Textures {
    pub fn new(store: PathBuf) -> Self {
        let (tx, rx) = channel();
        Self { store, map: HashMap::new(), loading: 0, tx, rx }
    }

    /// Takes in what finished loading and forgets what is no longer shown.
    pub fn tidy(&mut self, ctx: &egui::Context) {
        let now = ctx.cumulative_pass_nr();
        for (key, img) in self.rx.try_iter() {
            self.loading -= 1;
            let tex = img.map_or(Tex::Missing, |i| Tex::Ready(ctx.load_texture(&key.0, i, TextureOptions::LINEAR)));
            self.map.insert(key, (tex, now));
        }
        self.map.retain(|_, (t, used)| matches!(t, Tex::Loading) || now.saturating_sub(*used) < 20);
    }

    /// A picture `native` pixels wide, shown `shown` screen pixels wide.
    pub fn get(&mut self, ctx: &egui::Context, file: &str, native: f32, shown: f32) -> Shown {
        let now = ctx.cumulative_pass_nr();
        let level = (native / shown.max(1.0)).log2().floor().clamp(0.0, (LEVELS - 1) as f32) as u8;
        let key = (file.to_string(), level);
        if !self.map.contains_key(&key) && self.loading < 3 {
            self.loading += 1;
            self.map.insert(key.clone(), (Tex::Loading, now));
            let (path, tx, ctx) = (self.store.join(file), self.tx.clone(), ctx.clone());
            std::thread::spawn(move || {
                let img = image::open(path).ok().map(|i| {
                    let i = i.into_rgba8();
                    let i = if level == 0 { i } else { image::imageops::thumbnail(&i, (i.width() >> level).max(1), (i.height() >> level).max(1)) };
                    ColorImage::from_rgba_unmultiplied([i.width() as usize, i.height() as usize], &i)
                });
                tx.send((key, img)).ok();
                ctx.request_repaint();
            });
        }
        // Until the right size is there, any other size will do.
        let mut order: Vec<u8> = (0..LEVELS).collect();
        order.sort_by_key(|l| l.abs_diff(level));
        let mut missing = false;
        for l in order {
            match self.map.get_mut(&(file.to_string(), l)) {
                Some((Tex::Ready(t), used)) => {
                    *used = now;
                    return Shown::Picture(t.id());
                }
                Some((Tex::Missing, used)) => {
                    *used = now;
                    missing = true;
                }
                _ => {}
            }
        }
        if missing { Shown::Missing } else { Shown::Loading }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::{self, Note, Paper, Stroke, Tone, AUTO};

    /// A note exported, protected with qpdf when it's there, and opened again.
    #[test]
    fn open_protected_and_export() {
        let dir = std::env::temp_dir().join(format!("oxinotes-pdf-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("src.pdf");
        std::fs::write(&src, doc::pdf(&doc::demo().notes[0], &dir, 0).unwrap()).unwrap();
        let quiet = |_: usize, _: usize| {};
        let pages = import(&src, "", "plain", &dir.join("plain"), &quiet).unwrap();
        assert_eq!(pages.len(), 1);

        // The pages go into the export, with writing outside the page kept too.
        let mut n = Note::new("Marked", "Work", Paper::Blank, Tone::Dark);
        n.pages[0].pdf = pages;
        let r = n.pages[0].pdf[0].rect();
        n.pages[0].strokes.push(Stroke { color: AUTO, width: 2.0, marker: false, pts: vec![[10.0, 10.0, 0.5], [r.max.x + 90.0, 40.0, 0.5]] });
        let turned = dir.join("turned.pdf");
        std::fs::write(&turned, doc::pdf(&n, &dir, 1).unwrap()).unwrap();
        let t = import(&turned, "", "turned", &dir.join("turned"), &quiet).unwrap()[0].rect();
        let out = doc::pdf(&n, &dir, 0).unwrap();
        let text = String::from_utf8_lossy(&out);
        assert_eq!((text.matches("/Subtype /Image").count(), text.matches("/Type /Page ").count()), (1, 1));
        let again = dir.join("again.pdf");
        std::fs::write(&again, &out).unwrap();
        let back = import(&again, "", "again", &dir.join("again"), &quiet).unwrap();
        assert!(back[0].rect().width() > r.width() + 80.0, "the writing beside the page is there");
        let b = back[0].rect();
        assert!((t.width() - b.height()).abs() < 1.0 && (t.height() - b.width()).abs() < 1.0, "sideways");
        assert!(doc::pdf(&n, &dir.join("nowhere"), 0).is_err(), "a missing page picture is reported, not left out");

        for (name, user) in [("readonly", ""), ("locked", "open")] {
            let f = dir.join(format!("{name}.pdf"));
            let ok = std::process::Command::new("qpdf").args(["--encrypt", user, "owner", "256", "--modify=none", "--print=none", "--"]).args([&src, &f]).status();
            if !ok.is_ok_and(|s| s.success()) {
                eprintln!("qpdf isn't installed; protected files not tested");
                break;
            }
            let no_password = import(&f, "", name, &dir.join(name), &quiet);
            if user.is_empty() {
                assert_eq!(no_password.unwrap().len(), 1, "a PDF that only forbids changes opens");
            } else {
                assert_eq!(no_password, Err(Error::Password));
                assert_eq!(import(&f, "wrong", name, &dir.join(name), &quiet), Err(Error::Password));
                assert_eq!(import(&f, user, name, &dir.join(name), &quiet).unwrap().len(), 1);
            }
        }
        std::fs::write(dir.join("bad.pdf"), b"not a pdf").unwrap();
        assert!(matches!(import(&dir.join("bad.pdf"), "", "bad", &dir.join("bad"), &quiet), Err(Error::Other(_))));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
