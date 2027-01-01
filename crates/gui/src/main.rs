#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::process::ExitCode;

use egui::ViewportBuilder;
use modnet_core::{Profiles, Result};
use modnet_gui::{
    App, Services, Settings, data_dir, lang, launch_from_args, links, protocol, theme,
};

struct Window(App);

impl eframe::App for Window {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.0.background(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.0.show(ui);
    }
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();
    // Uruchamia to instalator, więc błąd nie może otworzyć okna, na którym by stanął.
    if let Some(result) = protocol::run_from_args(&arguments) {
        return if result.is_ok() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    let links = links::from_args(&arguments);
    if !links.is_empty() && data_dir().is_some_and(|dir| links::forward(&dir, &links)) {
        return ExitCode::SUCCESS;
    }
    let settings = Settings::load();
    lang::set(settings.language);
    let profiles = match Profiles::builtin() {
        Ok(profiles) => profiles,
        Err(error) => return fail(&error.to_string()),
    };
    if let Some(launched) = launch_from_args(&profiles, &arguments) {
        return match launched {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => fail(&error),
        };
    }
    protocol::repair();
    let app = load_app(profiles, settings, &links);
    let result = app.map_err(|e| e.to_string()).and_then(|app| {
        eframe::run_native(
            "NotVanilla",
            options(),
            Box::new(|cc| {
                theme::apply(&cc.egui_ctx);
                Ok(Box::new(Window(app)))
            }),
        )
        .map_err(|e| e.to_string())
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => fail(&error),
    }
}

fn fail(error: &str) -> ExitCode {
    let error = lang::tr(error);
    eprintln!("{}", lang::tr(&format!("Błąd: {error}")));
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title("NotVanilla")
        .set_description(error)
        .show();
    ExitCode::FAILURE
}

fn load_app(profiles: Profiles, settings: Settings, links: &[String]) -> Result<App> {
    let mut app = App::new(profiles, settings, Services::online());
    for link in links {
        app.open_link(link);
    }
    Ok(app)
}

fn options() -> eframe::NativeOptions {
    let mut viewport = ViewportBuilder::default()
        .with_title("NotVanilla")
        .with_app_id("notvanilla")
        .with_inner_size([1180.0, 780.0])
        .with_min_inner_size([820.0, 560.0])
        .with_drag_and_drop(true);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../assets/notvanilla.png"))
    {
        viewport = viewport.with_icon(icon);
    }
    #[allow(unused_mut)]
    let mut options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    // winit nie obsługuje upuszczania plików w Waylandzie, więc gdy się da,
    // okno działa przez XWayland. MODNET_WAYLAND=1 wymusza czysty Wayland.
    #[cfg(target_os = "linux")]
    if std::env::var_os("DISPLAY").is_some_and(|d| !d.is_empty())
        && std::env::var_os("MODNET_WAYLAND").is_none()
    {
        use winit::platform::x11::EventLoopBuilderExtX11;
        options.event_loop_builder = Some(Box::new(|builder| {
            builder.with_x11();
        }));
    }
    options
}
