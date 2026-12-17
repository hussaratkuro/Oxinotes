//! Oxinotes: handwritten notes on blank, lined, squared or dotted pages, with
//! stylus pressure, an eraser end and palm rejection, that follows the HyDE
//! wallbash theme like the other Oxi apps.

mod app;
mod canvas;
mod doc;
mod pdf;
mod pen;
mod sysfont;
mod tablet;
mod theme;
mod touch;
mod views;

use std::path::PathBuf;

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

fn xdg(var: &str, fallback: &str) -> PathBuf {
    std::env::var_os(var).filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home().join(fallback)).join("oxinotes")
}

/// A file in the app's config folder.
pub fn config_file(name: &str) -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config").join(name)
}

/// Where notes are kept (`OXINOTES_DATA` points elsewhere).
pub fn data_dir() -> PathBuf {
    std::env::var_os("OXINOTES_DATA").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| xdg("XDG_DATA_HOME", ".local/share"))
}

const USAGE: &str = "usage:\n  oxinotes                           open your notes\n  oxinotes <file.pdf>                open a PDF to write on\n  oxinotes --screenshot <file.png>   draw a demo notebook, save it as PNG, exit";

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return Ok(());
    }
    let shot = args.iter().position(|a| a == "--screenshot").and_then(|k| args.get(k + 1)).map(PathBuf::from);
    let open_pdf = args.iter().find(|a| a.to_lowercase().ends_with(".pdf")).map(PathBuf::from);
    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_title("Oxinotes")
        .with_app_id(env!("CARGO_PKG_NAME"))
        .with_inner_size([1280.0, 820.0])
        .with_min_inner_size([560.0, 480.0])
        .with_icon(std::sync::Arc::new(eframe::icon_data::from_png_bytes(include_bytes!("../oxinotes.png")).unwrap_or_default()));
    if shot.is_some() {
        // Screenshots don't take focus from other windows.
        viewport = viewport.with_active(false);
        #[cfg(windows)]
        {
            viewport = viewport.with_window_level(eframe::egui::WindowLevel::AlwaysOnBottom);
        }
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native(env!("CARGO_PKG_NAME"), options, Box::new(move |cc| Ok(Box::new(app::App::new(cc, shot, open_pdf)))))
}
