//! The endless sheet: paper pattern, strokes and typed text drawn from the
//! note, and the pen, finger and mouse turned into strokes, erasing, lasso
//! selections, moves, text boxes, panning in every direction and zooming.
//! A note keeps everything on its first page, in sheet coordinates.

use crate::app::{App, Gesture, Intent, Selection, Source, Tool};
use crate::doc::{self, Page, Paper, Stroke, TextBox};
use crate::pdf::{Shown, Textures};
use crate::pen::Phase;
use crate::theme::Palette;
use eframe::egui::emath::Rot2;
use eframe::egui::{self, epaint, pos2, vec2, Align2, Color32, CornerRadius, FontId, Id, Mesh, Painter, Pos2, Rect, RichText, Sense, Ui, Vec2};

/// The page every note writes on.
const SHEET: usize = 0;

/// Sheet ↔ screen for this frame.
#[derive(Clone, Copy)]
pub struct Map {
    rect: Rect,
    off: Vec2,
    z: f32,
    /// How the sheet is turned.
    rot: Rot2,
}

impl Map {
    fn screen(&self, x: f32, y: f32) -> Pos2 {
        self.rect.min + self.rot * (vec2(x, y) - self.off) * self.z
    }
    fn local(&self, s: Pos2) -> Pos2 {
        let d = self.off + self.rot.inverse() * (s - self.rect.min) / self.z;
        pos2(d.x, d.y)
    }
    /// The part of the sheet on screen.
    fn visible(&self) -> Rect {
        let r = self.rect;
        Rect::from_points(&[r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()].map(|c| self.local(c)))
    }
    /// A sheet rectangle's corners on screen.
    fn corners(&self, r: Rect) -> [Pos2; 4] {
        [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()].map(|c| self.screen(c.x, c.y))
    }
}

/// The sheet's colours, taken from the theme so notes match the rest of the desktop.
#[derive(Clone, Copy)]
pub struct Sheet {
    pub bg: Color32,
    pub rule: Color32,
    pub text: Color32,
    /// How strongly the highlighter covers what's under it.
    marker: u8,
}

impl Sheet {
    pub fn of(pal: &Palette) -> Self {
        Self { bg: pal.base, rule: pal.surface0, text: pal.text, marker: 150 }
    }
    /// The colours for writing that starts here: black, and a thinner highlighter, on a PDF's page.
    fn at(self, page: &Page, x: f32, y: f32) -> Self {
        if page.on_pdf(x, y) { Self { text: Color32::BLACK, marker: 95, ..self } } else { self }
    }
    fn of_stroke(self, page: &Page, s: &Stroke) -> Self {
        s.pts.first().map_or(self, |p| self.at(page, p[0], p[1]))
    }
    /// The automatic ink is the theme's text colour; other colours stay as chosen.
    pub fn ink(&self, c: [u8; 4]) -> Color32 {
        if c == doc::AUTO { self.text } else { Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3]) }
    }
}

fn marker_color(c: Color32, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}

/// A stroke as a feathered ribbon whose width follows the pressure.
fn paint_stroke(p: &Painter, s: &Stroke, sheet: Sheet, z: f32, pressure: bool, map: impl Fn(f32, f32) -> Pos2, feather: f32) {
    let col = sheet.ink(s.color);
    if s.marker {
        let pts: Vec<Pos2> = s.pts.iter().map(|q| map(q[0], q[1])).collect();
        let c = marker_color(col, sheet.marker);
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

fn paint_text(p: &Painter, t: &TextBox, sheet: Sheet, map: &Map) {
    let galley = p.layout_no_wrap(t.text.clone(), FontId::proportional(t.size * map.z), sheet.ink(t.color));
    p.add(epaint::TextShape::new(map.screen(t.pos[0], t.pos[1]), galley, sheet.ink(t.color)).with_angle(map.rot.angle()));
}

/// A small picture of a note for the notes tiles: its paper and writing,
/// shrunk to fit `area`, top-aligned like the start of a page. Returns false
/// when nothing is written yet.
pub fn paint_thumbnail(p: &Painter, page: &Page, sheet: Sheet, area: Rect, pdf: &mut Textures) -> bool {
    let p = p.with_clip_rect(area.intersect(p.clip_rect()));
    // A PDF's tile shows its first page.
    let Some(b) = page.pdf.first().map(|f| f.rect()).or_else(|| page.bounds()).map(|b| b.expand(16.0)) else {
        paint_paper(&p, page.paper, sheet, &Map { rect: area, off: Vec2::ZERO, z: 0.35, rot: Rot2::IDENTITY });
        return false;
    };
    // Never larger than a third of real size, so a short note still reads as a note.
    let z = (area.width() / b.width()).min(area.height() / b.height()).min(0.34);
    let off = vec2(b.min.x - (area.width() / z - b.width()) / 2.0, b.min.y);
    let map = Map { rect: area, off, z, rot: Rot2::IDENTITY };
    paint_paper(&p, page.paper, sheet, &map);
    paint_pdf(&p, page, &map, pdf);
    paint_pictures(&p, page, &map, pdf);
    for marker in [true, false] {
        for s in page.strokes.iter().filter(|s| s.marker == marker) {
            let pts: Vec<Pos2> = s.pts.iter().step_by(2).chain(s.pts.last()).map(|q| map.screen(q[0], q[1])).collect();
            let st = sheet.of_stroke(page, s);
            let col = st.ink(s.color);
            let col = if marker { marker_color(col, st.marker) } else { col };
            let w = (if marker { s.width } else { s.width * 1.1 } * z).max(0.8);
            if pts.len() < 2 {
                p.circle_filled(pts[0], w / 2.0, col);
            } else {
                p.add(epaint::PathShape::line(pts, epaint::Stroke::new(w, col)));
            }
        }
    }
    for t in page.texts.iter().filter(|t| t.size * z >= 3.0) {
        paint_text(&p, t, sheet.at(page, t.pos[0], t.pos[1]), &map);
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
        p.line_segment([map.screen(vis.min.x, y), map.screen(vis.max.x, y)], line);
    }
    if r.cols {
        for x in doc::grid(vis.min.x, vis.max.x, step) {
            p.line_segment([map.screen(x, vis.min.y), map.screen(x, vis.max.y)], line);
        }
    }
}

/// Pictures put in the note, over the paper and under the writing.
fn paint_pictures(p: &Painter, page: &Page, map: &Map, pdf: &mut Textures) {
    let vis = map.visible();
    for f in page.pictures.iter().filter(|f| f.rect().intersects(vis)) {
        let c = map.corners(f.rect());
        match pdf.get(p.ctx(), &f.file, f.px as f32, f.rect().width() * map.z * p.ctx().pixels_per_point()) {
            Shown::Picture(id) => {
                let mut m = Mesh::with_texture(id);
                for (pos, uv) in c.into_iter().zip([pos2(0.0, 0.0), pos2(1.0, 0.0), pos2(1.0, 1.0), pos2(0.0, 1.0)]) {
                    m.vertices.push(epaint::Vertex { pos, uv, color: Color32::WHITE });
                }
                m.add_triangle(0, 1, 2);
                m.add_triangle(0, 2, 3);
                p.add(egui::Shape::mesh(m));
            }
            Shown::Missing => {
                p.add(egui::Shape::convex_polygon(c.to_vec(), Color32::from_gray(90), epaint::PathStroke::NONE));
                p.text(c[0] + (c[2] - c[0]) / 2.0, Align2::CENTER_CENTER, "This picture is missing", FontId::proportional((14.0 * map.z).max(6.0)), Color32::WHITE);
            }
            Shown::Loading => {
                p.add(egui::Shape::convex_polygon(c.to_vec(), Color32::from_gray(128).gamma_multiply(0.3), epaint::PathStroke::NONE));
            }
        }
    }
}

/// The pages of an opened PDF, under the writing.
fn paint_pdf(p: &Painter, page: &Page, map: &Map, pdf: &mut Textures) {
    let vis = map.visible();
    for f in page.pdf.iter().filter(|f| f.rect().intersects(vis)) {
        let c = map.corners(f.rect());
        // An edge, so pages show on a white theme too.
        p.add(egui::Shape::convex_polygon(c.to_vec(), Color32::WHITE, epaint::PathStroke::new(2.0, Color32::from_gray(170))));
        match pdf.get(p.ctx(), &f.file, f.rect().width() * crate::pdf::SCALE, f.rect().width() * map.z * p.ctx().pixels_per_point()) {
            Shown::Picture(id) => {
                let mut m = Mesh::with_texture(id);
                for (pos, uv) in c.into_iter().zip([pos2(0.0, 0.0), pos2(1.0, 0.0), pos2(1.0, 1.0), pos2(0.0, 1.0)]) {
                    m.vertices.push(epaint::Vertex { pos, uv, color: Color32::WHITE });
                }
                m.add_triangle(0, 1, 2);
                m.add_triangle(0, 2, 3);
                p.add(egui::Shape::mesh(m));
            }
            Shown::Missing => {
                p.text(c[0] + (c[2] - c[0]) / 2.0, Align2::CENTER_CENTER, "This page's picture is missing", FontId::proportional((16.0 * map.z).max(6.0)), Color32::DARK_GRAY);
            }
            Shown::Loading => {}
        }
    }
}

fn dashed_outline(p: &Painter, c: [Pos2; 4], color: Color32) {
    let s = epaint::Stroke::new(1.5, color);
    let c = [c[0], c[1], c[2], c[3], c[0]];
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
    for &i in &sel.pictures {
        if let Some(p) = page.pictures.get(i) {
            r = r.union(p.rect());
        }
    }
    r
}

/// How far from the selection's corner (screen points) a press resizes it.
const HANDLE: f32 = 22.0;

/// What a press at `at` (on screen) picks up.
enum Grab {
    /// The selection's corner: resize it, from these bounds.
    Resize(Rect),
    /// Inside the selection.
    Move,
    /// This picture, with the lasso.
    Picture(usize),
}

fn grab_at(app: &App, map: &Map, at: Pos2) -> Option<Grab> {
    let page = &app.note().pages[SHEET];
    let l = map.local(at);
    if let Some(sel) = app.selection.as_ref().filter(|s| s.page == SHEET) {
        let b = selection_bounds(page, sel);
        if b.is_positive() {
            if map.corners(b.expand(6.0))[2].distance(at) <= HANDLE {
                return Some(Grab::Resize(b));
            }
            if b.expand(8.0).contains(l) {
                return Some(Grab::Move);
            }
        }
    }
    (app.prefs.tool == Tool::Lasso).then(|| page.pictures.iter().rposition(|p| p.rect().contains(l))).flatten().map(Grab::Picture)
}

/// A press here (on screen) picks something up, rather than moving the sheet.
pub fn grabbable(app: &App, at: Pos2) -> bool {
    let map = Map { rect: app.canvas_rect, off: app.view.off, z: app.view.zoom, rot: app.view.turned() };
    app.canvas_rect.contains(at) && grab_at(app, &map, at).is_some()
}

/// The middle of what's on screen, on the sheet, and how big that is.
pub fn on_screen(app: &App) -> Rect {
    Map { rect: app.canvas_rect, off: app.view.off, z: app.view.zoom, rot: app.view.turned() }.visible()
}

/// The page with what's selected grown by `f` away from `anchor`.
fn scaled(mut page: Page, sel: &Selection, anchor: Pos2, f: f32) -> Page {
    let at = |x: f32, y: f32| anchor + (pos2(x, y) - anchor) * f;
    for &i in &sel.strokes {
        if let Some(s) = page.strokes.get_mut(i) {
            s.width *= f;
            for q in &mut s.pts {
                let p = at(q[0], q[1]);
                (q[0], q[1]) = (p.x, p.y);
            }
        }
    }
    for &i in &sel.texts {
        if let Some(t) = page.texts.get_mut(i) {
            let p = at(t.pos[0], t.pos[1]);
            t.pos = [p.x, p.y];
            t.size *= f;
        }
    }
    for &i in &sel.pictures {
        if let Some(p) = page.pictures.get_mut(i) {
            let o = at(p.rect[0], p.rect[1]);
            p.rect = [o.x, o.y, p.rect[2] * f, p.rect[3] * f];
        }
    }
    page
}

fn effective_tool(app: &App, eraser: bool) -> Tool {
    if eraser { Tool::Eraser } else { app.prefs.tool }
}

/// The open note in `rect`; only the `live` one of two side by side takes input.
pub fn show(app: &mut App, ui: &mut Ui, rect: Rect, live: bool, pal: &Palette, out: &mut Vec<Intent>) {
    let resp = ui.interact(rect, Id::unique(("canvas", live)), Sense::click_and_drag());
    let ctx = ui.ctx().clone();
    let modal = app.modal();

    if app.view.fit || app.view.show_all {
        let v = &mut app.view;
        let first = app.lib.notes.iter().find(|n| n.id == app.cur).and_then(|n| n.pages[SHEET].pdf.first().map(|f| f.rect()));
        match (app.lib.notes.iter().find(|n| n.id == app.cur).and_then(|n| n.pages[SHEET].bounds()), v.show_all) {
            (Some(b), true) => {
                let t = b.rotate_bb(v.turned());
                v.zoom = (rect.width() / (t.width() + 80.0)).min(rect.height() / (t.height() + 120.0)).clamp(0.1, 2.0);
                v.off = b.center().to_vec2() - v.back(rect.size() / 2.0);
            }
            // A PDF opens with its first page as wide as the window.
            (Some(b), false) if first.is_some() => {
                let f = first.unwrap_or(b).rotate_bb(v.turned());
                v.zoom = ((rect.width() - 48.0) / f.width()).clamp(0.1, 1.25);
                v.off = v.turned().inverse() * vec2(f.center().x - rect.width() / 2.0 / v.zoom, f.min.y - 24.0);
            }
            (Some(b), false) => {
                v.zoom = 1.0;
                v.off = v.turned().inverse() * (b.rotate_bb(v.turned()).min.to_vec2() - vec2(40.0, 40.0));
            }
            (None, _) => {
                v.zoom = 1.0;
                v.off = v.back(vec2(-40.0, -40.0));
            }
        }
        v.fit = false;
        v.show_all = false;
    }

    // Moving around: wheel (Shift for sideways), Ctrl+wheel and touchpad pinch, middle-button drags.
    let hovered = resp.hovered() || resp.dragged();
    if live && hovered && !modal {
        let (scroll, zoom, ptr, mt, middle) = ctx.input(|i| (i.smooth_scroll_delta, i.zoom_delta(), i.pointer.hover_pos(), i.multi_touch(), i.pointer.middle_down().then(|| i.pointer.delta())));
        // A touchscreen's own pinches are handled below.
        if mt.is_none() {
            if zoom != 1.0 {
                app.view.zoom_at(zoom, ptr.unwrap_or(rect.center()), rect.min);
            }
            app.view.pan(scroll);
        }
        if let Some(d) = middle {
            app.view.pan(d);
        }
    }

    // Fingers: one moves the sheet (unless fingers draw), two or more also zoom and turn it.
    if live {
        app.canvas_rect = rect;
    }
    for m in if live { std::mem::take(&mut app.finger_moves) } else { vec![] } {
        if modal {
            continue;
        }
        if m.fingers >= 2 && matches!(app.gesture, Gesture::Draw { source: Source::Touch, .. } | Gesture::Lasso { source: Source::Touch, .. }) {
            app.gesture = Gesture::None;
        }
        app.view.finger(m, rect.min);
        app.keep_turn();
    }

    // Two fingers tapping undo, three redo.
    if let Some(n) = app.tap.take_if(|_| live).filter(|_| !modal) {
        out.push(if n == 2 { Intent::Undo } else { Intent::Redo });
    }

    let z = app.view.zoom;
    let map = Map { rect, off: app.view.off, z, rot: app.view.turned() };
    app.page = SHEET;

    // Input.
    let samples = if live { std::mem::take(&mut app.samples) } else { vec![] };
    for s in samples {
        handle(app, &ctx, &map, rect, modal, s);
    }
    let fresh = live && tablet(app, map.visible(), out);

    // Paint.
    let painter = ui.painter_at(rect);
    let sheet = Sheet::of(pal);
    painter.rect_filled(rect, CornerRadius::ZERO, sheet.bg);
    let feather = 1.0 / ctx.pixels_per_point();
    let page = &app.note().pages[SHEET];
    paint_paper(&painter, page.paper, sheet, &map);
    paint_pdf(&painter, page, &map, &mut app.pdf.borrow_mut());
    paint_pictures(&painter, page, &map, &mut app.pdf.borrow_mut());
    let mapf = |x: f32, y: f32| map.screen(x, y);
    let vis = map.visible();
    for marker in [true, false] {
        for s in page.strokes.iter().filter(|s| s.marker == marker) {
            if s.bbox().intersects(vis) {
                paint_stroke(&painter, s, sheet.of_stroke(page, s), z, app.prefs.pressure, mapf, feather);
            }
        }
        if let Gesture::Draw { stroke, .. } = &app.gesture {
            if stroke.marker == marker {
                paint_stroke(&painter, stroke, sheet.of_stroke(page, stroke), z, app.prefs.pressure, mapf, feather);
            }
        }
        if let Some((stroke, _)) = app.tablet.as_ref().and_then(|t| t.stroke.as_ref()).filter(|_| live && !marker) {
            paint_stroke(&painter, stroke, sheet.of_stroke(page, stroke), z, app.prefs.pressure, mapf, feather);
        }
    }
    for (k, t) in page.texts.iter().enumerate() {
        if app.editing != Some((SHEET, k)) && t.rect().intersects(vis) {
            paint_text(&painter, t, sheet.at(page, t.pos[0], t.pos[1]), &map);
        }
    }
    if let Gesture::Lasso { pts, .. } = &app.gesture {
        if pts.len() > 1 {
            let sp: Vec<Pos2> = pts.iter().map(|p| map.screen(p.x, p.y)).collect();
            painter.extend(egui::Shape::dashed_line(&sp, epaint::Stroke::new(1.5, pal.mauve), 5.0, 4.0));
        }
    }
    // When the writing is out of sight, offer the way back.
    if live && page.bounds().is_some_and(|b| !b.intersects(vis)) {
        // Above the sheet, so a finger reaches it as a button.
        let at = pos2(rect.center().x - 90.0, rect.top() + 12.0);
        egui::Area::new(Id::unique("back-to-writing")).fixed_pos(at).order(egui::Order::Middle).show(&ctx, |ui| {
            let text = RichText::new("\u{f0b2}  Back to your notes").size(13.0).color(pal.mauve);
            if ui.add(egui::Button::new(text).fill(pal.surface0).corner_radius(CornerRadius::same(16)).min_size(vec2(180.0, 34.0))).clicked() {
                out.push(Intent::PageZoom(None));
            }
        });
    }

    if !live {
        return;
    }
    if let Some(mut t) = app.tablet.take() {
        t.preview(app.note(), vis, sheet.bg, sheet.text, fresh);
        app.tablet = Some(t);
    }
    straighten(app, &ctx, rect, pal, out);
    selection_ui(app, &ctx, &map, &painter, pal, out);
    text_editor(app, &ctx, &map, sheet);
    brush_outline(app, &ctx, &painter, rect, z, hovered);
}

fn handle(app: &mut App, ctx: &egui::Context, map: &Map, rect: Rect, modal: bool, s: crate::app::Sample) {
    let z = map.z;
    let pressure = if app.prefs.pressure && s.source == Source::Pen { s.pressure } else { 0.5 };
    match s.phase {
        Phase::Down => {
            if modal || !rect.contains(s.pos) {
                return;
            }
            if ctx.layer_id_at(s.pos).is_some_and(|l| l.order != egui::Order::Background) {
                return;
            }
            let (page, l) = (SHEET, map.local(s.pos));
            let grab = grab_at(app, map, s.pos);
            // A finger that doesn't draw only picks up what it lands on.
            if s.source == Source::Touch && !app.prefs.finger_draws && grab.is_none() {
                return;
            }
            if s.source == Source::Touch && app.fingers() > 1 {
                return;
            }
            // Its end got lost if the same thing presses again; the pen always gets to draw.
            match app.gesture.source() {
                None => {}
                Some(from) if from == s.source || s.source == Source::Pen => finish(app, ctx),
                Some(_) => return,
            }
            let tool = effective_tool(app, s.eraser);
            if tool != Tool::Text {
                app.finish_edit();
            }
            // The selection's corner resizes it, inside it moves it, and the lasso picks up a picture.
            match grab {
                Some(Grab::Resize(b)) => {
                    app.snapshot_page(page);
                    let orig = Box::new(app.note().pages[page].clone());
                    app.gesture = Gesture::Resize { page, anchor: b.min, corner: b.max, orig, source: s.source };
                    return;
                }
                Some(Grab::Move) => {
                    app.snapshot_page(page);
                    app.gesture = Gesture::Move { page, last: l, source: s.source };
                    return;
                }
                Some(Grab::Picture(i)) => {
                    app.finish_edit();
                    app.prefs.tool = Tool::Lasso;
                    app.selection = Some(Selection { page, pictures: vec![i], ..Default::default() });
                    app.snapshot_page(page);
                    app.gesture = Gesture::Move { page, last: l, source: s.source };
                    return;
                }
                None => {}
            }
            match tool {
                Tool::Pen | Tool::Marker => {
                    let marker = tool == Tool::Marker;
                    let (color, width) = if marker { (app.prefs.marker_color, app.prefs.marker_size) } else { (app.prefs.pen_color, app.prefs.pen_size()) };
                    app.gesture = Gesture::Draw { page, stroke: Stroke { color, width, marker, pts: vec![[l.x, l.y, pressure]] }, source: s.source };
                }
                Tool::Eraser => {
                    app.snapshot_page(page);
                    // The pen's own eraser always rubs out just what it touches.
                    let whole = app.prefs.erase_whole && !s.eraser;
                    app.gesture = Gesture::Erase { page, source: s.source, whole };
                    erase(app, page, l, whole);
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
            Gesture::Draw { stroke, source, .. } if *source == s.source => {
                let l = map.local(s.pos);
                let far = stroke.pts.last().is_none_or(|q| (q[0] - l.x).hypot(q[1] - l.y) >= 0.6 / z);
                if far {
                    stroke.pts.push([l.x, l.y, pressure]);
                }
            }
            Gesture::Erase { page, source, whole } if *source == s.source => {
                let (p, whole) = (*page, *whole);
                erase(app, p, map.local(s.pos), whole);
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
                    sel.pictures.iter().for_each(|&i| pg.pictures[i].translate(d.x, d.y));
                }
            }
            Gesture::Resize { page, anchor, corner, orig, source } if *source == s.source => {
                let (p, a, c) = (*page, *anchor, *corner);
                let l = map.local(s.pos);
                let d = c - a;
                let f = ((l - a).dot(d) / d.length_sq().max(1.0)).clamp(0.05, 40.0);
                let resized = orig.as_ref().clone();
                if let Some(sel) = app.selection.clone() {
                    app.note_mut().pages[p] = scaled(resized, &sel, a, f);
                }
            }
            _ => {}
        },
        Phase::Up | Phase::Leave => {
            if app.gesture.source() != Some(s.source) || (s.phase == Phase::Leave && s.source != Source::Mouse) {
                return;
            }
            finish(app, ctx);
        }
        Phase::Hover => {}
    }
}

/// What the phone drew since the last frame; true when it wants a fresh picture.
fn tablet(app: &mut App, vis: Rect, out: &mut Vec<Intent>) -> bool {
    use crate::tablet::In;
    let Some(mut t) = app.tablet.take() else { return false };
    let mut fresh = false;
    for m in t.take() {
        match m {
            In::Down { eraser, color, width, at } => {
                t.area = vis;
                let (c, w) = (color.unwrap_or(app.prefs.pen_color), width.unwrap_or(app.prefs.pen_sizes[app.prefs.pen_slot.min(2)]));
                if let Some(p) = t.down(eraser, c, w, at) {
                    app.snapshot_page(SHEET);
                    erase(app, SHEET, p, app.prefs.erase_whole);
                }
            }
            In::Move(pts) => {
                for p in t.more(&pts) {
                    erase(app, SHEET, p, app.prefs.erase_whole);
                }
            }
            In::Up => {
                if let Some(s) = t.up() {
                    app.snapshot_page(SHEET);
                    app.note_mut().pages[SHEET].strokes.push(s);
                }
                app.changed();
            }
            In::View(v) => {
                t.view = v;
                fresh = true;
            }
            In::Cmd(c) => match c.as_str() {
                "undo" => out.push(Intent::Undo),
                "redo" => out.push(Intent::Redo),
                "next" | "prev" => {
                    let n = app.lib.notes.len();
                    let i = app.lib.index(&app.cur).unwrap_or(0);
                    let j = if c == "next" { (i + 1) % n } else { (i + n - 1) % n };
                    t.up();
                    out.push(Intent::Open(app.lib.notes[j].id.clone()));
                }
                _ => {}
            },
            In::Hello => fresh = true,
        }
    }
    app.tablet = Some(t);
    fresh
}

/// Ends what is being done, keeping it.
fn finish(app: &mut App, ctx: &egui::Context) {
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
        Gesture::Erase { .. } | Gesture::Move { .. } | Gesture::Resize { .. } => app.changed(),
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
            let pictures: Vec<usize> = (0..pg.pictures.len()).filter(|&i| doc::point_in_poly(pg.pictures[i].rect().center(), &pts)).collect();
            let sel = Selection { page, strokes, texts, pictures };
            app.selection = (!sel.is_empty()).then_some(sel);
        }
        Gesture::None => {}
    }
}

fn erase(app: &mut App, page: usize, at: Pos2, whole: bool) {
    let r = app.prefs.eraser_size / 2.0;
    if app.note_mut().pages[page].erase(at, r, whole) {
        app.selection = None;
    }
}

/// While the sheet is turned: how far, and the way back.
fn straighten(app: &App, ctx: &egui::Context, rect: Rect, pal: &Palette, out: &mut Vec<Intent>) {
    let deg = app.view.rot.to_degrees().round();
    if deg == 0.0 {
        return;
    }
    egui::Area::new(Id::unique("straighten")).fixed_pos(pos2(rect.left() + 12.0, rect.top() + 10.0)).order(egui::Order::Middle).show(ctx, |ui| {
        let text = RichText::new(format!("\u{f0e2}  Straighten ({deg}°)")).size(13.0).color(pal.on_accent);
        if ui.add(egui::Button::new(text).fill(pal.mauve).corner_radius(CornerRadius::same(16)).min_size(vec2(0.0, 32.0))).clicked() {
            out.push(Intent::Turn(None));
        }
    });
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
    let c = map.corners(b);
    let sr = Rect::from_points(&c);
    painter.add(egui::Shape::convex_polygon(c.to_vec(), pal.mauve.gamma_multiply(0.08), epaint::PathStroke::NONE));
    dashed_outline(painter, c, pal.mauve);
    // The corner handle that resizes it, big enough for a finger.
    painter.circle(c[2], HANDLE * 0.45, pal.mauve, epaint::Stroke::new(2.0, Color32::WHITE));
    if matches!(app.gesture, Gesture::Move { .. } | Gesture::Resize { .. }) {
        return;
    }
    let n = sel.strokes.len() + sel.texts.len() + sel.pictures.len();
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
    let sheet = sheet.at(&app.note().pages[p], t.pos[0], t.pos[1]);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resizing_keeps_the_corner_still() {
        let mut page = Page::new(doc::Paper::Blank);
        page.pictures.push(doc::Picture { file: "p.png".into(), rect: [100.0, 100.0, 200.0, 100.0], px: 400 });
        page.strokes.push(Stroke { color: doc::AUTO, width: 2.0, marker: false, pts: vec![[100.0, 100.0, 0.5], [300.0, 200.0, 0.5]] });
        page.pictures.push(doc::Picture { file: "q.png".into(), rect: [0.0, 0.0, 10.0, 10.0], px: 10 });
        let sel = Selection { page: 0, strokes: vec![0], pictures: vec![0], ..Default::default() };
        let big = scaled(page.clone(), &sel, pos2(100.0, 100.0), 1.5);
        assert_eq!(big.pictures[0].rect, [100.0, 100.0, 300.0, 150.0]);
        assert_eq!(big.strokes[0].pts[1][..2], [400.0, 250.0]);
        assert_eq!(big.strokes[0].width, 3.0);
        assert_eq!(big.pictures[1], page.pictures[1], "what isn't selected stays");
    }
}
