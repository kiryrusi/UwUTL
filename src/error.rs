#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("Windows API error: {0}")]
    Windows(#[from] windows::core::Error),
    #[error("Could not register the UwU window class")]
    RegisterClass,
    #[error("Could not initialize the Gemini translation client")]
    GeminiClient,
    #[error("Could not start a UwU background worker")]
    WorkerThread,
    #[error("Could not load or save UwU settings: {0}")]
    Settings(#[from] crate::settings::SettingsError),
    #[error("Could not open the Settings window: {0}")]
    SettingsDialog(#[from] crate::settings_dialog::SettingsDialogError),
    #[error("Could not update Windows startup settings: {0}")]
    Startup(#[from] crate::startup::StartupError),
    #[error("The Settings owner window handle is invalid")]
    InvalidSettingsOwner,
}
