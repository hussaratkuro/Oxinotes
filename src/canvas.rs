//! The endless sheet: paper pattern, strokes and typed text drawn from the
//! note, and the pen, finger and mouse turned into strokes, erasing, lasso
//! selections, moves, text boxes, panning in every direction and zooming.
//! A note keeps everything on its first page, in sheet coordinates.

use crate::app::{App, Gesture, Intent, Selection, Source, Tool};
use crate::doc::{self, Page, Paper, Stroke, TextBox};
use crate::pen::Phase;
use crate::theme::Palette;
use eframe::egui::{self, epaint, pos2, vec2, Align2, Color32, CornerRadius, FontId, Id, Mesh, Painter, Pos2, Rect, RichText, Sense, Ui, Vec2};

/// The page every note writes on.
const SHEET: usize = 0;

/// Sheet ↔ screen for this frame.
#[derive(Clone, Copy)]
pub struct Map {
    rect: Rect,
    off: Vec2,
    z: f32,
}

impl Map {
    fn screen(&self, x: f32, y: f32) -> Pos2 {
        self.rect.min + (vec2(x, y) - self.off) * self.z
    }
    fn local(&self, s: Pos2) -> Pos2 {
        let d = self.off + (s - self.rect.min) / self.z;
        pos2(d.x, d.y)
    }
    /// The part of the sheet on screen.
    fn visible(&self) -> Rect {
        Rect::from_min_max(self.local(self.rect.min), self.local(self.rect.max))
    }
}

/// The sheet's colours, taken from the theme so notes match the rest of the desktop.
#[derive(Clone, Copy)]
pub struct Sheet {
    pub bg: Color32,
    pub rule: Color32,
    pub text: Color32,
}

impl Sheet {
    pub fn of(pal: &Palette) -> Self {
        Self { bg: pal.base, rule: pal.surface0, text: pal.text }
    }
    /// The automatic ink is the theme's text colour; other colours stay as chosen.
    pub fn ink(&self, c: [u8; 4]) -> Color32 {
        if c == doc::AUTO { self.text } else { Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3]) }
    }
}

fn marker_color(c: Color32) -> Color32 {
    let a = 150;
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}

/// A stroke as a feathered ribbon whose width follows the pressure.
fn paint_stroke(p: &Painter, s: &Stroke, sheet: Sheet, z: f32, pressure: bool, map: impl Fn(f32, f32) -> Pos2, feather: f32) {
    let col = sheet.ink(s.color);
    if s.marker {
        let pts: Vec<Pos2> = s.pts.iter().map(|q| map(q[0], q[1])).collect();
        let c = marker_color(col);
        if pts.len() == 1 {
            p.circle_filled(pts[0], s.width * z / 2.0, c);
        } else {
            p.add(epaint::PathShape::line(pts, epaint::Stroke::new(s.width * z, c)));
        }
        return;
    }
    let half = |q: &[f32; 3]| (s.half(if pressure { q[2] } else { 0.5 }) * z).max(0.35);
    let mut pts: Vec<(Pos2, f32)> = Vec::with_capacity(s.pts.len());
    for q in &s.pts {
        let sp = map(q[0], q[1]);
        if pts.last().is_none_or(|l: &(Pos2, f32)| l.0.distance(sp) > 0.15) {
            pts.push((sp, half(q)));
        }
    }
    if pts.len() == 1 {
        p.circle_filled(pts[0].0, pts[0].1, col);
        return;
    }
    let clear = Color32::from_rgba_premultiplied(0, 0, 0, 0);
    let mut m = Mesh::default();
    let mut joints = vec![];
    let n = pts.len();
    for i in 0..n {
        let (c, w) = pts[i];
        // Mitred joins keep corners as thick as the lines; sharp turns get a round dot.
        let seg = |u: Pos2, v: Pos2| {
            let d = (v - u).normalized();
            vec2(-d.y, d.x)
        };
        let n_in = if i > 0 { seg(pts[i - 1].0, c) } else { seg(c, pts[1].0) };
        let n_out = if i + 1 < n { seg(c, pts[i + 1].0) } else { n_in };
        let sum = n_in + n_out;
        let (nrm, k) = if sum.length() < 0.1 { (n_in, 1.0) } else { (sum.normalized(), 1.0 / sum.normalized().dot(n_in).max(0.5)) };
        if n_in.dot(n_out) < 0.3 {
            joints.push((c, w));
        }
        let inner = (w - feather / 2.0).max(0.0) * k;
        let outer = (w + feather / 2.0) * k;
        let base = m.vertices.len() as u32;
        m.colored_vertex(c + nrm * outer, clear);
        m.colored_vertex(c + nrm * inner, col);
        m.colored_vertex(c - nrm * inner, col);
        m.colored_vertex(c - nrm * outer, clear);
        if i > 0 {
            let pb = base - 4;
            for k in 0..3 {
                m.add_triangle(pb + k, pb + k + 1, base + k);
                m.add_triangle(pb + k + 1, base + k + 1, base + k);
            }
        }
    }
    p.add(egui::Shape::mesh(m));
    for (c, w) in joints {
        p.circle_filled(c, w, col);
    }
    p.circle_filled(pts[0].0, pts[0].1, col);
    p.circle_filled(pts[n - 1].0, pts[n - 1].1, col);
}

fn paint_text(p: &Painter, t: &TextBox, sheet: Sheet, z: f32, at: Pos2) {
    p.text(at, Align2::LEFT_TOP, &t.text, FontId::proportional(t.size * z), sheet.ink(t.color));
}

/// A small picture of a note for the notes tiles: its paper and writing,
/// shrunk to fit `area`, top-aligned like the start of a page. Returns false
/// when nothing is written yet.
pub fn paint_thumbnail(p: &Painter, page: &Page, sheet: Sheet, area: Rect) -> bool {
    let p = p.with_clip_rect(area.intersect(p.clip_rect()));
    let Some(b) = page.bounds().map(|b| b.expand(16.0)) else {
        paint_paper(&p, page.paper, sheet, &Map { rect: area, off: Vec2::ZERO, z: 0.35 });
        return false;
    };
    // Never larger than a third of real size, so a short note still reads as a note.
    let z = (area.width() / b.width()).min(area.height() / b.height()).min(0.34);
    let off = vec2(b.min.x - (area.width() / z - b.width()) / 2.0, b.min.y);
    let map = Map { rect: area, off, z };
    paint_paper(&p, page.paper, sheet, &map);
    for marker in [true, false] {
        for s in page.strokes.iter().filter(|s| s.marker == marker) {
            let pts: Vec<Pos2> = s.pts.iter().step_by(2).chain(s.pts.last()).map(|q| map.screen(q[0], q[1])).collect();
            let col = sheet.ink(s.color);
            let col = if marker { marker_color(col) } else { col };
            let w = (if marker { s.width } else { s.width * 1.1 } * z).max(0.8);
            if pts.len() < 2 {
                p.circle_filled(pts[0], w / 2.0, col);
            } else {
                p.add(epaint::PathShape::line(pts, epaint::Stroke::new(w, col)));
            }
        }
    }
    for t in page.texts.iter().filter(|t| t.size * z >= 3.0) {
        paint_text(&p, t, sheet, z, map.screen(t.pos[0], t.pos[1]));
    }
    true
}

/// Lines, squares or dots across the whole window, wherever it has scrolled to.
fn paint_paper(p: &Painter, paper: Paper, sheet: Sheet, map: &Map) {
    let Some(r) = doc::rules(paper) else { return };
    let z = map.z;
    // Zoomed far out, thin the pattern out instead of turning it into a grey wash.
    let mut step = r.step;
    while step * z < if r.dots { 12.0 } else { 7.0 } {
        step *= 5.0;
    }
    let vis = map.visible();
    let rect = map.rect;
    if r.dots {
        let rad = (0.9 * z).clamp(0.7, 2.0);
        for y in doc::grid(vis.min.y, vis.max.y, step) {
            for x in doc::grid(vis.min.x, vis.max.x, step) {
                p.circle_filled(map.screen(x, y), rad, sheet.rule);
            }
        }
        return;
    }
    let line = epaint::Stroke::new(1.0, sheet.rule);
    for y in doc::grid(vis.min.y, vis.max.y, step) {
        let sy = map.screen(0.0, y).y;
        p.line_segment([pos2(rect.left(), sy), pos2(rect.right(), sy)], line);
    }
    if r.cols {
        for x in doc::grid(vis.min.x, vis.max.x, step) {
            let sx = map.screen(x, 0.0).x;
            p.line_segment([pos2(sx, rect.top()), pos2(sx, rect.bottom())], line);
        }
    }
}

fn dashed_rect(p: &Painter, r: Rect, color: Color32) {
    let s = epaint::Stroke::new(1.5, color);
    let c = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
    p.extend(egui::Shape::dashed_line(&c, s, 6.0, 4.0));
}

pub fn selection_bounds(page: &Page, sel: &Selection) -> Rect {
    let mut r = Rect::NOTHING;
    for &i in &sel.strokes {
        if let Some(s) = page.strokes.get(i) {
            r = r.union(s.bbox());
        }
    }
    for &i in &sel.texts {
        if let Some(t) = page.texts.get(i) {
            r = r.union(t.rect());
        }
    }
    r
}

fn effective_tool(app: &App, eraser: bool) -> Tool {
    if eraser { Tool::Eraser } else { app.prefs.tool }
}

pub fn show(app: &mut App, ui: &mut Ui, pal: &Palette, out: &mut Vec<Intent>) {
    let rect = ui.available_rect_before_wrap();
    let resp = ui.interact(rect, Id::unique("canvas"), Sense::click_and_drag());
    let ctx = ui.ctx().clone();
    let modal = app.confirm.is_some() || app.rename.is_some() || app.palette_open || app.quit_ask;

    if app.view.fit || app.view.show_all {
        let v = &mut app.view;
        match (app.lib.notes.iter().find(|n| n.id == app.cur).and_then(|n| n.pages[SHEET].bounds()), v.show_all) {
            (Some(b), true) => {
                v.zoom = (rect.width() / (b.width() + 80.0)).min(rect.height() / (b.height() + 120.0)).clamp(0.1, 2.0);
                v.off = b.center().to_vec2() - rect.size() / 2.0 / v.zoom;
            }
            (Some(b), false) => {
                v.zoom = 1.0;
                v.off = b.min.to_vec2() - vec2(40.0, 40.0);
            }
            (None, _) => {
                v.zoom = 1.0;
                v.off = vec2(-40.0, -40.0);
            }
        }
        v.fit = false;
        v.show_all = false;
    }

    // Moving around: wheel (Shift for sideways), Ctrl+wheel, pinch and two-finger drags, middle-button drags.
    let hovered = resp.hovered() || resp.dragged();
    if hovered && !modal {
        let (scroll, zoom, ptr, mt, middle) = ctx.input(|i| (i.smooth_scroll_delta, i.zoom_delta(), i.pointer.hover_pos(), i.multi_touch(), i.pointer.middle_down().then(|| i.pointer.delta())));
        let zoom_at = |f: f32, at: Pos2, view: &mut crate::app::View| {
            let d = view.off + (at - rect.min) / view.zoom;
            view.zoom = (view.zoom * f).clamp(0.1, 6.0);
            view.off = d - (at - rect.min) / view.zoom;
        };
        if let Some(mt) = mt.filter(|m| m.num_touches >= 2) {
            if matches!(app.gesture, Gesture::Draw { source: Source::Touch, .. } | Gesture::Pan { .. } | Gesture::Lasso { source: Source::Touch, .. }) {
                app.gesture = Gesture::None;
            }
            zoom_at(mt.zoom_delta, mt.center_pos, &mut app.view);
            app.view.off -= mt.translation_delta / app.view.zoom;
        } else {
            if zoom != 1.0 {
                zoom_at(zoom, ptr.unwrap_or(rect.center()), &mut app.view);
            }
            app.view.off -= scroll / app.view.zoom;
        }
        if let Some(d) = middle {
            app.view.off -= d / app.view.zoom;
        }
    }

    let z = app.view.zoom;
    let map = Map { rect, off: app.view.off, z };
    app.page = SHEET;

    // Input.
    let samples = std::mem::take(&mut app.samples);
    for s in samples {
        handle(app, &ctx, &map, rect, modal, s);
    }

    // Paint.
    let painter = ui.painter_at(rect);
    let sheet = Sheet::of(pal);
    painter.rect_filled(rect, CornerRadius::ZERO, sheet.bg);
    let feather = 1.0 / ctx.pixels_per_point();
    let page = &app.note().pages[SHEET];
    paint_paper(&painter, page.paper, sheet, &map);
    let mapf = |x: f32, y: f32| map.screen(x, y);
    let vis = map.visible();
    for marker in [true, false] {
        for s in page.strokes.iter().filter(|s| s.marker == marker) {
            if s.bbox().intersects(vis) {
                paint_stroke(&painter, s, sheet, z, app.prefs.pressure, mapf, feather);
            }
        }
        if let Gesture::Draw { stroke, .. } = &app.gesture {
            if stroke.marker == marker {
                paint_stroke(&painter, stroke, sheet, z, app.prefs.pressure, mapf, feather);
            }
        }
    }
    for (k, t) in page.texts.iter().enumerate() {
        if app.editing != Some((SHEET, k)) && t.rect().intersects(vis) {
            paint_text(&painter, t, sheet, z, map.screen(t.pos[0], t.pos[1]));
        }
    }
    if let Gesture::Lasso { pts, .. } = &app.gesture {
        if pts.len() > 1 {
            let sp: Vec<Pos2> = pts.iter().map(|p| map.screen(p.x, p.y)).collect();
            painter.extend(egui::Shape::dashed_line(&sp, epaint::Stroke::new(1.5, pal.mauve), 5.0, 4.0));
        }
    }
    // When the writing is out of sight, offer the way back.
    if page.bounds().is_some_and(|b| !b.intersects(vis)) {
        let at = Rect::from_center_size(pos2(rect.center().x, rect.top() + 28.0), vec2(170.0, 32.0));
        let r = ui.interact(at, Id::unique("back-to-writing"), Sense::click());
        painter.rect_filled(at, CornerRadius::same(16), if r.hovered() { pal.surface1 } else { pal.surface0 });
        painter.text(at.center(), Align2::CENTER_CENTER, "\u{f0b2}  Back to your notes", FontId::proportional(13.0), pal.mauve);
        if r.clicked() {
            out.push(Intent::PageZoom(None));
        }
    }

    selection_ui(app, &ctx, &map, &painter, pal, out);
    text_editor(app, &ctx, &map, sheet);
    brush_outline(app, &ctx, &painter, rect, z, hovered);
}

fn handle(app: &mut App, ctx: &egui::Context, map: &Map, rect: Rect, modal: bool, s: crate::app::Sample) {
    let z = map.z;
    let pressure = if app.prefs.pressure && s.source == Source::Pen { s.pressure } else { 0.5 };
    match s.phase {
        Phase::Down => {
            if !matches!(app.gesture, Gesture::None) || modal || !rect.contains(s.pos) {
                return;
            }
            if ctx.layer_id_at(s.pos).is_some_and(|l| l.order != egui::Order::Background) {
                return;
            }
            if s.source == Source::Touch && !app.prefs.finger_draws {
                app.gesture = Gesture::Pan { last: s.pos };
                return;
            }
            let tool = effective_tool(app, s.eraser);
            if tool != Tool::Text {
                app.finish_edit();
            }
            let (page, l) = (SHEET, map.local(s.pos));
            // Keep using the lasso's selection when pressing inside it.
            if tool == Tool::Lasso {
                if let Some(sel) = app.selection.clone() {
                    let b = selection_bounds(&app.note().pages[sel.page], &sel).expand(8.0);
                    if b.contains(l) {
                        app.snapshot_page(sel.page);
                        app.gesture = Gesture::Move { page: sel.page, last: l, source: s.source };
                        return;
                    }
                }
            }
            match tool {
                Tool::Pen | Tool::Marker => {
                    let marker = tool == Tool::Marker;
                    let (color, width) = if marker { (app.prefs.marker_color, app.prefs.marker_size) } else { (app.prefs.pen_color, app.prefs.pen_size()) };
                    app.gesture = Gesture::Draw { page, stroke: Stroke { color, width, marker, pts: vec![[l.x, l.y, pressure]] }, source: s.source };
                }
                Tool::Eraser => {
                    app.snapshot_page(page);
                    app.gesture = Gesture::Erase { page, source: s.source };
                    erase(app, page, l);
                }
                Tool::Lasso => {
                    app.selection = None;
                    app.gesture = Gesture::Lasso { page, pts: vec![l], source: s.source };
                }
                Tool::Text => {
                    app.finish_edit();
                    app.snapshot_page(page);
                    let pg = &app.note().pages[page];
                    let hit = pg.texts.iter().rposition(|t| t.rect().expand(4.0).contains(l));
                    let k = hit.unwrap_or_else(|| {
                        let (color, size) = (app.prefs.pen_color, app.prefs.text_size);
                        let pg = &mut app.note_mut().pages[page];
                        pg.texts.push(TextBox { pos: [l.x, l.y - size * 0.6], text: String::new(), color, size });
                        pg.texts.len() - 1
                    });
                    app.editing = Some((page, k));
                    app.edit_gen += 1;
                }
            }
        }
        Phase::Move => match &mut app.gesture {
            Gesture::Pan { last } if s.source == Source::Touch => {
                app.view.off -= (s.pos - *last) / z;
                *last = s.pos;
            }
            Gesture::Draw { stroke, source, .. } if *source == s.source => {
                let l = map.local(s.pos);
                let far = stroke.pts.last().is_none_or(|q| (q[0] - l.x).hypot(q[1] - l.y) >= 0.6 / z);
                if far {
                    stroke.pts.push([l.x, l.y, pressure]);
                }
            }
            Gesture::Erase { page, source } if *source == s.source => {
                let p = *page;
                erase(app, p, map.local(s.pos));
            }
            Gesture::Lasso { pts, source, .. } if *source == s.source => pts.push(map.local(s.pos)),
            Gesture::Move { page, last, source } if *source == s.source => {
                let (p, l) = (*page, map.local(s.pos));
                let d = l - *last;
                *last = l;
                if let Some(sel) = app.selection.clone() {
                    let pg = &mut app.note_mut().pages[p];
                    sel.strokes.iter().for_each(|&i| pg.strokes[i].translate(d.x, d.y));
                    for &i in &sel.texts {
                        pg.texts[i].pos[0] += d.x;
                        pg.texts[i].pos[1] += d.y;
                    }
                }
            }
            _ => {}
        },
        Phase::Up | Phase::Leave => {
            let mine = match &app.gesture {
                Gesture::None => false,
                Gesture::Pan { .. } => s.source == Source::Touch,
                Gesture::Draw { source, .. } | Gesture::Erase { source, .. } | Gesture::Lasso { source, .. } | Gesture::Move { source, .. } => *source == s.source,
            };
            if !mine || (s.phase == Phase::Leave && s.source != Source::Mouse) {
                return;
            }
            match std::mem::replace(&mut app.gesture, Gesture::None) {
                Gesture::Draw { page, mut stroke, .. } => {
                    if ctx.input(|i| i.modifiers.shift) && stroke.pts.len() > 1 {
                        let (a, b) = (stroke.pts[0], *stroke.pts.last().unwrap());
                        stroke.pts = vec![a, b];
                    } else {
                        doc::smooth(&mut stroke.pts);
                    }
                    app.snapshot_page(page);
                    app.note_mut().pages[page].strokes.push(stroke);
                    app.changed();
                }
                Gesture::Erase { .. } | Gesture::Move { .. } => app.changed(),
                Gesture::Lasso { page, pts, .. } => {
                    let pg = &app.note().pages[page];
                    let strokes: Vec<usize> = (0..pg.strokes.len())
                        .filter(|&i| {
                            let s = &pg.strokes[i];
                            let inside = s.pts.iter().filter(|q| doc::point_in_poly(pos2(q[0], q[1]), &pts)).count();
                            inside * 2 >= s.pts.len().max(1)
                        })
                        .collect();
                    let texts: Vec<usize> = (0..pg.texts.len()).filter(|&i| doc::point_in_poly(pg.texts[i].rect().center(), &pts)).collect();
                    let sel = Selection { page, strokes, texts };
                    app.selection = (!sel.is_empty()).then_some(sel);
                }
                Gesture::Pan { .. } | Gesture::None => {}
            }
        }
        Phase::Hover => {}
    }
}

fn erase(app: &mut App, page: usize, at: Pos2) {
    let (r, whole) = (app.prefs.eraser_size / 2.0, app.prefs.erase_whole);
    if app.note_mut().pages[page].erase(at, r, whole) {
        app.selection = None;
    }
}

fn selection_ui(app: &mut App, ctx: &egui::Context, map: &Map, painter: &Painter, pal: &Palette, out: &mut Vec<Intent>) {
    let Some(sel) = app.selection.clone() else { return };
    let Some(page) = app.note().pages.get(sel.page) else {
        app.selection = None;
        return;
    };
    let b = selection_bounds(page, &sel).expand(6.0);
    if !b.is_positive() {
        return;
    }
    let sr = Rect::from_min_max(map.screen(b.min.x, b.min.y), map.screen(b.max.x, b.max.y));
    painter.rect_filled(sr, CornerRadius::same(4), pal.mauve.gamma_multiply(0.08));
    dashed_rect(painter, sr, pal.mauve);
    if matches!(app.gesture, Gesture::Move { .. }) {
        return;
    }
    let n = sel.strokes.len() + sel.texts.len();
    let at = pos2(sr.left(), (sr.top() - 44.0).max(map.rect.top() + 4.0));
    egui::Area::new(Id::unique("selection-bar")).fixed_pos(at).order(egui::Order::Foreground).show(ctx, |ui| {
        egui::Frame::NONE.fill(pal.mantle).stroke(epaint::Stroke::new(1.0, pal.surface1)).corner_radius(CornerRadius::same(8)).inner_margin(egui::Margin::symmetric(6, 4)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{n} selected")).size(12.0).color(pal.subtext0));
                for (icon, label, tip, it) in [
                    ("\u{f24d}", "Duplicate", "Duplicate (Ctrl+D)", Intent::SelDuplicate),
                    ("\u{f1fb}", "Recolour", "Use the current pen and highlighter colours", Intent::SelRecolor),
                    ("\u{f0c5}", "Copy", "Copy (Ctrl+C); paste into any note with Ctrl+V", Intent::Copy),
                    ("\u{f1f8}", "Delete", "Delete (Del)", Intent::SelDelete),
                ] {
                    if ui.add(egui::Button::new(RichText::new(format!("{icon} {label}")).size(12.5)).min_size(vec2(0.0, 30.0))).on_hover_text(tip).clicked() {
                        out.push(it);
                    }
                }
            });
        });
    });
}

fn text_editor(app: &mut App, ctx: &egui::Context, map: &Map, sheet: Sheet) {
    let Some((p, k)) = app.editing else { return };
    let Some(t) = app.note().pages.get(p).and_then(|pg| pg.texts.get(k)).cloned() else {
        app.editing = None;
        return;
    };
    let id = Id::unique(("text-box", p, k));
    // The tap that opens a box must not close it (a tap is over within a second).
    let round = app.edit_gen;
    let now = ctx.input(|i| i.time);
    let since = ctx.data_mut(|d| {
        let was = d.get_temp::<(u64, f64)>(Id::unique("editing-gen")).filter(|w| w.0 == round).map(|w| w.1);
        let since = was.unwrap_or(now);
        d.insert_temp(Id::unique("editing-gen"), (round, since));
        since
    });
    let started = now - since < 1.0;
    let z = map.z;
    let at = map.screen(t.pos[0], t.pos[1]);
    let mut text = t.text.clone();
    let mut done = false;
    egui::Area::new(Id::unique("text-area")).fixed_pos(at - vec2(4.0, 4.0)).order(egui::Order::Foreground).show(ctx, |ui| {
        egui::Frame::NONE.stroke(epaint::Stroke::new(1.0, Color32::from_rgb(0x8a, 0x8f, 0xb8))).corner_radius(CornerRadius::same(3)).inner_margin(egui::Margin::same(3)).show(ui, |ui| {
            let r = ui.add(
                egui::TextEdit::multiline(&mut text)
                    .id(id)
                    .font(FontId::proportional(t.size * z))
                    .text_color(sheet.ink(t.color))
                    .background_color(Color32::TRANSPARENT)
                    .frame(egui::Frame::NONE)
                    .desired_rows(1)
                    .desired_width((t.rect().width().max(220.0)) * z)
                    .hint_text("Type here"),
            );
            if started {
                r.request_focus();
            } else if !r.has_focus() {
                done = true;
            }
        });
    });
    if text != t.text {
        app.note_mut().pages[p].texts[k].text = text;
        app.changed();
    }
    if done || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        app.finish_edit();
    }
}

fn brush_outline(app: &App, ctx: &egui::Context, painter: &Painter, rect: Rect, z: f32, hovered: bool) {
    let Some((pos, source, eraser)) = app.hover else { return };
    if !rect.contains(pos) || (source == Source::Mouse && !hovered) || ctx.layer_id_at(pos).is_some_and(|l| l.order != egui::Order::Background) {
        return;
    }
    let tool = effective_tool(app, eraser);
    let (r, col) = match tool {
        Tool::Pen => (app.prefs.pen_size() * z / 2.0, Color32::from_gray(120)),
        Tool::Marker => (app.prefs.marker_size * z / 2.0, Color32::from_gray(140)),
        Tool::Eraser => (app.prefs.eraser_size * z / 2.0, Color32::from_gray(110)),
        Tool::Lasso | Tool::Text => {
            if source == Source::Mouse {
                ctx.set_cursor_icon(if tool == Tool::Text { egui::CursorIcon::Text } else { egui::CursorIcon::Crosshair });
            }
            return;
        }
    };
    if source == Source::Mouse {
        // A thin pen gets a crosshair; wider tools show their outline instead of the cursor.
        ctx.set_cursor_icon(if r < 3.0 { egui::CursorIcon::Crosshair } else { egui::CursorIcon::None });
        if r < 3.0 {
            return;
        }
    }
    painter.circle_stroke(pos, r.max(2.0), epaint::Stroke::new(1.0, col));
    if tool != Tool::Eraser {
        painter.circle_filled(pos, 1.2, col);
    }
}
