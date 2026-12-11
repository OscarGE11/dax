#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![deny(unsafe_code)]

use std::backtrace::Backtrace;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use eframe::egui;

fn crash_log_path() -> PathBuf {
    dax::config::config_file_path()
        .parent()
        .map(|dir| dir.join("crash.log"))
        .unwrap_or_else(|| PathBuf::from("dax-crash.log"))
}

const MAX_CRASH_LOG_BYTES: u64 = 512 * 1024;

fn append_crash_log(kind: &str, details: &str) {
    let path = crash_log_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let truncate = fs::metadata(&path).is_ok_and(|m| m.len() > MAX_CRASH_LOG_BYTES);
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut opts = OpenOptions::new();
    opts.create(true);
    if truncate {
        opts.write(true).truncate(true);
    } else {
        opts.append(true);
    }
    if let Ok(mut file) = opts.open(&path) {
        let _ = writeln!(
            file,
            "=== daX {kind} (unix={ts}, v{}) ===",
            env!("CARGO_PKG_VERSION")
        );
        let _ = writeln!(file, "{details}\n");
    }
}

fn install_panic_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let bt = Backtrace::force_capture();
        append_crash_log("PANIC", &format!("{info}\nBacktrace:\n{bt}"));
        default_hook(info);
    }));
}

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
    install_panic_hook();

    let launch = dax::ipc::parse_launch_args(std::env::args_os());

    // Resolve CLI file and folder paths to absolute paths before single-instance forwarding
    let resolved_paths: Vec<PathBuf> = launch
        .files
        .into_iter()
        .map(|p| dax::markdown::resolve_safe_local_path(&p).unwrap_or(p))
        .collect();

    // If launching with file(s) or folder(s) and another daX window is already alive,
    // forward them as new tab(s) in the existing window and exit cleanly.
    if !resolved_paths.is_empty()
        && !launch.new_window
        && dax::ipc::try_forward_to_running_instance(&resolved_paths)
    {
        return Ok(());
    }

    // On macOS, register our `application:openURLs:` delegate hook and Finder Services provider
    // before starting the event loop so Finder double-click, "Open in daX", and `open -a daX`
    // deliver Markdown files and folders cleanly.
    dax::macos_open::install_open_files_hook();

    // Avoid transparent OpenGL layered surfaces on Windows (AMD/DWM OpenGL drivers can
    // corrupt framebuffers) and honor `DAX_OPAQUE` on Unix/Linux for non-composited X11 WMs.
    let use_transparent_surface = dax::ui::use_transparent_window_surface();

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("daX")
        .with_app_id("com.oscarge11.dax")
        .with_decorations(false)
        .with_transparent(use_transparent_surface)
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

    let result = eframe::run_native(
        "daX",
        options,
        Box::new(move |cc| Ok(Box::new(dax::ui::DaxApp::new(cc, resolved_paths)))),
    );
    if let Err(ref err) = result {
        append_crash_log("EFRAME_ERROR", &format!("{err}"));
    }
    result
}
