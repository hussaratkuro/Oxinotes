//! The phone as a drawing tablet, through Oxidroid: Oxinotes listens on a
//! socket in the user's runtime folder (only this user can open it), takes
//! strokes as they're drawn, and sends back a small picture of the part of
//! the page the phone draws on.
//!
//! Lines of JSON, one message each. From Oxidroid:
//! `{"t":"down","tool":"pen"|"eraser","color":[r,g,b,a]|null,"width":2.0|null,"x":0.5,"y":0.5,"p":0.6}`,
//! `{"t":"move","pts":[[x,y,p],…]}`, `{"t":"up"}`, `{"t":"view","rect":[x,y,w,h]}`,
//! `{"t":"cmd","do":"undo"|"redo"|"next"|"prev"}`, `{"t":"hello"}`. Positions are
//! 0..1 across the phone's surface; `view` picks which part of the window's
//! view that surface covers (all of it at first). To Oxidroid:
//! `{"t":"page","note":"…","w":480,"h":640,"png":"…base64…"}`.

use crate::doc::{self, Note, Stroke};
use eframe::egui::{self, pos2, Pos2, Rect};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub fn socket() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR").filter(|d| !d.is_empty()).map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("oxinotes-tablet.sock")
}

#[derive(Debug, PartialEq)]
pub enum In {
    Down { eraser: bool, color: Option<[u8; 4]>, width: Option<f32>, at: [f32; 3] },
    Move(Vec<[f32; 3]>),
    Up,
    View([f32; 4]),
    Cmd(String),
    Hello,
}

pub fn parse(line: &str) -> Option<In> {
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    let f = |k: &str| v[k].as_f64().map(|x| x as f32);
    let pt = |p: &serde_json::Value| -> Option<[f32; 3]> {
        let a = p.as_array()?;
        let n = |i: usize| a.get(i).and_then(|x| x.as_f64()).map(|x| x as f32);
        Some([n(0)?.clamp(-1.0, 2.0), n(1)?.clamp(-1.0, 2.0), n(2).unwrap_or(0.5).clamp(0.0, 1.0)])
    };
    Some(match v["t"].as_str()? {
        "down" => In::Down {
            eraser: v["tool"] == "eraser",
            color: v["color"].as_array().and_then(|c| (c.len() == 4).then(|| std::array::from_fn(|i| c[i].as_u64().unwrap_or(0).min(255) as u8))),
            width: f("width").filter(|w| w.is_finite()).map(|w| w.clamp(0.3, 60.0)),
            at: [f("x")?.clamp(-1.0, 2.0), f("y")?.clamp(-1.0, 2.0), f("p").unwrap_or(0.5).clamp(0.0, 1.0)],
        },
        "move" => In::Move(v["pts"].as_array()?.iter().take(512).filter_map(pt).collect()),
        "up" => In::Up,
        "view" => {
            let r = v["rect"].as_array()?;
            let n = |i: usize| r.get(i).and_then(|x| x.as_f64()).map(|x| x as f32);
            let (x, y, w, h) = (n(0)?, n(1)?, n(2)?, n(3)?);
            In::View([x.clamp(0.0, 1.0), y.clamp(0.0, 1.0), w.clamp(0.02, 1.0), h.clamp(0.02, 1.0)])
        }
        "cmd" => In::Cmd(v["do"].as_str()?.to_string()),
        "hello" => In::Hello,
        _ => return None,
    })
}

/// A point on the phone's surface, on the sheet.
pub fn place(area: Rect, view: [f32; 4], x: f32, y: f32) -> Pos2 {
    let [vx, vy, vw, vh] = view;
    pos2(area.left() + (vx + x * vw) * area.width(), area.top() + (vy + y * vh) * area.height())
}

pub struct Tablet {
    rx: Receiver<In>,
    out: Arc<Mutex<Option<UnixStream>>>,
    /// What the window shows of the sheet, in sheet units.
    pub area: Rect,
    /// The part of it the phone covers.
    pub view: [f32; 4],
    /// The stroke being drawn from the phone, and its sheet area when it began.
    pub stroke: Option<(Stroke, Rect)>,
    erasing: Option<Rect>,
    shown: u64,
    sent: Option<Instant>,
    sent_area: Rect,
}

impl Tablet {
    pub fn start(ctx: &egui::Context) -> Self {
        let (tx, rx) = channel();
        let out: Arc<Mutex<Option<UnixStream>>> = Arc::default();
        let path = socket();
        // Only a socket left by an earlier run is replaced.
        if UnixStream::connect(&path).is_err() {
            std::fs::remove_file(&path).ok();
        }
        if let Ok(l) = UnixListener::bind(&path) {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).ok();
            let (o, ctx) = (out.clone(), ctx.clone());
            std::thread::spawn(move || {
                for s in l.incoming().flatten() {
                    let Ok(w) = s.try_clone() else { continue };
                    *o.lock().unwrap() = Some(w);
                    let (tx, ctx) = (tx.clone(), ctx.clone());
                    std::thread::spawn(move || {
                        for line in BufReader::new(s).lines().map_while(Result::ok) {
                            if let Some(m) = parse(&line) {
                                if tx.send(m).is_err() {
                                    return;
                                }
                                ctx.request_repaint();
                            }
                        }
                        // The link ended: whatever was being drawn ends here.
                        tx.send(In::Up).ok();
                        ctx.request_repaint();
                    });
                }
            });
        }
        Self::with(rx, out)
    }

    fn with(rx: Receiver<In>, out: Arc<Mutex<Option<UnixStream>>>) -> Self {
        Self { rx, out, area: Rect::from_min_size(Pos2::ZERO, egui::vec2(doc::PAGE_W, doc::PAGE_H)), view: [0.0, 0.0, 1.0, 1.0], stroke: None, erasing: None, shown: 0, sent: None, sent_area: Rect::NOTHING }
    }

    pub fn take(&self) -> Vec<In> {
        self.rx.try_iter().collect()
    }

    /// A new stroke or an eraser from the phone, at a point on its surface.
    pub fn down(&mut self, eraser: bool, color: [u8; 4], width: f32, at: [f32; 3]) -> Option<Pos2> {
        let area = self.covered_area();
        let p = place(area, [0.0, 0.0, 1.0, 1.0], at[0], at[1]);
        if eraser {
            self.erasing = Some(area);
            return Some(p);
        }
        self.stroke = Some((Stroke { color, width, marker: false, pts: vec![[p.x, p.y, at[2]]] }, area));
        None
    }

    fn covered_area(&self) -> Rect {
        let [x, y, w, h] = self.view;
        Rect::from_min_size(pos2(self.area.left() + x * self.area.width(), self.area.top() + y * self.area.height()), egui::vec2(w * self.area.width(), h * self.area.height()))
    }

    /// More of it; where an eraser went.
    pub fn more(&mut self, pts: &[[f32; 3]]) -> Vec<Pos2> {
        if let Some((s, area)) = &mut self.stroke {
            for q in pts {
                let p = place(*area, [0.0, 0.0, 1.0, 1.0], q[0], q[1]);
                s.pts.push([p.x, p.y, q[2]]);
            }
            return vec![];
        }
        self.erasing.map(|a| pts.iter().map(|q| place(a, [0.0, 0.0, 1.0, 1.0], q[0], q[1])).collect()).unwrap_or_default()
    }

    /// The finished stroke, smoothed as the window's own are.
    pub fn up(&mut self) -> Option<Stroke> {
        self.erasing = None;
        let (mut s, _) = self.stroke.take()?;
        doc::smooth(&mut s.pts);
        Some(s)
    }

    /// Sends a fresh picture when something changed, at most four a second.
    /// `bg` and `ink` are the sheet's colours on screen; `fresh` asks for a picture even if nothing changed.
    pub fn preview(&mut self, note: &Note, area: Rect, bg: egui::Color32, ink: egui::Color32, fresh: bool) {
        self.area = area;
        let moved = (area.min - self.sent_area.min).length() > 2.0 || (area.size() - self.sent_area.size()).length() > 2.0;
        let pg = &note.pages[0];
        let key = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (&note.id, note.modified, pg.strokes.len(), pg.strokes.iter().map(|s| s.pts.len()).sum::<usize>(), self.view.map(f32::to_bits)).hash(&mut h);
            h.finish()
        };
        if !(fresh || moved || key != self.shown) || self.sent.is_some_and(|t| t.elapsed() < Duration::from_millis(250)) {
            return;
        }
        let Some(mut w) = self.out.lock().unwrap().as_ref().and_then(|s| s.try_clone().ok()) else { return };
        self.shown = key;
        self.sent = Some(Instant::now());
        self.sent_area = area;
        let (png, pw, ph) = picture(note, self.covered_area(), 480, bg, ink);
        use base64_lite::encode;
        let line = serde_json::json!({ "t": "page", "note": note.title, "w": pw, "h": ph, "png": encode(&png) }).to_string();
        // A window that can't take it now gets the next one.
        w.set_write_timeout(Some(Duration::from_millis(200))).ok();
        if w.write_all(format!("{line}\n").as_bytes()).is_err() {
            *self.out.lock().unwrap() = None;
        }
    }
}

/// The part of the sheet as a small PNG: background, PDF pages as white, strokes.
pub fn picture(note: &Note, area: Rect, width: u32, bg: egui::Color32, auto: egui::Color32) -> (Vec<u8>, u32, u32) {
    let height = ((width as f32) * area.height() / area.width().max(1.0)).round().clamp(16.0, 2000.0) as u32;
    let s = width as f32 / area.width().max(1.0);
    let mut img = image::RgbaImage::from_pixel(width, height, image::Rgba([bg.r(), bg.g(), bg.b(), 255]));
    let page = &note.pages[0];
    for p in &page.pdf {
        let r = p.rect();
        for y in ((r.top() - area.top()) * s).max(0.0) as u32..(((r.bottom() - area.top()) * s).max(0.0) as u32).min(height) {
            for x in ((r.left() - area.left()) * s).max(0.0) as u32..(((r.right() - area.left()) * s).max(0.0) as u32).min(width) {
                img.put_pixel(x, y, image::Rgba([255, 255, 255, 255]));
            }
        }
    }
    for st in &page.strokes {
        let white = page.on_pdf(st.pts[0][0], st.pts[0][1]);
        let c = match st.color {
            doc::AUTO if white => egui::Color32::BLACK,
            doc::AUTO => auto,
            c => egui::Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3]),
        };
        // A highlighter shows the sheet through it.
        let k = if st.marker { 0.45 } else { 1.0 };
        let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * k) as u8;
        let ink = image::Rgba([mix(bg.r(), c.r()), mix(bg.g(), c.g()), mix(bg.b(), c.b()), 255]);
        for w in st.pts.windows(2).chain(std::iter::once(&st.pts[..1])) {
            let (a, b) = (w[0], *w.last().unwrap());
            let r = (st.half(a[2]) * s).max(0.6);
            let n = (((b[0] - a[0]).hypot(b[1] - a[1]) * s) / r.max(0.5)).ceil().max(1.0) as usize;
            for k in 0..=n {
                let t = k as f32 / n as f32;
                let (x, y) = ((a[0] + (b[0] - a[0]) * t - area.left()) * s, (a[1] + (b[1] - a[1]) * t - area.top()) * s);
                for dy in -(r.ceil() as i32)..=r.ceil() as i32 {
                    for dx in -(r.ceil() as i32)..=r.ceil() as i32 {
                        let (px, py) = (x as i32 + dx, y as i32 + dy);
                        if (dx * dx + dy * dy) as f32 <= r * r && px >= 0 && py >= 0 && (px as u32) < width && (py as u32) < height {
                            img.put_pixel(px as u32, py as u32, ink);
                        }
                    }
                }
            }
        }
    }
    let mut png = vec![];
    image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).ok();
    (png, width, height)
}

/// Base64, so no library is needed for it.
mod base64_lite {
    pub fn encode(b: &[u8]) -> String {
        const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut s = String::with_capacity(b.len().div_ceil(3) * 4);
        for c in b.chunks(3) {
            let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
            for i in 0..4 {
                s.push(if i <= c.len() { T[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
            }
        }
        s
    }

    #[test]
    fn known() {
        assert_eq!(encode(b"Ma"), "TWE=");
        assert_eq!(encode(b"Man"), "TWFu");
        assert_eq!(encode(b"M"), "TQ==");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strokes_land_where_they_were_drawn() {
        let mut t = Tablet { area: Rect::from_min_size(pos2(100.0, 200.0), egui::vec2(800.0, 600.0)), ..Tablet::with(channel().1, Arc::default()) };
        // The phone zoomed into the right half's lower half.
        t.view = [0.5, 0.5, 0.5, 0.5];
        assert_eq!(t.down(false, [255, 0, 0, 255], 3.0, [0.0, 0.0, 0.3]), None);
        t.more(&[[1.0, 1.0, 0.9]]);
        let s = t.up().unwrap();
        assert_eq!((s.pts[0][0], s.pts[0][1]), (500.0, 500.0));
        assert_eq!((s.pts.last().unwrap()[0], s.pts.last().unwrap()[1]), (900.0, 800.0));
        assert!((s.pts.last().unwrap()[2] - 0.9).abs() < 0.01 && (s.pts[0][2] - 0.3).abs() < 0.01, "pressure kept");
        assert_eq!(s.color, [255, 0, 0, 255]);
        // An eraser gives places, not a stroke.
        assert!(t.down(true, [0; 4], 1.0, [0.5, 0.5, 0.5]).is_some());
        assert_eq!(t.more(&[[0.0, 0.0, 0.5]]), vec![pos2(500.0, 500.0)]);
        assert!(t.up().is_none());
        // Lines from the link.
        assert_eq!(parse(r#"{"t":"down","tool":"pen","color":null,"width":2.5,"x":0.1,"y":0.2,"p":0.7}"#), Some(In::Down { eraser: false, color: None, width: Some(2.5), at: [0.1, 0.2, 0.7] }));
        assert_eq!(parse(r#"{"t":"move","pts":[[0.1,0.2,0.5],[0.3,0.4]]}"#), Some(In::Move(vec![[0.1, 0.2, 0.5], [0.3, 0.4, 0.5]])));
        assert_eq!(parse(r#"{"t":"cmd","do":"undo"}"#), Some(In::Cmd("undo".into())));
        assert_eq!(parse("not json"), None);
    }

    #[test]
    fn the_picture_shows_the_strokes() {
        let mut n = doc::Note::new("t", "", doc::Paper::Blank, doc::Tone::default());
        n.pages[0].strokes.push(Stroke { color: [255, 0, 0, 255], width: 6.0, marker: false, pts: vec![[10.0, 10.0, 0.5], [190.0, 190.0, 0.5]] });
        let (png, w, h) = picture(&n, Rect::from_min_size(Pos2::ZERO, egui::vec2(200.0, 200.0)), 100, egui::Color32::BLACK, egui::Color32::WHITE);
        let img = image::load_from_memory(&png).unwrap().into_rgba8();
        assert_eq!((img.width(), img.height(), w, h), (100, 100, 100, 100));
        assert_eq!(img.get_pixel(50, 50).0, [255, 0, 0, 255], "on the line");
        assert_ne!(img.get_pixel(90, 10).0, [255, 0, 0, 255], "away from it");
    }
}
