#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![deny(unsafe_code)]

use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui;

fn load_app_icon() -> Option<Arc<egui::IconData>> {
    let bytes = include_bytes!("../assets/app_icon.png");
    let img = image::load_from_memory(bytes).ok()?.into_rgba8();
    let (width, height) = img.dimensions();
    Some(Arc::new(egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    }))
}

fn main() -> eframe::Result<()> {
    let launch = dax::ipc::parse_launch_args(std::env::args_os());

    // Resolve CLI file paths to absolute paths before single-instance forwarding
    let resolved_files: Vec<PathBuf> = launch
        .files
        .into_iter()
        .map(|p| dax::markdown::resolve_safe_local_path(&p).unwrap_or(p))
        .collect();

    // If launching with Markdown file(s) and another daX window is already alive,
    // forward them as new tab(s) in the existing window and exit cleanly.
    if !resolved_files.is_empty()
        && !launch.new_window
        && dax::ipc::try_forward_to_running_instance(&resolved_files)
    {
        return Ok(());
    }

    // On macOS, register our `application:openURLs:` delegate hook before starting the
    // event loop so Finder double-click / "Open With -> daX" delivers `.md` files cleanly.
    dax::macos_open::install_open_files_hook();

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("daX")
        .with_decorations(false)
        .with_transparent(true)
        .with_drag_and_drop(true)
        .with_inner_size([1120.0, 680.0])
        .with_min_inner_size([520.0, 320.0]);

    if let Some(icon) = load_app_icon() {
        viewport = viewport.with_icon(icon);
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "daX",
        options,
        Box::new(move |cc| Ok(Box::new(dax::ui::DaxApp::new(cc, resolved_files)))),
    )
}
