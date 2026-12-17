//! The window: a slim bar above the note, a floating pen palette at the
//! bottom of the sheet, and a sidebar that goes from folders to the notes in
//! one, all in the theme's colours. Keyboard shortcuts, the command palette,
//! dialogs and toasts work as in the other Oxi apps.

use crate::app::{App, Folder, Intent, PickFor, RenameWhat, Tool};
use crate::doc::{self, Paper};
use crate::theme::Palette;
use eframe::egui::{
    self, pos2, vec2, Align, Align2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Id, Key, Layout, Margin, Modifiers, Rect, RichText, Sense, Stroke, Ui, UiBuilder,
};
use std::sync::Arc;

/// The same fonts as the other Oxi apps.
pub fn install_fonts(ctx: &egui::Context) {
    let home = crate::home();
    let mut f = FontDefinitions::default();
    let noto = |n: &str| std::path::PathBuf::from(format!("/usr/share/fonts/noto/{n}"));
    let jb = |n: &str| home.join(".local/share/fonts/JetBrainsMono").join(n);
    let mut load = |name: &str, paths: &[std::path::PathBuf]| -> Option<String> {
        let bytes = paths.iter().find_map(|p| std::fs::read(p).ok())?;
        f.font_data.insert(name.into(), Arc::new(FontData::from_owned(bytes)));
        Some(name.to_string())
    };
    let sans = load("sans", &[noto("NotoSans-Regular.ttf")]);
    let sans_medium = load("sans-medium", &[noto("NotoSans-SemiBold.ttf"), noto("NotoSans-Medium.ttf"), noto("NotoSans-Bold.ttf")]);
    let sans_bold = load("sans-bold", &[noto("NotoSans-Bold.ttf")]);
    let icons = load("icons", &[jb("JetBrainsMonoNerdFontPropo-Regular.ttf")]);
    let mono_font = load("mono", &[jb("JetBrainsMonoNerdFontMono-Regular.ttf")]);
    let defaults = f.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let chain = |first: Option<String>| first.into_iter().chain(icons.clone()).chain(defaults.iter().cloned()).collect::<Vec<_>>();
    f.families.insert(FontFamily::Proportional, chain(sans.clone()));
    f.families.insert(FontFamily::Name("medium".into()), chain(sans_medium.clone().or(sans.clone())));
    f.families.insert(FontFamily::Name("bold".into()), chain(sans_bold.or(sans_medium).or(sans)));
    let mono_defaults = f.families.get(&FontFamily::Monospace).cloned().unwrap_or_default();
    f.families.insert(FontFamily::Monospace, mono_font.into_iter().chain(icons.clone()).chain(mono_defaults).collect());
    // The desktop's own fonts go first; these stay as the fallback.
    crate::sysfont::install(ctx, f);
}

fn prop(size: f32) -> FontId {
    FontId::proportional(size)
}
fn medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("medium".into()))
}
fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

fn primary(text: &str, pal: &Palette) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text.to_string()).color(pal.on_accent)).fill(pal.mauve)
}

pub fn home_short(p: &str) -> String {
    let home = crate::home().to_string_lossy().into_owned();
    match p.strip_prefix(&home) {
        Some(r) if r.is_empty() || r.starts_with('/') => format!("~{r}"),
        _ => p.to_string(),
    }
}

fn when(t: i64) -> String {
    let Some(d) = chrono::DateTime::from_timestamp(t, 0).map(|d| d.with_timezone(&chrono::Local)) else { return String::new() };
    let now = chrono::Local::now();
    if d.date_naive() == now.date_naive() { d.format("%H:%M").to_string() } else { d.format("%d/%m/%Y").to_string() }
}

pub const PEN_COLORS: [([u8; 4], &str); 7] = [
    (doc::AUTO, "White"),
    (doc::BLUE, "Blue"),
    ([0x30, 0xd1, 0x58, 0xff], "Green"),
    ([0xff, 0xd6, 0x0a, 0xff], "Yellow"),
    (doc::RED, "Red"),
    ([0xbf, 0x5a, 0xf2, 0xff], "Purple"),
    ([0xff, 0x9f, 0x0a, 0xff], "Orange"),
];

pub const MARKER_COLORS: [([u8; 4], &str); 6] = [
    (doc::YELLOW_HL, "Yellow"),
    (doc::GREEN_HL, "Green"),
    ([0xff, 0x8a, 0xc8, 0xff], "Pink"),
    ([0x6c, 0xc4, 0xff, 0xff], "Blue"),
    ([0xff, 0xa9, 0x4d, 0xff], "Orange"),
    ([0xc3, 0x9b, 0xff, 0xff], "Purple"),
];

pub fn draw(app: &mut App, ui: &mut Ui) -> Vec<Intent> {
    let mut out = Vec::new();
    let pal = app.pal;
    let ctx = ui.ctx().clone();
    keyboard(app, &ctx, &mut out);

    if app.prefs.sidebar {
        let w = ui.available_width();
        egui::Panel::left("side")
            .resizable(true)
            .default_size(300.0)
            .size_range(230.0..=(w * 0.4).max(250.0))
            .frame(egui::Frame::NONE.fill(pal.mantle).stroke(Stroke::new(1.0, pal.surface0)))
            .show(ui, |ui| sidebar(app, ui, &pal, &mut out));
    }

    egui::Panel::top("toolbar")
        .exact_size(48.0)
        .frame(egui::Frame::NONE.fill(pal.base).inner_margin(Margin::symmetric(10, 0)))
        .show_separator_line(false)
        .show(ui, |ui| toolbar(app, ui, &pal, &mut out));

    egui::CentralPanel::default().frame(egui::Frame::NONE.fill(pal.base)).show(ui, |ui| {
        let r = ui.max_rect();
        panes(app, ui, r, &pal, &mut out);
        if app.prefs.tools_shown {
            tool_palette(app, &ctx, r, &pal, &mut out);
        }
    });

    confirm(app, &ctx, &pal, &mut out);
    quit_ask(app, &ctx, &pal, &mut out);
    rename(app, &ctx, &pal, &mut out);
    pdf_password(app, &ctx, &pal, &mut out);
    note_chooser(app, &ctx, &pal, &mut out);
    palette(app, &ctx, &pal, &mut out);
    toast(app, &ctx, &pal);
    out
}

/// The open note, or two: side by side, or one above the other on a tall window.
fn panes(app: &mut App, ui: &mut Ui, r: Rect, pal: &Palette, out: &mut Vec<Intent>) {
    let Some(other) = app.other.as_ref().map(|o| o.cur.clone()) else {
        crate::canvas::show(app, ui, r, true, pal, out);
        return;
    };
    let (a, b) = if r.width() >= r.height() { r.split_left_right_at_fraction(0.5) } else { r.split_top_bottom_at_fraction(0.5) };
    for (half, first) in [(a, true), (b, false)] {
        let live = first == app.first;
        let (head, body) = half.split_top_bottom_at_y(half.top() + 40.0);
        if live {
            crate::canvas::show(app, ui, body, true, pal, out);
        } else {
            app.with_other(|app| crate::canvas::show(app, ui, body, false, pal, out));
            app.other_rect = body;
        }
        let id = if live { &app.cur } else { &other };
        let title = app.lib.index(id).map(|i| app.lib.notes[i].title.clone()).unwrap_or_default();
        let resp = ui.interact(head, Id::unique(("pane", first)), Sense::click()).on_hover_text("Use this note");
        let close = Rect::from_min_max(pos2(head.right() - 44.0, head.top()), head.max);
        let x = ui.interact(close, Id::unique(("pane-close", first)), Sense::click());
        // Big enough for a finger: which note this side shows.
        let change = Rect::from_min_max(pos2(close.left() - 104.0, head.top() + 4.0), pos2(close.left() - 4.0, head.bottom() - 4.0));
        let ch = ui.interact(change, Id::unique(("pane-change", first)), Sense::click());
        let (fill, text) = if live { (pal.mauve, pal.on_accent) } else { (pal.surface0, pal.text) };
        ui.painter().rect_filled(head, CornerRadius::ZERO, fill);
        let ink = if ch.hovered() { pal.surface1 } else { pal.base };
        ui.painter().rect_filled(change, CornerRadius::same(8), ink.gamma_multiply(0.9));
        ui.painter().text(change.center(), Align2::CENTER_CENTER, "\u{f0ec}  Change", medium(13.0), pal.text);
        ui.painter_at(Rect::from_min_max(head.min, pos2(change.left() - 6.0, head.bottom()))).text(pos2(head.left() + 14.0, head.center().y), Align2::LEFT_CENTER, title, medium(14.0), text);
        ui.painter().text(close.center(), Align2::CENTER_CENTER, "\u{f00d}", prop(17.0), text);
        if ch.on_hover_text("Choose the note on this side").clicked() {
            out.push(Intent::Pick(if live { PickFor::Live } else { PickFor::Other }));
        } else if x.on_hover_text("Close this side").clicked() {
            out.push(Intent::ClosePane(live));
        } else if resp.clicked() && !live {
            out.push(Intent::OtherPane);
        }
    }
    let line = if a.right() < r.right() { [a.right_top(), a.right_bottom()] } else { [a.left_bottom(), a.right_bottom()] };
    ui.painter().line_segment(line, Stroke::new(2.0, pal.overlay0));
}

/// A big list of the notes, for choosing one with a finger.
fn note_chooser(app: &mut App, ctx: &egui::Context, pal: &Palette, out: &mut Vec<Intent>) {
    let Some(to) = app.pick else { return };
    let mut query = std::mem::take(&mut app.pick_query);
    let app_ = &*app;
    let other = app_.other.as_ref().map(|o| o.cur.as_str());
    let title = |id: &str| app_.lib.index(id).map(|i| app_.lib.notes[i].title.clone()).unwrap_or_default();
    let heading = match to {
        PickFor::Beside => format!("Open next to “{}”", title(&app_.cur)),
        PickFor::Live | PickFor::Other => "Show on this side".to_string(),
    };
    // The note already on the side being chosen for.
    let here = if to == PickFor::Other { other.unwrap_or_default() } else { app_.cur.as_str() };
    let words: Vec<String> = query.to_lowercase().split_whitespace().map(String::from).collect();
    let mut list: Vec<usize> = (0..app_.lib.notes.len())
        .filter(|&i| {
            let n = &app_.lib.notes[i];
            let text = format!("{} {} {}", n.title, n.notebook, n.typed()).to_lowercase();
            words.iter().all(|w| text.contains(w))
        })
        .collect();
    list.sort_by_key(|&i| std::cmp::Reverse(app_.lib.notes[i].modified));
    let screen = ctx.content_rect();
    let sheet = crate::canvas::Sheet::of(pal);
    let mut chosen = None;
    let mut cancel = false;
    let resp = egui::Modal::new(Id::unique("note-chooser")).show(ctx, |ui| {
        ui.set_width((screen.width() - 40.0).clamp(280.0, 560.0));
        ui.heading(heading.as_str());
        ui.add_space(8.0);
        ui.add(egui::TextEdit::singleline(&mut query).hint_text("\u{f002}  Search notes").desired_width(f32::INFINITY).min_size(vec2(0.0, 34.0)));
        ui.add_space(6.0);
        egui::ScrollArea::vertical().max_height((screen.height() * 0.62).max(200.0)).show(ui, |ui| {
            for &i in &list {
                let n = &app_.lib.notes[i];
                let is_here = n.id == here;
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 72.0), if is_here { Sense::hover() } else { Sense::click() });
                let p = ui.painter_at(rect);
                if resp.hovered() || resp.is_pointer_button_down_on() {
                    p.rect_filled(rect, CornerRadius::same(10), pal.surface0);
                }
                let thumb = Rect::from_min_size(rect.min + vec2(8.0, 6.0), vec2(48.0, 60.0));
                p.rect_filled(thumb, CornerRadius::same(4), sheet.bg);
                crate::canvas::paint_thumbnail(&p, &n.pages[0], sheet, thumb, &mut app_.pdf.borrow_mut());
                p.rect_stroke(thumb, CornerRadius::same(4), Stroke::new(1.0, pal.surface1), egui::StrokeKind::Inside);
                let x = thumb.right() + 14.0;
                let color = if is_here { pal.overlay1 } else { pal.text };
                p.text(pos2(x, rect.top() + 24.0), Align2::LEFT_CENTER, n.title.as_str(), medium(15.0), color);
                let side = if is_here {
                    "  ·  on this side"
                } else if other == Some(n.id.as_str()) || (to == PickFor::Other && n.id == app_.cur) {
                    "  ·  on the other side: they swap"
                } else {
                    ""
                };
                p.text(pos2(x, rect.top() + 48.0), Align2::LEFT_CENTER, format!("{}  ·  {}{side}", n.notebook, when(n.modified)), prop(12.5), pal.overlay1);
                if resp.clicked() {
                    chosen = Some(n.id.clone());
                }
            }
            if list.is_empty() {
                ui.label(RichText::new("No notes match.").color(pal.overlay1));
            }
        });
        ui.add_space(8.0);
        if ui.add(egui::Button::new(RichText::new("Cancel").size(15.0)).min_size(vec2(120.0, 40.0))).clicked() {
            cancel = true;
        }
    });
    app.pick_query = query;
    if let Some(id) = chosen {
        out.push(Intent::Chosen(id));
    } else if cancel || resp.should_close() {
        app.pick = None;
    }
}

fn keyboard(app: &mut App, ctx: &egui::Context, out: &mut Vec<Intent>) {
    let modal = app.confirm.is_some() || app.palette_open || app.rename.is_some() || app.quit_ask || app.pdf_ask.is_some() || app.pick.is_some();
    let typing = ctx.text_edit_focused();
    if !modal && !typing {
        ctx.memory_mut(|m| {
            if let Some(id) = m.focused() {
                m.surrender_focus(id);
            }
        });
    }
    let has_sel = app.selection.is_some();
    let id = app.cur.clone();
    ctx.input_mut(|i| {
        if i.consume_key(Modifiers::COMMAND, Key::P) {
            out.push(Intent::Palette);
        }
        if i.consume_key(Modifiers::COMMAND, Key::Q) {
            out.push(Intent::Quit);
        }
        if i.consume_key(Modifiers::COMMAND, Key::Equals) || i.consume_key(Modifiers::COMMAND, Key::Plus) {
            out.push(Intent::Zoom(0.1));
        }
        if i.consume_key(Modifiers::COMMAND, Key::Minus) {
            out.push(Intent::Zoom(-0.1));
        }
        if i.consume_key(Modifiers::COMMAND, Key::Num0) {
            out.push(Intent::Zoom(0.0));
        }
        if modal {
            return;
        }
        let keys: &[(Modifiers, Key, Intent)] = &[
            (Modifiers::COMMAND | Modifiers::SHIFT, Key::N, Intent::NewNotebook),
            (Modifiers::COMMAND, Key::N, Intent::NewNote(None)),
            (Modifiers::COMMAND, Key::O, Intent::OpenPdf),
            (Modifiers::COMMAND, Key::E, Intent::Export(id.clone())),
            (Modifiers::COMMAND, Key::B, Intent::ToggleSidebar),
            (Modifiers::COMMAND, Key::F, Intent::FocusSearch),
            (Modifiers::COMMAND, Key::S, Intent::Save),
            (Modifiers::COMMAND | Modifiers::SHIFT, Key::M, Intent::ToggleTools),
            (Modifiers::COMMAND | Modifiers::SHIFT, Key::Num0, Intent::PageZoom(None)),
            (Modifiers::NONE, Key::F2, Intent::Rename(RenameWhat::Note(id.clone()))),
        ];
        for (m, k, it) in keys {
            if i.consume_key(*m, *k) {
                out.push(it.clone());
            }
        }
        if typing {
            return;
        }
        let keys: &[(Modifiers, Key, Intent)] = &[
            (Modifiers::COMMAND | Modifiers::SHIFT, Key::Z, Intent::Redo),
            (Modifiers::COMMAND, Key::Z, Intent::Undo),
            (Modifiers::COMMAND, Key::Y, Intent::Redo),
            (Modifiers::COMMAND, Key::D, Intent::SelDuplicate),
            (Modifiers::NONE, Key::P, Intent::SetTool(Tool::Pen)),
            (Modifiers::NONE, Key::H, Intent::SetTool(Tool::Marker)),
            (Modifiers::NONE, Key::E, Intent::SetTool(Tool::Eraser)),
            (Modifiers::NONE, Key::L, Intent::SetTool(Tool::Lasso)),
            (Modifiers::NONE, Key::T, Intent::SetTool(Tool::Text)),
        ];
        for (m, k, it) in keys {
            if i.consume_key(*m, *k) {
                out.push(it.clone());
            }
        }
        if has_sel && (i.consume_key(Modifiers::NONE, Key::Delete) || i.consume_key(Modifiers::NONE, Key::Backspace)) {
            out.push(Intent::SelDelete);
        }
        if i.consume_key(Modifiers::NONE, Key::Escape) {
            app.selection = None;
        }
        let grow = if i.consume_key(Modifiers::NONE, Key::CloseBracket) { 1.2 } else if i.consume_key(Modifiers::NONE, Key::OpenBracket) { 1.0 / 1.2 } else { 1.0 };
        if grow != 1.0 {
            resize_tool(app, grow);
        }
        for e in &i.events {
            match e {
                egui::Event::Copy => out.push(Intent::Copy),
                egui::Event::Cut => out.push(Intent::Cut),
                egui::Event::Paste(_) => out.push(Intent::Paste),
                _ => {}
            }
        }
    });
}

fn resize_tool(app: &mut App, f: f32) {
    let p = &mut app.prefs;
    match p.tool {
        Tool::Pen => {
            let s = p.pen_slot.min(2);
            p.pen_sizes[s] = (p.pen_sizes[s] * f).clamp(0.5, 16.0);
        }
        Tool::Marker => p.marker_size = (p.marker_size * f).clamp(6.0, 48.0),
        Tool::Eraser => p.eraser_size = (p.eraser_size * f).clamp(4.0, 80.0),
        Tool::Text => p.text_size = (p.text_size * f).clamp(10.0, 72.0),
        Tool::Lasso => {}
    }
}

/// An icon button in the accent colour; `on` gives it a filled background.
fn bar_icon(ui: &mut Ui, icon: &str, enabled: bool, on: bool, pal: &Palette, tip: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(38.0, 38.0), if enabled { Sense::click() } else { Sense::hover() });
    let p = ui.painter();
    if on {
        p.rect_filled(rect.shrink(2.0), CornerRadius::same(9), pal.mauve);
    } else if enabled && resp.hovered() {
        p.rect_filled(rect.shrink(2.0), CornerRadius::same(9), pal.surface0);
    }
    let c = if !enabled { pal.surface2 } else if on { pal.on_accent } else { pal.mauve };
    p.text(rect.center(), Align2::CENTER_CENTER, icon, prop(18.0), c);
    resp.on_hover_text(tip)
}

/// The note menu: rename, pin, move, export, delete.
fn note_menu(app: &App, ui: &mut Ui, id: &str, pal: &Palette, out: &mut Vec<Intent>) {
    ui.set_min_width(230.0);
    let Some(i) = app.lib.index(id) else { return };
    let n = &app.lib.notes[i];
    if ui.button("\u{f040}  Rename…").clicked() {
        out.push(Intent::Rename(RenameWhat::Note(id.into())));
    }
    if ui.button(if n.favorite { "\u{f08d}  Unpin note" } else { "\u{f08d}  Pin note" }).clicked() {
        out.push(Intent::Favorite(id.into()));
    }
    ui.menu_button("\u{f07b}  Move to folder", |ui| {
        for nb in &app.lib.notebooks {
            if ui.add_enabled(*nb != n.notebook, egui::Button::new(nb.as_str())).clicked() {
                out.push(Intent::MoveNote(id.into(), nb.clone()));
            }
        }
    });
    if ui.button("\u{f24d}  Open next to the other note").clicked() {
        out.push(Intent::OpenBeside(id.into()));
    }
    if ui.button("\u{f1c1}  Export as PDF").on_hover_text("Saved in your Documents folder, under Oxinotes").clicked() {
        out.push(Intent::Export(id.into()));
    }
    ui.separator();
    if ui.button(RichText::new("\u{f1f8}  Delete note…").color(pal.red)).clicked() {
        out.push(Intent::DeleteNote(id.into()));
    }
}

fn toolbar(app: &mut App, ui: &mut Ui, pal: &Palette, out: &mut Vec<Intent>) {
    let full = ui.max_rect();
    let id = app.cur.clone();
    ui.scope_builder(UiBuilder::new().max_rect(full).layout(Layout::left_to_right(Align::Center)), |ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        if bar_icon(ui, "\u{f0db}", true, false, pal, "Show / hide the folders (Ctrl+B)").clicked() {
            out.push(Intent::ToggleSidebar);
        }
        ui.add_space(8.0);
        // Undo and redo live in the pen palette; up here only while it's hidden.
        if !app.prefs.tools_shown {
            if bar_icon(ui, "\u{f0e2}", app.can_undo(), false, pal, "Undo (Ctrl+Z)").clicked() {
                out.push(Intent::Undo);
            }
            if bar_icon(ui, "\u{f01e}", app.can_redo(), false, pal, "Redo (Ctrl+Y)").clicked() {
                out.push(Intent::Redo);
            }
            ui.add_space(8.0);
        }
        let wide = full.width() > 610.0;
        let unsaved = !app.unsaved().is_empty();
        let tip = if unsaved { "Save your changes (Ctrl+S)" } else { "Everything is saved" };
        let save = if full.width() > 530.0 {
            let b = if unsaved { primary("\u{f0c7}  Save", pal) } else { egui::Button::new(RichText::new("\u{f00c}  Saved").color(pal.overlay1)) };
            ui.add_enabled(unsaved, b.min_size(vec2(84.0, 32.0))).on_hover_text(tip)
        } else {
            bar_icon(ui, "\u{f0c7}", unsaved, false, pal, tip)
        };
        if save.clicked() {
            out.push(Intent::Save);
        }
        if bar_icon(ui, "\u{f044}", true, false, pal, "New note (Ctrl+N)").clicked() {
            out.push(Intent::NewNote(None));
        }
        ui.add_space(6.0);
        let tip = "Open a PDF to write on (Ctrl+O)";
        // With its name where there's room.
        let pdf = if wide { ui.add(primary("\u{f1c1}  Open PDF", pal).min_size(vec2(0.0, 32.0))).on_hover_text(tip) } else { bar_icon(ui, "\u{f1c1}", true, false, pal, tip) };
        if pdf.clicked() {
            out.push(Intent::OpenPdf);
        }
        if bar_icon(ui, "\u{f03e}", true, false, pal, "Put a picture in this note").clicked() {
            out.push(Intent::AddPicture);
        }
    });
    ui.scope_builder(UiBuilder::new().max_rect(full).layout(Layout::right_to_left(Align::Center)), |ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        if app.prefs.tools_shown {
            ui.add_space(4.0);
            if ui.add(egui::Button::new(RichText::new("Done").font(medium(15.0)).color(pal.mauve)).frame(false)).on_hover_text("Put the pen tools away (Ctrl+Shift+M)").clicked() {
                out.push(Intent::ToggleTools);
            }
            ui.add_space(4.0);
        }
        if bar_icon(ui, "\u{f24d}", true, app.other.is_some(), pal, if app.other.is_some() { "Close the second note" } else { "Two notes side by side" }).clicked() {
            out.push(Intent::ToggleSplit);
        }
        let more = bar_icon(ui, "\u{f141}", true, false, pal, "More");
        egui::Popup::menu(&more).show(|ui| more_menu(app, ui, &id, pal, out));
        if bar_icon(ui, "\u{f040}", true, app.prefs.tools_shown, pal, "Show / hide the pen tools (Ctrl+Shift+M)").clicked() {
            out.push(Intent::ToggleTools);
        }
        let share = bar_icon(ui, "\u{f045}", true, false, pal, "Export this note as a PDF (Ctrl+E)");
        if share.clicked() {
            out.push(Intent::Export(id.clone()));
        }
        let cur = app.note().pages[0].paper;
        let lines = bar_icon(ui, "\u{f00a}", true, false, pal, "Lines and grids");
        egui::Popup::menu(&lines).show(|ui| {
            ui.set_min_width(200.0);
            ui.label(RichText::new("LINES & GRIDS").font(medium(11.0)).color(pal.subtext0));
            for p in Paper::ALL {
                if ui.radio(cur == p, format!("{}  {}", p.icon(), p.label())).clicked() {
                    out.push(Intent::SetPaper(p));
                }
            }
        });
    });
}

fn more_menu(app: &App, ui: &mut Ui, id: &str, pal: &Palette, out: &mut Vec<Intent>) {
    ui.label(RichText::new(app.note().title.as_str()).font(medium(13.0)).color(pal.subtext1));
    ui.separator();
    note_menu(app, ui, id, pal, out);
    ui.separator();
    if ui.button("\u{f0c7}  Save (Ctrl+S)").clicked() {
        out.push(Intent::Save);
    }
    if ui.button("\u{f065}  Show all of the note (Ctrl+Shift+0)").clicked() {
        out.push(Intent::PageZoom(None));
    }
    if ui.button("\u{f01e}  Turn the page right").on_hover_text("Or twist two fingers on it").clicked() {
        out.push(Intent::Turn(Some(std::f32::consts::FRAC_PI_2)));
    }
    ui.separator();
    if ui.radio(app.prefs.finger_draws, "Draw with fingers too").on_hover_text("Off: fingers scroll, zoom and turn the page, the pen draws").clicked() {
        out.push(Intent::ToggleFinger);
    }
    if ui.radio(app.prefs.pressure, "Pen pressure").clicked() {
        out.push(Intent::TogglePressure);
    }
    let (text, color) = if app.pen_seen {
        ("\u{f040}  Stylus: pressure, eraser end and palm rejection working", pal.green)
    } else if app.pen_ready() {
        ("\u{f040}  Stylus ready, waiting for the pen", pal.subtext0)
    } else {
        ("\u{f040}  Stylus works as a mouse here (no pressure)", pal.subtext0)
    };
    ui.label(RichText::new(text).size(12.0).color(color));
    ui.separator();
    if ui.button("\u{f0c9}  All commands… (Ctrl+P)").clicked() {
        out.push(Intent::Palette);
    }
    if ui.button("\u{f07c}  Open the export folder").clicked() {
        out.push(Intent::OpenExports);
    }
}

// ---------- The floating pen palette ----------

fn swatch(ui: &mut Ui, fill: Color32, selected: bool, pal: &Palette, tip: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(28.0, 26.0), Sense::click());
    let p = ui.painter();
    let c = rect.center();
    if selected {
        p.circle_stroke(c, 12.0, Stroke::new(2.0, pal.text));
    }
    p.circle_filled(c, if selected { 8.5 } else { 10.0 }, fill);
    if !selected && resp.hovered() {
        p.circle_stroke(c, 11.0, Stroke::new(1.0, pal.overlay1));
    }
    resp.on_hover_text(tip)
}

fn rgba(c: [u8; 4]) -> Color32 {
    Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3])
}

/// Five colours and a colour wheel for one of your own, in two rows of three.
fn colors(ui: &mut Ui, cur: &mut [u8; 4], custom: &mut [u8; 4], presets: &[([u8; 4], &str)], pal: &Palette) -> bool {
    let mut changed = false;
    let ink = crate::canvas::Sheet::of(pal);
    let mut r = None;
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing = vec2(2.0, 0.0);
        for row in 0..2 {
            ui.horizontal(|ui| {
                for k in row * 3..row * 3 + 3 {
                    if let Some((c, name)) = presets.get(k).filter(|_| k < 5) {
                        if swatch(ui, ink.ink(*c), cur == c, pal, name).clicked() {
                            *cur = *c;
                            changed = true;
                        }
                    } else {
                        r = Some(swatch(ui, rgba(*custom), cur == custom, pal, "Your own colour: click again to pick it"));
                    }
                }
            });
        }
    });
    let Some(r) = r else { return changed };
    // A rainbow ring marks the colour wheel.
    let c = r.rect.center();
    for k in 0..24 {
        let a = k as f32 / 24.0 * std::f32::consts::TAU;
        let col: Color32 = egui::ecolor::Hsva::new(k as f32 / 24.0, 0.85, 1.0, 1.0).into();
        ui.painter().circle_filled(c + vec2(a.cos(), a.sin()) * 10.0, 2.0, col);
    }
    let was = *cur == *custom;
    if r.clicked() {
        *cur = *custom;
        changed = true;
    }
    if was {
        egui::Popup::menu(&r).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            let mut c = rgba(*custom);
            if egui::color_picker::color_picker_color32(ui, &mut c, egui::color_picker::Alpha::Opaque) {
                *custom = c.to_srgba_unmultiplied();
                *cur = *custom;
                changed = true;
            }
        });
    }
    changed
}

fn chip(ui: &mut Ui, text: &str, on: bool, pal: &Palette, tip: &str) -> bool {
    let b = egui::Button::new(RichText::new(text).size(12.5).color(if on { pal.on_accent } else { pal.text })).fill(if on { pal.mauve } else { pal.surface1 }).corner_radius(CornerRadius::same(14)).min_size(vec2(0.0, 28.0));
    ui.add(b).on_hover_text(tip).clicked()
}

fn round_button(ui: &mut Ui, icon: &str, enabled: bool, pal: &Palette, tip: &str) -> bool {
    let (rect, r) = ui.allocate_exact_size(vec2(32.0, 52.0), if enabled { Sense::click() } else { Sense::hover() });
    let c = rect.center();
    ui.painter().circle_filled(c, 14.0, if enabled && r.hovered() { pal.surface2 } else { pal.surface1 });
    ui.painter().text(c, Align2::CENTER_CENTER, icon, prop(13.0), if enabled { pal.text } else { pal.overlay0 });
    enabled && r.on_hover_text(tip).clicked()
}

/// A tool standing up in the palette, drawn as what it is: a pen with its ink
/// at the tip, a highlighter's flat nib, an eraser block, a lasso pen, a text pen.
fn paint_tool(p: &egui::Painter, rect: Rect, t: Tool, on: bool, ink: Color32, marker: Color32, pal: &Palette) {
    let lift = if on { -9.0 } else { 0.0 };
    let w = 15.0;
    let body = Rect::from_min_max(pos2(rect.center().x - w / 2.0, rect.top() + 20.0 + lift), pos2(rect.center().x + w / 2.0, rect.bottom() + 6.0));
    let shell = if on { pal.subtext1 } else { pal.overlay1 };
    let tip_top = body.top() - 13.0;
    let cx = body.center().x;
    match t {
        Tool::Eraser => {
            p.rect_filled(Rect::from_min_max(pos2(body.left(), tip_top + 3.0), body.max), CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 }, shell);
            p.rect_filled(Rect::from_min_max(pos2(body.left(), tip_top + 3.0), pos2(body.right(), body.top() - 2.0)), CornerRadius { nw: 6, ne: 6, sw: 0, se: 0 }, pal.pink);
        }
        Tool::Marker => {
            p.rect_filled(body, CornerRadius::same(2), shell);
            p.add(egui::Shape::convex_polygon(vec![pos2(body.left() + 2.0, body.top()), pos2(body.right() - 2.0, body.top()), pos2(body.right() - 3.0, tip_top + 2.0), pos2(body.left() + 3.0, tip_top + 6.0)], marker, Stroke::NONE));
            p.rect_filled(Rect::from_min_size(pos2(body.left(), body.top() + 10.0), vec2(w, 5.0)), CornerRadius::ZERO, marker);
        }
        _ => {
            p.rect_filled(body, CornerRadius::same(2), shell);
            p.add(egui::Shape::convex_polygon(vec![pos2(body.left(), body.top()), pos2(body.right(), body.top()), pos2(cx, tip_top)], shell, Stroke::NONE));
            let nib = if t == Tool::Lasso { pal.overlay0 } else { ink };
            p.add(egui::Shape::convex_polygon(vec![pos2(cx - 3.0, tip_top + 6.0), pos2(cx + 3.0, tip_top + 6.0), pos2(cx, tip_top)], nib, Stroke::NONE));
            let mark = match t {
                Tool::Text => "A",
                Tool::Lasso => "\u{f245}",
                _ => "",
            };
            p.text(body.center_top() + vec2(0.0, 13.0), Align2::CENTER_CENTER, mark, prop(10.0), pal.base);
            if t == Tool::Pen {
                p.rect_filled(Rect::from_min_size(pos2(body.left(), body.top() + 8.0), vec2(w, 3.0)), CornerRadius::ZERO, ink);
            }
        }
    }
}

/// The pen palette floating at the bottom of the page: tools standing up, the
/// chosen one raised; tap it again for its size. Colours to its right.
fn tool_palette(app: &mut App, ctx: &egui::Context, canvas: Rect, pal: &Palette, out: &mut Vec<Intent>) {
    let settings_id = Id::unique("tool-settings");
    let mut settings = ctx.data(|d| d.get_temp::<bool>(settings_id)).unwrap_or(false);
    let mut save = false;
    let bar = egui::Area::new(Id::unique("tool-palette"))
        .order(egui::Order::Foreground)
        .pivot(Align2::CENTER_BOTTOM)
        .fixed_pos(pos2(canvas.center().x, canvas.bottom() - 16.0))
        .show(ctx, |ui| {
            egui::Frame::NONE
                .fill(pal.mantle)
                .stroke(Stroke::new(1.0, pal.surface1))
                .corner_radius(CornerRadius::same(24))
                .shadow(egui::epaint::Shadow { offset: [0, 4], blur: 18, spread: 0, color: Color32::from_black_alpha(160) })
                .inner_margin(Margin { left: 10, right: 10, top: 2, bottom: 0 })
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        if round_button(ui, "\u{f0e2}", app.can_undo(), pal, "Undo (Ctrl+Z)") {
                            out.push(Intent::Undo);
                        }
                        if round_button(ui, "\u{f01e}", app.can_redo(), pal, "Redo (Ctrl+Y)") {
                            out.push(Intent::Redo);
                        }
                        ui.add_space(10.0);
                        let p = &app.prefs;
                        let sheet = crate::canvas::Sheet::of(pal);
                        let (ink, marker) = (sheet.ink(p.pen_color), sheet.ink(p.marker_color));
                        for t in [Tool::Text, Tool::Pen, Tool::Marker, Tool::Eraser, Tool::Lasso] {
                            let on = p.tool == t;
                            let (rect, r) = ui.allocate_exact_size(vec2(34.0, 56.0), Sense::click());
                            // Tools stand in the palette and sink into its bottom edge.
                            paint_tool(&ui.painter().with_clip_rect(rect), rect, t, on, ink, marker, pal);
                            if r.on_hover_text(format!("{} ({}): tap again for its size", t.label(), &t.label()[..1])).clicked() {
                                if on {
                                    settings = !settings;
                                } else {
                                    settings = false;
                                    out.push(Intent::SetTool(t));
                                }
                            }
                        }
                        let (sep, _) = ui.allocate_exact_size(vec2(17.0, 34.0), Sense::hover());
                        ui.painter().line_segment([sep.center_top(), sep.center_bottom()], Stroke::new(1.0, pal.surface2));
                        let p = &mut app.prefs;
                        match p.tool {
                            Tool::Pen | Tool::Text | Tool::Marker => {
                                let marker = p.tool == Tool::Marker;
                                save |= if marker { colors(ui, &mut p.marker_color, &mut p.marker_custom, &MARKER_COLORS, pal) } else { colors(ui, &mut p.pen_color, &mut p.pen_custom, &PEN_COLORS, pal) };
                                if round_button(ui, "\u{f1fb}", true, pal, "Pick a colour from anywhere on the screen") {
                                    out.push(Intent::PickColor(marker));
                                }
                            }
                            Tool::Eraser => {
                                if chip(ui, "Pixel eraser", !p.erase_whole, pal, "Erase only where you rub") && p.erase_whole {
                                    out.push(Intent::ToggleEraseWhole);
                                }
                                if chip(ui, "Object eraser", p.erase_whole, pal, "Touching a stroke erases all of it. The pen's own eraser still rubs out only what it touches") && !p.erase_whole {
                                    out.push(Intent::ToggleEraseWhole);
                                }
                            }
                            Tool::Lasso => {
                                let hint = if app.selection.is_some() { "Drag to move · Del deletes" } else { "Circle what you want to select" };
                                ui.label(RichText::new(hint).size(12.5).color(pal.subtext0));
                            }
                        }
                        ui.add_space(6.0);
                        if round_button(ui, "\u{f141}", true, pal, "Size and other settings of this tool") {
                            settings = !settings;
                        }
                    });
                });
        });
    // Tap the chosen tool again: its size (and pressure) above the palette.
    if settings {
        let at = pos2(bar.response.rect.center().x, bar.response.rect.top() - 10.0);
        let pop = egui::Area::new(Id::unique("tool-settings-pop")).order(egui::Order::Foreground).pivot(Align2::CENTER_BOTTOM).fixed_pos(at).show(ctx, |ui| {
            egui::Frame::NONE.fill(pal.mantle).stroke(Stroke::new(1.0, pal.surface1)).corner_radius(CornerRadius::same(14)).inner_margin(Margin::same(12)).show(ui, |ui| {
                ui.spacing_mut().slider_width = 180.0;
                let p = &mut app.prefs;
                match p.tool {
                    Tool::Pen => {
                        ui.horizontal(|ui| {
                            for k in 0..3 {
                                let (rect, r) = ui.allocate_exact_size(vec2(40.0, 36.0), Sense::click());
                                if p.pen_slot == k {
                                    ui.painter().rect_filled(rect, CornerRadius::same(8), pal.surface1);
                                }
                                ui.painter().circle_filled(rect.center(), (p.pen_sizes[k] * 0.9).clamp(1.2, 12.0), pal.text);
                                if r.clicked() {
                                    p.pen_slot = k;
                                    save = true;
                                }
                            }
                        });
                        let s = p.pen_slot.min(2);
                        save |= ui.add(egui::Slider::new(&mut p.pen_sizes[s], 0.5..=16.0).logarithmic(true).max_decimals(1).text("Thickness")).changed();
                        if ui.checkbox(&mut p.pressure, "Thicker when you press harder").changed() {
                            save = true;
                        }
                    }
                    Tool::Marker => save |= ui.add(egui::Slider::new(&mut p.marker_size, 6.0..=48.0).max_decimals(0).text("Width")).changed(),
                    Tool::Eraser => save |= ui.add(egui::Slider::new(&mut p.eraser_size, 4.0..=80.0).max_decimals(0).text("Size")).changed(),
                    Tool::Text => save |= ui.add(egui::Slider::new(&mut p.text_size, 10.0..=72.0).max_decimals(0).text("Text size")).changed(),
                    Tool::Lasso => {
                        ui.label("Draw around strokes and text, then drag them,\nor use Duplicate, Copy and Delete above them.");
                    }
                }
            });
        });
        let outside = ctx.input(|i| i.pointer.any_pressed() && i.pointer.interact_pos().is_some_and(|p| !pop.response.rect.contains(p) && !bar.response.rect.contains(p)));
        if outside {
            settings = false;
        }
    }
    ctx.data_mut(|d| d.insert_temp(settings_id, settings));
    if save {
        app.prefs_changed();
    }
}

// ---------- Sidebar: folders, then the notes in one ----------

fn large_title(ui: &mut Ui, text: &str, pal: &Palette) {
    ui.horizontal(|ui| {
        ui.add_space(16.0);
        ui.label(RichText::new(text).font(bold(26.0)).color(pal.text));
    });
}

fn search_field(app: &mut App, ui: &mut Ui, pal: &Palette) {
    ui.horizontal(|ui| {
        ui.add_space(12.0);
        let r = egui::Frame::NONE.fill(pal.surface0).corner_radius(CornerRadius::same(10)).inner_margin(Margin::symmetric(8, 2)).show(ui, |ui| {
            ui.label(RichText::new("\u{f002}").color(pal.overlay1));
            ui.add(egui::TextEdit::singleline(&mut app.search).id_salt("note-search").hint_text("Search").frame(egui::Frame::NONE).desired_width(ui.available_width() - 14.0))
        });
        let r = r.inner;
        if std::mem::take(&mut app.focus_search) {
            r.request_focus();
        }
        if r.has_focus() && ui.input(|i| i.key_pressed(Key::Escape)) {
            app.search.clear();
        }
    });
}

/// A rounded group of rows, inset from the sidebar's edges.
fn group(ui: &mut Ui, pal: &Palette, add: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.add_space(12.0);
        egui::Frame::NONE.fill(pal.surface0).corner_radius(CornerRadius::same(10)).show(ui, |ui| {
            ui.set_width(ui.available_width() - 12.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                add(ui);
            });
        });
    });
}

fn folder_row(ui: &mut Ui, icon: &str, name: &str, count: usize, last: bool, pal: &Palette) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
    let p = ui.painter_at(rect);
    if resp.hovered() {
        p.rect_filled(rect, CornerRadius::same(10), pal.surface1);
    }
    let y = rect.center().y;
    p.text(pos2(rect.left() + 14.0, y), Align2::LEFT_CENTER, icon, prop(17.0), pal.mauve);
    p.text(pos2(rect.right() - 12.0, y), Align2::RIGHT_CENTER, "\u{f054}", prop(10.0), pal.overlay0);
    p.text(pos2(rect.right() - 28.0, y), Align2::RIGHT_CENTER, count.to_string(), prop(14.0), pal.overlay1);
    p.text(pos2(rect.left() + 44.0, y), Align2::LEFT_CENTER, name, prop(15.0), pal.text);
    if !last {
        p.line_segment([pos2(rect.left() + 44.0, rect.bottom()), pos2(rect.right(), rect.bottom())], Stroke::new(1.0, pal.surface1));
    }
    resp
}

fn in_folder(app: &App, f: &Folder) -> Vec<usize> {
    let mut v: Vec<usize> = (0..app.lib.notes.len())
        .filter(|&i| {
            let n = &app.lib.notes[i];
            match f {
                Folder::All => true,
                Folder::Favorites => n.favorite,
                Folder::Notebook(nb) => n.notebook == *nb,
            }
        })
        .collect();
    v.sort_by(|&a, &b| app.lib.notes[b].modified.cmp(&app.lib.notes[a].modified));
    v
}

/// The notes as picture tiles: each note's name on top of a small picture of
/// its writing, the date below; two to a row when the sidebar is wide enough.
fn note_tiles(app: &App, ui: &mut Ui, list: &[usize], pal: &Palette, out: &mut Vec<Intent>) {
    let (pad, gap) = (12.0, 10.0);
    let avail = ui.available_width() - 2.0 * pad;
    let cols = if avail >= 250.0 { 2 } else { 1 };
    let w = (avail - gap * (cols - 1) as f32) / cols as f32;
    let h = (w * 1.25).min(260.0);
    let sheet = crate::canvas::Sheet::of(pal);
    for row in list.chunks(cols) {
        let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), h + 22.0 + gap), Sense::hover());
        for (k, &i) in row.iter().enumerate() {
            let n = &app.lib.notes[i];
            let tile = Rect::from_min_size(pos2(line.left() + pad + k as f32 * (w + gap), line.top()), vec2(w, h));
            let resp = ui.interact(tile, ui.scope_id().with(("tile", &n.id)), Sense::click());
            if !ui.is_rect_visible(tile.expand(4.0)) {
                continue;
            }
            let sel = n.id == app.cur;
            let p = ui.painter();
            p.rect_filled(tile, CornerRadius::same(12), sheet.bg);
            // The name on top of the picture.
            let band = Rect::from_min_size(tile.min, vec2(w, 30.0));
            let shot = Rect::from_min_max(pos2(tile.left() + 6.0, band.bottom()), tile.max - vec2(6.0, 6.0));
            if !crate::canvas::paint_thumbnail(p, &n.pages[0], sheet, shot, &mut app.pdf.borrow_mut()) {
                p.text(shot.center(), Align2::CENTER_CENTER, "No writing yet", prop(11.0), pal.overlay0);
            }
            p.rect_filled(band, CornerRadius { nw: 12, ne: 12, sw: 0, se: 0 }, pal.surface0.gamma_multiply(0.92));
            let title = if n.favorite { format!("\u{f08d} {}", n.title) } else { n.title.clone() };
            ui.painter_at(Rect::from_min_max(pos2(band.left() + 10.0, band.top()), pos2(band.right() - 36.0, band.bottom()))).text(pos2(band.left() + 10.0, band.center().y), Align2::LEFT_CENTER, title, medium(13.0), pal.text);
            // A bin, big enough for a finger; it asks first.
            let bin = Rect::from_min_max(pos2(band.right() - 34.0, band.top()), band.max);
            let trash = ui.interact(bin, ui.scope_id().with(("bin", &n.id)), Sense::click());
            let p = ui.painter();
            p.text(bin.center(), Align2::CENTER_CENTER, "\u{f1f8}", prop(14.0), if trash.hovered() { pal.red } else { pal.subtext0 });
            if trash.on_hover_text("Delete this note").clicked() {
                out.push(Intent::DeleteNote(n.id.clone()));
            }
            let edge = if sel { Stroke::new(2.5, pal.mauve) } else if resp.hovered() { Stroke::new(1.5, pal.overlay0) } else { Stroke::new(1.0, pal.surface1) };
            p.rect_stroke(tile, CornerRadius::same(12), edge, egui::StrokeKind::Inside);
            let unsaved = if n.dirty { "  ·  not saved" } else { "" };
            p.text(pos2(tile.center().x, tile.bottom() + 11.0), Align2::CENTER_CENTER, format!("{}{unsaved}", when(n.modified)), prop(11.5), if sel { pal.mauve } else { pal.overlay1 });
            let id = n.id.clone();
            let resp = resp.on_hover_text(format!("{} · {}", n.title, n.notebook));
            if resp.clicked() {
                out.push(Intent::Open(id.clone()));
            }
            resp.context_menu(|ui| note_menu(app, ui, &id, pal, out));
        }
    }
}

fn sidebar(app: &mut App, ui: &mut Ui, pal: &Palette, out: &mut Vec<Intent>) {
    // A folder that was renamed or deleted falls back to the folder list.
    if let Some(Folder::Notebook(nb)) = &app.folder {
        if !app.lib.notebooks.contains(nb) {
            app.folder = None;
        }
    }
    let folder = app.folder.clone();
    ui.add_space(8.0);
    // Top row: back to the folders, or a new folder.
    ui.horizontal(|ui| {
        ui.set_height(32.0);
        ui.add_space(8.0);
        if folder.is_some() {
            if ui.add(egui::Button::new(RichText::new("\u{f053}  Folders").size(15.0).color(pal.mauve)).frame(false)).clicked() {
                out.push(Intent::ShowFolder(None));
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(6.0);
            if folder.is_none() && bar_icon(ui, "\u{f07b}", true, false, pal, "New folder (Ctrl+Shift+N)").clicked() {
                out.push(Intent::NewNotebook);
            }
        });
    });
    let title = match &folder {
        None => "Folders".to_string(),
        Some(Folder::All) => "All Notes".into(),
        Some(Folder::Favorites) => "Pinned".into(),
        Some(Folder::Notebook(nb)) => nb.clone(),
    };
    large_title(ui, &title, pal);
    ui.add_space(6.0);
    search_field(app, ui, pal);
    ui.add_space(10.0);
    let q = app.search.trim().to_lowercase();
    let list_h = ui.available_height() - 40.0;
    egui::ScrollArea::vertical().auto_shrink([false; 2]).max_height(list_h.max(60.0)).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        if !q.is_empty() {
            let hits: Vec<usize> = in_folder(app, &Folder::All)
                .into_iter()
                .filter(|&i| {
                    let n = &app.lib.notes[i];
                    n.title.to_lowercase().contains(&q) || n.notebook.to_lowercase().contains(&q) || n.typed().to_lowercase().contains(&q)
                })
                .collect();
            note_tiles(app, ui, &hits, pal, out);
            if hits.is_empty() {
                ui.add_space(20.0);
                ui.vertical_centered(|ui| ui.label(RichText::new("No Results").font(medium(15.0)).color(pal.overlay1)));
            }
            return;
        }
        match &folder {
            None => {
                let favs = in_folder(app, &Folder::Favorites).len();
                let nbs = app.lib.notebooks.clone();
                group(ui, pal, |ui| {
                    if folder_row(ui, "\u{f0f6}", "All Notes", app.lib.notes.len(), false, pal).clicked() {
                        out.push(Intent::ShowFolder(Some(Folder::All)));
                    }
                    if folder_row(ui, "\u{f08d}", "Pinned", favs, nbs.is_empty(), pal).clicked() {
                        out.push(Intent::ShowFolder(Some(Folder::Favorites)));
                    }
                    for (k, nb) in nbs.iter().enumerate() {
                        let n = app.lib.notes.iter().filter(|x| x.notebook == *nb).count();
                        let r = folder_row(ui, "\u{f07b}", nb, n, k + 1 == nbs.len(), pal);
                        if r.clicked() {
                            out.push(Intent::ShowFolder(Some(Folder::Notebook(nb.clone()))));
                        }
                        r.context_menu(|ui| {
                            if ui.button("\u{f067}  New note here").clicked() {
                                out.push(Intent::NewNote(Some(nb.clone())));
                            }
                            if ui.button("\u{f040}  Rename folder…").clicked() {
                                out.push(Intent::Rename(RenameWhat::Notebook(nb.clone())));
                            }
                            if ui.button(RichText::new("\u{f1f8}  Delete folder…").color(pal.red)).clicked() {
                                out.push(Intent::DeleteNotebook(nb.clone()));
                            }
                        });
                    }
                });
            }
            Some(f) => {
                let notes = in_folder(app, f);
                let (pinned, rest): (Vec<usize>, Vec<usize>) = notes.iter().partition(|&&i| app.lib.notes[i].favorite && *f != Folder::Favorites);
                for (label, list) in [("Pinned", &pinned), ("Notes", &rest)] {
                    if list.is_empty() {
                        continue;
                    }
                    // Headings only when the folder has pinned notes to set apart.
                    if !pinned.is_empty() {
                        ui.horizontal(|ui| {
                            ui.add_space(22.0);
                            ui.label(RichText::new(label).font(bold(15.0)).color(pal.text));
                        });
                        ui.add_space(4.0);
                    }
                    note_tiles(app, ui, list, pal, out);
                    ui.add_space(8.0);
                }
                if notes.is_empty() {
                    ui.add_space(30.0);
                    ui.vertical_centered(|ui| ui.label(RichText::new("No Notes").font(medium(15.0)).color(pal.overlay1)));
                }
            }
        }
    });
    // Bottom row: how many notes, and a new one.
    ui.with_layout(Layout::bottom_up(Align::Center), |ui| {
        ui.add_space(4.0);
        let full = ui.max_rect();
        let row = Rect::from_min_max(pos2(full.left(), full.bottom() - 36.0), full.max);
        ui.scope_builder(UiBuilder::new().max_rect(row).layout(Layout::right_to_left(Align::Center)), |ui| {
            ui.add_space(6.0);
            let nb = match &folder {
                Some(Folder::Notebook(nb)) => Some(nb.clone()),
                _ => None,
            };
            if bar_icon(ui, "\u{f044}", true, false, pal, "New note").clicked() {
                out.push(Intent::NewNote(nb));
            }
        });
        let n = match &folder {
            None => format!("{} Folders", app.lib.notebooks.len()),
            Some(f) => {
                let k = in_folder(app, f).len();
                format!("{k} Note{}", if k == 1 { "" } else { "s" })
            }
        };
        ui.painter().text(row.center(), Align2::CENTER_CENTER, n, prop(12.0), pal.overlay1);
    });
}

// ---------- Overlays ----------

/// Quitting with unsaved work: Save, Don't Save or Cancel.
fn quit_ask(app: &mut App, ctx: &egui::Context, pal: &Palette, out: &mut Vec<Intent>) {
    if !app.quit_ask {
        return;
    }
    let names = app.unsaved();
    let mut choice: Option<Option<Intent>> = None;
    let resp = egui::Modal::new(Id::unique("quit-ask")).show(ctx, |ui| {
        ui.set_width(440.0);
        ui.heading("Save your changes before quitting?");
        ui.add_space(6.0);
        let list = names.iter().take(6).map(|n| format!("• {n}")).collect::<Vec<_>>().join("\n");
        let more = if names.len() > 6 { format!("\n…and {} more", names.len() - 6) } else { String::new() };
        ui.label(RichText::new(format!("{list}{more}")).color(pal.subtext0));
        ui.add_space(4.0);
        ui.label(RichText::new("If you don't save, these changes are lost.").size(12.5).color(pal.overlay1));
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if ui.add(primary("Save", pal).min_size(vec2(90.0, 30.0))).clicked() || ui.input(|i| i.key_pressed(Key::Enter)) {
                choice = Some(Some(Intent::QuitSave));
            }
            if ui.add(egui::Button::new(RichText::new("Don't Save").color(Color32::WHITE)).fill(pal.red).min_size(vec2(90.0, 30.0))).clicked() {
                choice = Some(Some(Intent::QuitDiscard));
            }
            if ui.add(egui::Button::new("Cancel").min_size(vec2(80.0, 30.0))).clicked() {
                choice = Some(None);
            }
        });
    });
    if resp.should_close() && choice.is_none() {
        choice = Some(None);
    }
    if let Some(c) = choice {
        app.quit_ask = false;
        out.extend(c);
    }
}

fn confirm(app: &mut App, ctx: &egui::Context, pal: &Palette, out: &mut Vec<Intent>) {
    let Some(c) = &app.confirm else { return };
    let mut result: Option<bool> = None;
    let resp = egui::Modal::new(Id::unique("confirm")).show(ctx, |ui| {
        ui.set_width(440.0);
        ui.heading(c.title.as_str());
        ui.add_space(6.0);
        ui.label(RichText::new(c.body.as_str()).color(pal.subtext0));
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            let ok = egui::Button::new(RichText::new(c.ok.as_str()).color(Color32::WHITE)).fill(pal.red);
            if ui.add(ok).clicked() || ui.input(|i| i.key_pressed(Key::Enter)) {
                result = Some(true);
            }
            if ui.button("Cancel").clicked() {
                result = Some(false);
            }
        });
    });
    if resp.should_close() && result.is_none() {
        result = Some(false);
    }
    if let Some(ok) = result {
        let c = app.confirm.take().unwrap();
        if ok {
            out.push(c.then);
        }
    }
}

fn rename(app: &mut App, ctx: &egui::Context, pal: &Palette, out: &mut Vec<Intent>) {
    let Some((what, text)) = &mut app.rename else { return };
    let title = match what {
        RenameWhat::Note(_) => "Rename note",
        RenameWhat::Notebook(_) => "Rename folder",
        RenameWhat::NewNotebook => "New folder",
    };
    let mut result: Option<bool> = None;
    let resp = egui::Modal::new(Id::unique("rename")).show(ctx, |ui| {
        ui.set_width(420.0);
        ui.heading(title);
        ui.add_space(8.0);
        let r = ui.add(egui::TextEdit::singleline(text).hint_text("Name").desired_width(f32::INFINITY));
        r.request_focus();
        if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            result = Some(true);
        }
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui.add_enabled(!text.trim().is_empty(), primary(if matches!(what, RenameWhat::NewNotebook) { "Create" } else { "Rename" }, pal)).clicked() {
                result = Some(true);
            }
            if ui.button("Cancel").clicked() {
                result = Some(false);
            }
        });
    });
    if resp.should_close() && result.is_none() {
        result = Some(false);
    }
    if let Some(ok) = result {
        let (w, t) = app.rename.take().unwrap();
        if ok {
            out.push(Intent::RenameNow(w, t));
        }
    }
}

/// A protected PDF's password; only used to open it, never kept.
fn pdf_password(app: &mut App, ctx: &egui::Context, pal: &Palette, out: &mut Vec<Intent>) {
    let Some((path, text, wrong)) = &mut app.pdf_ask else { return };
    let mut result: Option<bool> = None;
    let resp = egui::Modal::new(Id::unique("pdf-password")).show(ctx, |ui| {
        ui.set_width(420.0);
        ui.heading("This PDF has a password");
        ui.add_space(6.0);
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        ui.label(RichText::new(format!("Type the password of {name}. Oxinotes doesn't keep it, but the note made from the PDF, and its export, are not protected.")).color(pal.subtext0));
        if *wrong {
            ui.label(RichText::new("That password didn't work.").color(pal.red));
        }
        ui.add_space(8.0);
        let r = ui.add(egui::TextEdit::singleline(text).password(true).hint_text("Password").desired_width(f32::INFINITY));
        r.request_focus();
        if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) && !text.is_empty() {
            result = Some(true);
        }
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui.add_enabled(!text.is_empty(), primary("Open", pal)).clicked() {
                result = Some(true);
            }
            if ui.button("Cancel").clicked() {
                result = Some(false);
            }
        });
    });
    if resp.should_close() && result.is_none() {
        result = Some(false);
    }
    if let Some(ok) = result {
        let (path, text, _) = app.pdf_ask.take().unwrap();
        if ok {
            out.push(Intent::PdfPassword(path, text));
        }
    }
}

fn palette(app: &mut App, ctx: &egui::Context, pal: &Palette, out: &mut Vec<Intent>) {
    if !app.palette_open {
        return;
    }
    let cmds = app.commands();
    let words: Vec<String> = app.palette_query.to_lowercase().split_whitespace().map(String::from).collect();
    let hits: Vec<&(String, Intent)> = cmds.iter().filter(|(l, _)| words.iter().all(|w| l.to_lowercase().contains(w))).collect();
    let (up, down, enter) = ctx.input(|i| (i.key_pressed(Key::ArrowUp), i.key_pressed(Key::ArrowDown), i.key_pressed(Key::Enter)));
    if down {
        app.palette_sel += 1;
    }
    if up {
        app.palette_sel = app.palette_sel.saturating_sub(1);
    }
    app.palette_sel = app.palette_sel.min(hits.len().saturating_sub(1));
    let mut chosen: Option<Intent> = None;
    let resp = egui::Modal::new(Id::unique("palette")).show(ctx, |ui| {
        ui.set_width(560.0);
        let r = ui.add(egui::TextEdit::singleline(&mut app.palette_query).hint_text("Type a command or a note's name…").desired_width(f32::INFINITY));
        r.request_focus();
        if r.changed() {
            app.palette_sel = 0;
        }
        ui.add_space(4.0);
        egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
            for (k, (label, intent)) in hits.iter().enumerate() {
                let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::click());
                let p = ui.painter_at(rect);
                if k == app.palette_sel {
                    p.rect_filled(rect, CornerRadius::same(3), pal.mauve.gamma_multiply(0.22));
                } else if resp.hovered() {
                    p.rect_filled(rect, CornerRadius::same(3), pal.surface0.gamma_multiply(0.8));
                }
                p.text(rect.left_center() + vec2(10.0, 0.0), Align2::LEFT_CENTER, label, prop(13.5), pal.text);
                if k == app.palette_sel && (down || up) {
                    ui.scroll_to_rect(rect, None);
                }
                if resp.clicked() || (enter && k == app.palette_sel) {
                    chosen = Some(intent.clone());
                }
            }
            if hits.is_empty() {
                ui.label(RichText::new("Nothing matches.").color(pal.overlay1));
            }
        });
    });
    if let Some(i) = chosen {
        app.palette_open = false;
        out.push(i);
    } else if resp.should_close() {
        app.palette_open = false;
    }
}

fn toast(app: &mut App, ctx: &egui::Context, pal: &Palette) {
    let Some((text, ok, at)) = &app.toast else { return };
    if at.elapsed().as_secs_f32() > 6.0 {
        app.toast = None;
        return;
    }
    ctx.request_repaint_after(std::time::Duration::from_millis(250));
    egui::Area::new(Id::unique("toast")).anchor(Align2::RIGHT_TOP, vec2(-16.0, 56.0)).order(egui::Order::Foreground).show(ctx, |ui| {
        egui::Frame::NONE
            .fill(pal.mantle)
            .stroke(Stroke::new(1.5, if *ok { pal.green } else { pal.red }))
            .corner_radius(CornerRadius::same(12))
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_max_width(420.0);
                ui.label(RichText::new(format!("{}  {text}", if *ok { "\u{f00c}" } else { "\u{f00d}" })).color(pal.text));
            });
    });
}
