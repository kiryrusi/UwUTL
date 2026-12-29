use std::sync::{Arc, Mutex};

use thiserror::Error;

pub use eframe::egui;

use crate::credentials;

#[derive(Debug, Error)]
pub enum DialogError {
    #[error("Modern dialog failed: {0}")]
    Window(String),
    #[error("Modern dialog result could not be read")]
    ResultPoisoned,
    #[error("Could not check or save the Gemini API key: {0}")]
    Credentials(#[from] credentials::CredentialError),
}

pub fn run_dialog_on_current_thread<T, A>(
    title: &'static str,
    size: [f32; 2],
    app: A,
    result: Arc<Mutex<Option<T>>>,
) -> Result<Option<T>, DialogError>
where
    T: 'static,
    A: eframe::App + 'static,
{
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(title)
            .with_inner_size(size)
            .with_min_inner_size(size)
            .with_transparent(true),
        renderer: eframe::Renderer::Wgpu,
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        title,
        options,
        Box::new(move |creation| {
            configure_theme(&creation.egui_ctx);
            Ok(Box::new(app))
        }),
    )
    .map_err(|error| DialogError::Window(error.to_string()))?;
    result
        .lock()
        .map(|mut value| value.take())
        .map_err(|_| DialogError::ResultPoisoned)
}

pub fn configure_theme(context: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.window_fill = egui::Color32::from_rgba_unmultiplied(15, 23, 39, 242);
    visuals.panel_fill = egui::Color32::from_rgba_unmultiplied(15, 23, 39, 236);
    visuals.extreme_bg_color = egui::Color32::from_rgb(17, 27, 42);
    visuals.override_text_color = Some(egui::Color32::from_rgb(233, 239, 248));
    visuals.selection.bg_fill = egui::Color32::from_rgb(35, 177, 166);
    visuals.widgets.noninteractive.bg_fill = egui::Color32::from_rgb(22, 32, 50);
    visuals.widgets.inactive.bg_fill = egui::Color32::from_rgb(28, 41, 61);
    visuals.widgets.inactive.bg_stroke =
        egui::Stroke::new(1.0, egui::Color32::from_rgb(56, 75, 96));
    visuals.widgets.inactive.fg_stroke.color = egui::Color32::from_rgb(202, 214, 230);
    visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(42, 64, 83);
    visuals.widgets.hovered.bg_stroke =
        egui::Stroke::new(1.0, egui::Color32::from_rgb(61, 143, 148));
    visuals.widgets.hovered.fg_stroke.color = egui::Color32::WHITE;
    visuals.widgets.active.bg_fill = egui::Color32::from_rgb(32, 151, 145);
    visuals.widgets.active.bg_stroke =
        egui::Stroke::new(1.0, egui::Color32::from_rgb(111, 231, 218));
    visuals.widgets.active.fg_stroke.color = egui::Color32::WHITE;
    context.set_visuals(visuals);

    let mut style = (*context.style_of(egui::Theme::Dark)).clone();
    style.spacing.item_spacing = egui::vec2(12.0, 12.0);
    style.spacing.button_padding = egui::vec2(12.0, 9.0);
    context.set_style_of(egui::Theme::Dark, Arc::new(style));
}
