use std::{
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
    time::Duration,
};

use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::WindowsAndMessaging::PostMessageW,
};
use zeroize::{Zeroize, Zeroizing};

use crate::{
    credentials, google_offline, hotkey,
    modern_ui::{self, DialogError, egui},
    offline,
    overlay::SETTINGS_UPDATED_MESSAGE,
    settings::{self, AppSettings, AppearanceTheme, OcrEngineMode, SettingsError, TranslationMode},
    startup,
    vocabulary::{self, SavedWord},
};

pub type SettingsDialogError = DialogError;

const MASKED_KEY: &str = "xxxxxxxxxxxxxxxx";
const ARGOS_DEFAULT_SOURCE_LANGUAGE: &str = "en-US";
const ARGOS_DEFAULT_TARGET_LANGUAGE: &str = "id";

#[derive(Clone, Copy)]
struct ArgosLanguage {
    code: &'static str,
    ocr_tag: &'static str,
    name: &'static str,
}

const ARGOS_LANGUAGES: &[ArgosLanguage] = &[
    ArgosLanguage {
        code: "sq",
        ocr_tag: "sq-AL",
        name: "Albanian",
    },
    ArgosLanguage {
        code: "ar",
        ocr_tag: "ar-SA",
        name: "Arabic",
    },
    ArgosLanguage {
        code: "az",
        ocr_tag: "az-Latn-AZ",
        name: "Azerbaijani",
    },
    ArgosLanguage {
        code: "eu",
        ocr_tag: "eu-ES",
        name: "Basque",
    },
    ArgosLanguage {
        code: "bn",
        ocr_tag: "bn-BD",
        name: "Bengali",
    },
    ArgosLanguage {
        code: "bg",
        ocr_tag: "bg-BG",
        name: "Bulgarian",
    },
    ArgosLanguage {
        code: "ca",
        ocr_tag: "ca-ES",
        name: "Catalan",
    },
    ArgosLanguage {
        code: "zh",
        ocr_tag: "zh-CN",
        name: "Chinese",
    },
    ArgosLanguage {
        code: "zt",
        ocr_tag: "zh-TW",
        name: "Chinese (traditional)",
    },
    ArgosLanguage {
        code: "cs",
        ocr_tag: "cs-CZ",
        name: "Czech",
    },
    ArgosLanguage {
        code: "da",
        ocr_tag: "da-DK",
        name: "Danish",
    },
    ArgosLanguage {
        code: "nl",
        ocr_tag: "nl-NL",
        name: "Dutch",
    },
    ArgosLanguage {
        code: "en",
        ocr_tag: "en-US",
        name: "English",
    },
    ArgosLanguage {
        code: "eo",
        ocr_tag: "eo",
        name: "Esperanto",
    },
    ArgosLanguage {
        code: "et",
        ocr_tag: "et-EE",
        name: "Estonian",
    },
    ArgosLanguage {
        code: "fa",
        ocr_tag: "fa-IR",
        name: "Persian",
    },
    ArgosLanguage {
        code: "fi",
        ocr_tag: "fi-FI",
        name: "Finnish",
    },
    ArgosLanguage {
        code: "fr",
        ocr_tag: "fr-FR",
        name: "French",
    },
    ArgosLanguage {
        code: "gl",
        ocr_tag: "gl-ES",
        name: "Galician",
    },
    ArgosLanguage {
        code: "de",
        ocr_tag: "de-DE",
        name: "German",
    },
    ArgosLanguage {
        code: "el",
        ocr_tag: "el-GR",
        name: "Greek",
    },
    ArgosLanguage {
        code: "he",
        ocr_tag: "he-IL",
        name: "Hebrew",
    },
    ArgosLanguage {
        code: "hi",
        ocr_tag: "hi-IN",
        name: "Hindi",
    },
    ArgosLanguage {
        code: "hu",
        ocr_tag: "hu-HU",
        name: "Hungarian",
    },
    ArgosLanguage {
        code: "id",
        ocr_tag: "id-ID",
        name: "Indonesian",
    },
    ArgosLanguage {
        code: "ga",
        ocr_tag: "ga-IE",
        name: "Irish",
    },
    ArgosLanguage {
        code: "it",
        ocr_tag: "it-IT",
        name: "Italian",
    },
    ArgosLanguage {
        code: "ja",
        ocr_tag: "ja-JP",
        name: "Japanese",
    },
    ArgosLanguage {
        code: "ko",
        ocr_tag: "ko-KR",
        name: "Korean",
    },
    ArgosLanguage {
        code: "ky",
        ocr_tag: "ky-KG",
        name: "Kyrgyz",
    },
    ArgosLanguage {
        code: "lv",
        ocr_tag: "lv-LV",
        name: "Latvian",
    },
    ArgosLanguage {
        code: "lt",
        ocr_tag: "lt-LT",
        name: "Lithuanian",
    },
    ArgosLanguage {
        code: "ms",
        ocr_tag: "ms-MY",
        name: "Malay",
    },
    ArgosLanguage {
        code: "nb",
        ocr_tag: "nb-NO",
        name: "Norwegian",
    },
    ArgosLanguage {
        code: "pl",
        ocr_tag: "pl-PL",
        name: "Polish",
    },
    ArgosLanguage {
        code: "pt",
        ocr_tag: "pt-PT",
        name: "Portuguese",
    },
    ArgosLanguage {
        code: "pb",
        ocr_tag: "pt-BR",
        name: "Portuguese (Brazil)",
    },
    ArgosLanguage {
        code: "ro",
        ocr_tag: "ro-RO",
        name: "Romanian",
    },
    ArgosLanguage {
        code: "ru",
        ocr_tag: "ru-RU",
        name: "Russian",
    },
    ArgosLanguage {
        code: "sk",
        ocr_tag: "sk-SK",
        name: "Slovak",
    },
    ArgosLanguage {
        code: "sl",
        ocr_tag: "sl-SI",
        name: "Slovenian",
    },
    ArgosLanguage {
        code: "es",
        ocr_tag: "es-ES",
        name: "Spanish",
    },
    ArgosLanguage {
        code: "sw",
        ocr_tag: "sw-KE",
        name: "Swahili",
    },
    ArgosLanguage {
        code: "sv",
        ocr_tag: "sv-SE",
        name: "Swedish",
    },
    ArgosLanguage {
        code: "tl",
        ocr_tag: "tl-PH",
        name: "Tagalog",
    },
    ArgosLanguage {
        code: "th",
        ocr_tag: "th-TH",
        name: "Thai",
    },
    ArgosLanguage {
        code: "tr",
        ocr_tag: "tr-TR",
        name: "Turkish",
    },
    ArgosLanguage {
        code: "uk",
        ocr_tag: "uk-UA",
        name: "Ukrainian",
    },
    ArgosLanguage {
        code: "ur",
        ocr_tag: "ur-PK",
        name: "Urdu",
    },
    ArgosLanguage {
        code: "vi",
        ocr_tag: "vi-VN",
        name: "Vietnamese",
    },
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsPage {
    Translation,
    Shortcuts,
    Appearance,
    ApiKey,
    Startup,
    SavedWords,
}

#[derive(Clone, Copy)]
enum SettingsIcon {
    Search,
    Translation,
    Shortcuts,
    Appearance,
    ApiKey,
    Startup,
    SavedWords,
}

const SETTINGS_PAGES: [SettingsPage; 6] = [
    SettingsPage::Translation,
    SettingsPage::Shortcuts,
    SettingsPage::Appearance,
    SettingsPage::ApiKey,
    SettingsPage::Startup,
    SettingsPage::SavedWords,
];

impl SettingsPage {
    fn icon(self) -> SettingsIcon {
        match self {
            Self::Translation => SettingsIcon::Translation,
            Self::Shortcuts => SettingsIcon::Shortcuts,
            Self::Appearance => SettingsIcon::Appearance,
            Self::ApiKey => SettingsIcon::ApiKey,
            Self::Startup => SettingsIcon::Startup,
            Self::SavedWords => SettingsIcon::SavedWords,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Translation => "Translation",
            Self::Shortcuts => "Shortcuts",
            Self::Appearance => "Appearance",
            Self::ApiKey => "API key",
            Self::Startup => "Startup",
            Self::SavedWords => "Saved words",
        }
    }

    fn matches_search(self, query: &str) -> bool {
        let search_terms = match self {
            Self::Translation => {
                "translation languages model argos gemini google translate offline packs source target"
            }
            Self::Shortcuts => "shortcuts keyboard hotkey lookup save hover",
            Self::Appearance => "appearance theme light dark bubble opacity delay text size",
            Self::ApiKey => "api key gemini credentials security",
            Self::Startup => "startup windows sign in login",
            Self::SavedWords => "saved words vocabulary library dictionary",
        };
        let searchable = format!("{} {search_terms}", self.title()).to_lowercase();
        query
            .to_lowercase()
            .split_whitespace()
            .all(|term| searchable.contains(term))
    }
}

#[derive(Clone, Copy)]
struct SettingsPalette {
    background: egui::Color32,
    sidebar: egui::Color32,
    surface: egui::Color32,
    border: egui::Color32,
    text: egui::Color32,
    secondary_text: egui::Color32,
    muted_text: egui::Color32,
    subtle_text: egui::Color32,
    selected: egui::Color32,
    accent: egui::Color32,
    accent_text: egui::Color32,
    accent_soft: egui::Color32,
    success: egui::Color32,
    error: egui::Color32,
    disabled_surface: egui::Color32,
    disabled_text: egui::Color32,
}

impl SettingsPalette {
    fn for_theme(theme: AppearanceTheme) -> Self {
        match theme {
            AppearanceTheme::Light => Self {
                background: egui::Color32::from_rgb(250, 250, 251),
                sidebar: egui::Color32::from_rgb(242, 242, 244),
                surface: egui::Color32::WHITE,
                border: egui::Color32::from_rgb(228, 230, 233),
                text: egui::Color32::from_rgb(38, 40, 45),
                secondary_text: egui::Color32::from_rgb(86, 90, 98),
                muted_text: egui::Color32::from_rgb(105, 110, 120),
                subtle_text: egui::Color32::from_rgb(125, 129, 137),
                selected: egui::Color32::from_rgb(203, 203, 205),
                accent: egui::Color32::from_rgb(0, 153, 142),
                accent_text: egui::Color32::WHITE,
                accent_soft: egui::Color32::from_rgb(239, 247, 246),
                success: egui::Color32::from_rgb(27, 128, 99),
                error: egui::Color32::from_rgb(184, 55, 55),
                disabled_surface: egui::Color32::from_rgb(225, 227, 231),
                disabled_text: egui::Color32::from_rgb(125, 129, 137),
            },
            AppearanceTheme::Dark => Self {
                background: egui::Color32::from_rgb(16, 20, 28),
                sidebar: egui::Color32::from_rgb(25, 31, 42),
                surface: egui::Color32::from_rgb(31, 38, 51),
                border: egui::Color32::from_rgb(52, 62, 78),
                text: egui::Color32::from_rgb(232, 236, 243),
                secondary_text: egui::Color32::from_rgb(176, 187, 203),
                muted_text: egui::Color32::from_rgb(154, 167, 185),
                subtle_text: egui::Color32::from_rgb(130, 144, 164),
                selected: egui::Color32::from_rgb(47, 59, 76),
                accent: egui::Color32::from_rgb(35, 177, 166),
                accent_text: egui::Color32::WHITE,
                accent_soft: egui::Color32::from_rgb(30, 53, 55),
                success: egui::Color32::from_rgb(112, 203, 159),
                error: egui::Color32::from_rgb(255, 139, 139),
                disabled_surface: egui::Color32::from_rgb(54, 61, 73),
                disabled_text: egui::Color32::from_rgb(129, 138, 153),
            },
        }
    }
}

pub enum SettingsDialogResult {
    Exit,
}

struct SettingsApp {
    settings: AppSettings,
    initial_settings: AppSettings,
    owner_hwnd: Option<usize>,
    page: SettingsPage,
    settings_search: String,
    result: Arc<Mutex<Option<SettingsDialogResult>>>,
    error: Option<String>,
    status: Option<String>,
    api_key: Zeroizing<String>,
    has_saved_api_key: bool,
    replacing_api_key: bool,
    api_key_status: Option<Result<String, String>>,
    model_install_receiver: Option<Receiver<Result<(), String>>>,
    model_install_status: Option<Result<String, String>>,
    saved_words: Option<Result<Vec<SavedWord>, String>>,
    saved_words_search: String,
}

impl SettingsApp {
    fn new(
        settings: &AppSettings,
        result: Arc<Mutex<Option<SettingsDialogResult>>>,
        owner_hwnd: Option<usize>,
    ) -> Result<Self, DialogError> {
        let has_saved_api_key = credentials::read_api_key()?.is_some();
        let mut current_settings = settings.clone();
        normalize_argos_languages(&mut current_settings);
        Ok(Self {
            initial_settings: current_settings.clone(),
            settings: current_settings,
            owner_hwnd,
            page: SettingsPage::Translation,
            settings_search: String::new(),
            result,
            error: None,
            status: None,
            api_key: Zeroizing::new(if has_saved_api_key { MASKED_KEY } else { "" }.to_owned()),
            has_saved_api_key,
            replacing_api_key: false,
            api_key_status: None,
            model_install_receiver: None,
            model_install_status: None,
            saved_words: None,
            saved_words_search: String::new(),
        })
    }
}

pub fn show_on_current_thread(
    settings: &AppSettings,
    owner_hwnd: Option<usize>,
) -> Result<Option<SettingsDialogResult>, SettingsDialogError> {
    let result: Arc<Mutex<Option<SettingsDialogResult>>> = Arc::new(Mutex::new(None));
    modern_ui::run_dialog_on_current_thread(
        "UwU Settings",
        [1000.0, 700.0],
        SettingsApp::new(settings, Arc::clone(&result), owner_hwnd)?,
        result,
    )
}

impl SettingsApp {
    fn start_model_install(&mut self, context: &egui::Context) {
        if self.model_install_receiver.is_some() {
            return;
        }

        let source_language = self.settings.source_language.clone();
        let target_language = self.settings.target_language.clone();
        let translation_mode = self.settings.translation_mode;
        let (sender, receiver) = mpsc::channel();
        self.model_install_receiver = Some(receiver);
        self.model_install_status = None;
        context.request_repaint_after(Duration::from_millis(300));

        let spawn = thread::Builder::new()
            .name(
                match translation_mode {
                    TranslationMode::Argos => "wordbubble-argos-install",
                    TranslationMode::GoogleOffline => "wordbubble-google-offline-install",
                    TranslationMode::Gemini => "wordbubble-model-install",
                }
                .to_owned(),
            )
            .spawn(move || {
                let result = match translation_mode {
                    TranslationMode::Argos => {
                        offline::install_models(&source_language, &target_language)
                            .map_err(|error| error.to_string())
                    }
                    TranslationMode::GoogleOffline => {
                        google_offline::install_models(&source_language, &target_language)
                            .map_err(|error| error.to_string())
                    }
                    TranslationMode::Gemini => {
                        Err("Model downloads are not available for Gemini.".to_owned())
                    }
                };
                let _ = sender.send(result);
            });
        if let Err(error) = spawn {
            self.model_install_receiver = None;
            self.model_install_status = Some(Err(format!(
                "Could not start Argos model installation: {error}"
            )));
        }
    }

    fn poll_model_install(&mut self, context: &egui::Context) {
        let Some(receiver) = &self.model_install_receiver else {
            return;
        };
        let result = receiver.try_recv();
        match result {
            Ok(Ok(())) => {
                self.model_install_status = Some(Ok(
                    "Language packs are ready. Save changes to use the selected languages."
                        .to_owned(),
                ));
                self.model_install_receiver = None;
            }
            Ok(Err(error)) => {
                self.model_install_status = Some(Err(error));
                self.model_install_receiver = None;
            }
            Err(TryRecvError::Disconnected) => {
                self.model_install_status = Some(Err(
                    "Language-pack download stopped unexpectedly.".to_owned(),
                ));
                self.model_install_receiver = None;
            }
            Err(TryRecvError::Empty) => {
                context.request_repaint_after(Duration::from_millis(300));
            }
        }
    }

    fn save(&mut self) {
        let candidate = match settings_from_ui(&self.settings) {
            Ok(settings) => settings,
            Err(error) => {
                self.error = Some(error.to_string());
                return;
            }
        };
        if let Err(error) = settings::save(&candidate) {
            self.error = Some(error.to_string());
            return;
        }

        let startup_error = startup::set_enabled(candidate.startup_on_login)
            .err()
            .map(|error| error.to_string());
        self.settings = candidate.clone();
        self.initial_settings = candidate;
        self.error = startup_error.map(|error| {
            format!("Settings were saved, but Windows startup could not be updated: {error}")
        });
        self.status = self
            .error
            .is_none()
            .then(|| "Settings applied; this window stays open.".to_owned());
        if let Err(error) = self.notify_settings_owner() {
            self.error = Some(error.to_string());
            self.status = None;
        }
    }

    fn cancel_changes(&mut self) {
        self.settings = self.initial_settings.clone();
        self.error = None;
        self.status = Some("Changes discarded; this window stays open.".to_owned());
    }

    fn notify_settings_owner(&self) -> Result<(), DialogError> {
        if let Some(owner) = self.owner_hwnd {
            unsafe {
                PostMessageW(
                    Some(HWND(owner as *mut core::ffi::c_void)),
                    SETTINGS_UPDATED_MESSAGE,
                    WPARAM::default(),
                    LPARAM::default(),
                )
                .map_err(|error| {
                    DialogError::Window(format!(
                        "Settings were saved, but the tray app could not be notified: {error}"
                    ))
                })?;
            }
        }
        Ok(())
    }

    fn exit_application(&mut self, context: &egui::Context) {
        match self.result.lock() {
            Ok(mut result) => {
                *result = Some(SettingsDialogResult::Exit);
                context.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Err(_) => self.error = Some("Exit could not be requested.".to_owned()),
        }
    }

    fn draw_sidebar(&mut self, ui: &mut egui::Ui, palette: SettingsPalette) {
        egui::Frame::new()
            .fill(palette.sidebar)
            .inner_margin(egui::Margin::same(14))
            .corner_radius(8.0)
            .show(ui, |ui| {
                ui.set_width(220.0);
                ui.vertical(|ui| {
                    egui::Frame::new()
                        .fill(palette.surface)
                        .stroke(egui::Stroke::new(1.0, palette.border))
                        .corner_radius(6.0)
                        .inner_margin(egui::Margin::symmetric(9, 4))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let (icon_rect, _) = ui.allocate_exact_size(
                                    egui::vec2(16.0, 18.0),
                                    egui::Sense::hover(),
                                );
                                paint_settings_icon(
                                    ui.painter(),
                                    SettingsIcon::Search,
                                    icon_rect,
                                    palette.muted_text,
                                );
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.settings_search)
                                        .frame(egui::Frame::NONE)
                                        .desired_width(f32::INFINITY)
                                        .margin(egui::Vec2::ZERO)
                                        .hint_text("Search settings"),
                                );
                            });
                        });
                    ui.add_space(20.0);
                    ui.label(
                        egui::RichText::new("PREFERENCES")
                            .size(10.0)
                            .color(palette.subtle_text),
                    );
                    ui.add_space(8.0);
                    let query = self.settings_search.trim().to_lowercase();
                    let pages: Vec<_> = SETTINGS_PAGES
                        .iter()
                        .copied()
                        .filter(|page| query.is_empty() || page.matches_search(&query))
                        .collect();
                    if !query.is_empty() && !pages.contains(&self.page) {
                        if let Some(page) = pages.first() {
                            self.page = *page;
                            self.error = None;
                        }
                    }
                    if pages.is_empty() {
                        ui.label(
                            egui::RichText::new("No matching settings.")
                                .size(12.0)
                                .color(palette.muted_text),
                        );
                    } else {
                        for page in pages {
                            self.nav_item(ui, page, palette);
                        }
                    }
                    ui.add_space(24.0);
                    ui.separator();
                    ui.add_space(10.0);
                    ui.label(
                        egui::RichText::new("Made for quick lookups\nwhile you play.")
                            .size(11.0)
                            .color(palette.muted_text),
                    );
                });
            });
    }

    fn nav_item(&mut self, ui: &mut egui::Ui, page: SettingsPage, palette: SettingsPalette) {
        let selected = self.page == page;
        let fill = if selected {
            palette.selected
        } else {
            egui::Color32::TRANSPARENT
        };
        let color = if selected {
            palette.text
        } else {
            palette.secondary_text
        };
        let response = egui::Frame::new()
            .fill(fill)
            .corner_radius(7.0)
            .inner_margin(egui::Margin::symmetric(10, 8))
            .show(ui, |ui| {
                ui.set_width(192.0);
                ui.horizontal(|ui| {
                    let (icon_rect, _) =
                        ui.allocate_exact_size(egui::vec2(16.0, 18.0), egui::Sense::hover());
                    paint_settings_icon(
                        ui.painter(),
                        page.icon(),
                        icon_rect,
                        if selected {
                            palette.accent
                        } else {
                            palette.muted_text
                        },
                    );
                    ui.add_space(8.0);
                    ui.label(
                        egui::RichText::new(page.title())
                            .size(13.0)
                            .color(color)
                            .strong(),
                    );
                });
            })
            .response
            .interact(egui::Sense::click());
        if response.hovered() && !selected {
            ui.painter().rect_stroke(
                response.rect.shrink(1.0),
                7.0,
                egui::Stroke::new(1.0, palette.border),
                egui::StrokeKind::Inside,
            );
        }
        if response.clicked() {
            self.page = page;
            self.error = None;
        }
        ui.add_space(4.0);
    }

    fn draw_page(&mut self, ui: &mut egui::Ui, palette: SettingsPalette) {
        let query = self.settings_search.trim().to_lowercase();
        if !query.is_empty()
            && !SETTINGS_PAGES
                .iter()
                .any(|page| page.matches_search(&query))
        {
            settings_page_heading(
                ui,
                "No results",
                "Try another search term to find a settings page.",
                palette,
            );
            return;
        }
        let subtitle = match self.page {
            SettingsPage::Translation => "Choose how UwU reads and translates game words.",
            SettingsPage::Shortcuts => "Quick actions you can trigger without leaving your game.",
            SettingsPage::Appearance => {
                "Choose a theme and adjust how the translation bubble looks."
            }
            SettingsPage::ApiKey => {
                "Connect Gemini securely without saving the key in app settings."
            }
            SettingsPage::Startup => "Choose whether UwU starts with Windows.",
            SettingsPage::SavedWords => "Your personal game vocabulary, saved locally.",
        };
        settings_page_heading(ui, self.page.title(), subtitle, palette);

        egui::ScrollArea::vertical()
            .auto_shrink([false, true])
            .show(ui, |ui| match self.page {
                SettingsPage::Translation => self.translation_page(ui, palette),
                SettingsPage::Shortcuts => self.shortcuts_page(ui, palette),
                SettingsPage::Appearance => self.appearance_page(ui, palette),
                SettingsPage::ApiKey => self.api_key_page(ui, palette),
                SettingsPage::Startup => self.startup_page(ui, palette),
                SettingsPage::SavedWords => self.saved_words_page(ui, palette),
            });
    }

    fn translation_page(&mut self, ui: &mut egui::Ui, palette: SettingsPalette) {
        settings_card(ui, palette, "OCR engine", |ui| {
            settings_row(
                ui,
                palette,
                "Text recognition",
                Some("Needs internet once to download its model; recognition then runs locally."),
                |ui| {
                    ui.radio_value(
                        &mut self.settings.ocr_engine,
                        OcrEngineMode::Windows,
                        "Windows OCR",
                    );
                    ui.radio_value(
                        &mut self.settings.ocr_engine,
                        OcrEngineMode::RapidOcr,
                        "PaddleOCR (RapidOCR)",
                    );
                },
            );
        });
        ui.add_space(14.0);
        settings_card(ui, palette, "Languages and model", |ui| {
            settings_row(
                ui,
                palette,
                "Translation mode",
                Some("Choose an online or offline translation provider."),
                |ui| {
                    ui.radio_value(
                        &mut self.settings.translation_mode,
                        TranslationMode::Gemini,
                        "Gemini (online)",
                    );
                    ui.radio_value(
                        &mut self.settings.translation_mode,
                        TranslationMode::Argos,
                        "Argos (offline)",
                    );
                    ui.radio_value(
                        &mut self.settings.translation_mode,
                        TranslationMode::GoogleOffline,
                        "Google Translate (offline packs)",
                    );
                },
            );
            let install_pending = self.model_install_receiver.is_some();
            ui.add_enabled_ui(!install_pending, |ui| {
                // Shared dropdowns keep source/target selection identical across all providers
                // and prevent typos in Windows OCR language tags.
                argos_language_combo(
                    ui,
                    palette,
                    "Source language",
                    &mut self.settings.source_language,
                    ARGOS_LANGUAGES
                        .iter()
                        .map(|language| (language.ocr_tag, language.name)),
                );
                argos_language_combo(
                    ui,
                    palette,
                    "Translate into",
                    &mut self.settings.target_language,
                    ARGOS_LANGUAGES
                        .iter()
                        .map(|language| (language.code, language.name)),
                );
            });
            match self.settings.translation_mode {
                TranslationMode::Argos => {
                    if ui
                        .add_enabled(
                            !install_pending,
                            egui::Button::new("Download missing Argos models"),
                        )
                        .clicked()
                    {
                        let context = ui.ctx().clone();
                        self.start_model_install(&context);
                    }
                    ui.add_space(6.0);
                    if install_pending {
                        ui.label("Checking the Argos catalog and installing missing models...");
                        ui.add(
                            egui::ProgressBar::new(0.65)
                                .animate(true)
                                .text("Downloading / installing"),
                        );
                    } else if let Some(status) = &self.model_install_status {
                        let (message, color) = match status {
                            Ok(message) => (message.as_str(), palette.success),
                            Err(message) => (message.as_str(), palette.error),
                        };
                        ui.label(egui::RichText::new(message).size(12.0).color(color));
                        if status.is_ok() {
                            ui.add(egui::ProgressBar::new(1.0).show_percentage());
                        } else {
                            ui.add(egui::ProgressBar::new(0.0).text("Installation failed"));
                        }
                    }
                }
                TranslationMode::Gemini => {
                    settings_text_field(ui, palette, "Gemini model", &mut self.settings.model);
                }
                TranslationMode::GoogleOffline => {
                    if ui
                        .add_enabled(
                            !install_pending,
                            egui::Button::new("Download missing Google offline packs"),
                        )
                        .clicked()
                    {
                        let context = ui.ctx().clone();
                        self.start_model_install(&context);
                    }
                    ui.add_space(6.0);
                    if install_pending {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Checking Google's catalog and downloading language packs...");
                        });
                    } else if let Some(status) = &self.model_install_status {
                        let (message, color) = match status {
                            Ok(message) => (message.as_str(), palette.success),
                            Err(message) => (message.as_str(), palette.error),
                        };
                        ui.label(egui::RichText::new(message).size(12.0).color(color));
                    }
                }
            }
        });
        ui.add_space(14.0);
        let message = match self.settings.translation_mode {
            TranslationMode::Gemini => {
                "Gemini receives the selected word and its OCR line as context."
            }
            TranslationMode::Argos => {
                "Argos runs locally and offline. Install model packages connecting the selected languages; the source also needs a Windows OCR pack."
            }
            TranslationMode::GoogleOffline => {
                "Install `offline-translate` with Python 3.10+ first. Downloaded Google packs are used locally; Windows OCR also needs its matching language pack."
            }
        };
        ui.add_space(12.0);
        ui.label(
            egui::RichText::new(message)
                .size(12.0)
                .color(palette.secondary_text),
        );
    }

    fn shortcuts_page(&mut self, ui: &mut egui::Ui, palette: SettingsPalette) {
        settings_card(ui, palette, "Keyboard shortcuts", |ui| {
            settings_text_field(
                ui,
                palette,
                "Look up the word under the cursor",
                &mut self.settings.lookup_hotkey,
            );
            settings_text_field(
                ui,
                palette,
                "Save the current word to your library",
                &mut self.settings.save_hotkey,
            );
            settings_text_field(
                ui,
                palette,
                "Toggle hover mode",
                &mut self.settings.hover_hotkey,
            );
        });
        ui.add_space(12.0);
        ui.label(
            egui::RichText::new("Hover waits for a word before showing the bubble.")
                .size(12.0)
                .color(palette.secondary_text),
        );
    }

    fn appearance_page(&mut self, ui: &mut egui::Ui, palette: SettingsPalette) {
        settings_card(ui, palette, "Settings theme", |ui| {
            settings_row(
                ui,
                palette,
                "Theme",
                Some("This changes the Settings window theme."),
                |ui| {
                    ui.radio_value(
                        &mut self.settings.appearance_theme,
                        AppearanceTheme::Light,
                        "Light",
                    );
                    ui.radio_value(
                        &mut self.settings.appearance_theme,
                        AppearanceTheme::Dark,
                        "Dark",
                    );
                },
            );
        });
        ui.add_space(14.0);
        settings_card(ui, palette, "Bubble appearance", |ui| {
            slider_row(
                ui,
                palette,
                "Hide after",
                &mut self.settings.hide_after_seconds,
                1..=15,
                "sec",
            );
            slider_row(
                ui,
                palette,
                "Translation text size",
                &mut self.settings.font_size,
                14..=36,
                "px",
            );
            slider_row(
                ui,
                palette,
                "Opacity",
                &mut self.settings.opacity,
                50..=100,
                "%",
            );
        });
        ui.add_space(14.0);
        ui.label(
            egui::RichText::new("The bubble stays non-interactive so game input passes through.")
                .size(12.0)
                .color(palette.secondary_text),
        );
    }

    fn startup_page(&mut self, ui: &mut egui::Ui, palette: SettingsPalette) {
        settings_card(ui, palette, "Windows startup", |ui| {
            settings_row(
                ui,
                palette,
                "Windows sign-in",
                Some("Add UwU to this account's startup entries."),
                |ui| {
                    ui.checkbox(
                        &mut self.settings.startup_on_login,
                        "Start UwU when I sign in",
                    );
                },
            );
        });
    }

    fn saved_words_page(&mut self, ui: &mut egui::Ui, palette: SettingsPalette) {
        let words = self
            .saved_words
            .get_or_insert_with(|| vocabulary::list().map_err(|error| error.to_string()));
        match words {
            Err(error) => {
                settings_card(ui, palette, "Could not load saved words", |ui| {
                    ui.label(
                        egui::RichText::new(error.as_str())
                            .size(12.0)
                            .color(palette.error),
                    );
                });
            }
            Ok(words) => {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(format!("{} saved", words.len()))
                            .size(12.0)
                            .color(palette.secondary_text),
                    );
                });
                ui.add(
                    egui::TextEdit::singleline(&mut self.saved_words_search)
                        .desired_width(f32::INFINITY)
                        .hint_text("Search words, translations, or context"),
                );
                ui.add_space(12.0);

                let query = self.saved_words_search.trim().to_lowercase();
                let filtered: Vec<_> = words
                    .iter()
                    .filter(|saved| saved_word_matches(saved, &query))
                    .collect();
                if filtered.is_empty() {
                    settings_card(ui, palette, "No matching saved words", |ui| {
                        ui.label(
                            egui::RichText::new(if words.is_empty() {
                                "Words you save from the bubble will appear here."
                            } else {
                                "Try a different search."
                            })
                            .size(12.0)
                            .color(palette.secondary_text),
                        );
                    });
                } else {
                    for saved in filtered {
                        saved_word_card(ui, palette, saved);
                        ui.add_space(8.0);
                    }
                }
            }
        }
    }

    fn api_key_page(&mut self, ui: &mut egui::Ui, palette: SettingsPalette) {
        settings_card(ui, palette, "Gemini API key", |ui| {
            if self.has_saved_api_key {
                ui.label(
                    egui::RichText::new("A key is saved in Windows Credential Manager.")
                        .size(12.0)
                        .color(palette.success),
                );
            } else {
                ui.label(
                    egui::RichText::new("No Gemini API key is configured yet.")
                        .size(12.0)
                        .color(palette.secondary_text),
                );
            }
            ui.add_space(12.0);
            settings_row(
                ui,
                palette,
                "API key",
                Some("Saved in Windows Credential Manager."),
                |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut *self.api_key)
                            .password(true)
                            .interactive(!self.has_saved_api_key || self.replacing_api_key)
                            .desired_width(f32::INFINITY)
                            .hint_text("Paste your Gemini API key"),
                    );
                },
            );
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if self.has_saved_api_key && !self.replacing_api_key {
                    if ui.button("Replace saved key").clicked() {
                        self.api_key.zeroize();
                        self.api_key.clear();
                        self.replacing_api_key = true;
                        self.api_key_status = None;
                    }
                } else if ui.button("Save API key").clicked() {
                    self.save_api_key();
                }
            });
            if let Some(status) = &self.api_key_status {
                let (message, color) = match status {
                    Ok(message) => (message.as_str(), palette.success),
                    Err(message) => (message.as_str(), palette.error),
                };
                ui.add_space(6.0);
                ui.label(egui::RichText::new(message).size(12.0).color(color));
            }
        });
        ui.add_space(14.0);
        ui.label(
            egui::RichText::new(
                "The key is never written to the app database or sent anywhere except Gemini.",
            )
            .size(12.0)
            .color(palette.secondary_text),
        );
    }

    fn save_api_key(&mut self) {
        if keep_existing_key(
            &self.api_key,
            self.has_saved_api_key,
            self.replacing_api_key,
        ) {
            self.api_key_status = Some(Ok("The saved key is unchanged.".to_owned()));
            return;
        }

        match credentials::write_api_key(&self.api_key) {
            Ok(()) => {
                self.api_key.zeroize();
                self.api_key.push_str(MASKED_KEY);
                self.has_saved_api_key = true;
                self.replacing_api_key = false;
                self.api_key_status = Some(Ok(
                    "API key saved securely in Windows Credential Manager.".to_owned(),
                ));
            }
            Err(error) => {
                self.api_key.zeroize();
                self.api_key.clear();
                self.api_key_status = Some(Err(error.to_string()));
            }
        }
    }
}

impl eframe::App for SettingsApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let context = ui.ctx().clone();
        self.poll_model_install(&context);
        let palette = SettingsPalette::for_theme(self.settings.appearance_theme);
        configure_settings_theme(&context, self.settings.appearance_theme, palette);
        let has_changes = self.settings != self.initial_settings;
        let can_apply = has_changes && self.model_install_receiver.is_none();
        let can_cancel = has_changes && self.model_install_receiver.is_none();
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(palette.background)
                    .stroke(egui::Stroke::new(1.0, palette.border))
                    .corner_radius(8.0)
                    .inner_margin(egui::Margin::same(18)),
            )
            .show(ui, |ui| {
                egui::Panel::bottom("settings-actions")
                    .frame(
                        egui::Frame::new()
                            .fill(palette.background)
                            .inner_margin(egui::Margin::symmetric(0, 8)),
                    )
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            if let Some(error) = &self.error {
                                ui.label(
                                    egui::RichText::new(error).size(12.0).color(palette.error),
                                );
                            } else if let Some(status) = &self.status {
                                ui.label(
                                    egui::RichText::new(status)
                                        .size(12.0)
                                        .color(palette.success),
                                );
                            } else {
                                ui.label(
                                    egui::RichText::new(if has_changes {
                                        "Apply saves; Cancel discards. Both keep Settings open."
                                    } else {
                                        "No settings changes to apply."
                                    })
                                    .size(11.0)
                                    .color(palette.muted_text),
                                );
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui
                                        .add_enabled(
                                            can_apply,
                                            egui::Button::new(egui::RichText::new("Apply").color(
                                                if can_apply {
                                                    palette.accent_text
                                                } else {
                                                    palette.disabled_text
                                                },
                                            ))
                                            .min_size(egui::vec2(126.0, 38.0))
                                            .fill(
                                                if can_apply {
                                                    palette.accent
                                                } else {
                                                    palette.disabled_surface
                                                },
                                            ),
                                        )
                                        .clicked()
                                    {
                                        self.save();
                                    }
                                    if ui
                                        .add_enabled(
                                            can_cancel,
                                            egui::Button::new(egui::RichText::new("Cancel").color(
                                                if can_cancel {
                                                    palette.text
                                                } else {
                                                    palette.disabled_text
                                                },
                                            ))
                                            .min_size(egui::vec2(92.0, 38.0))
                                            .fill(
                                                if can_cancel {
                                                    palette.surface
                                                } else {
                                                    palette.disabled_surface
                                                },
                                            ),
                                        )
                                        .clicked()
                                    {
                                        self.cancel_changes();
                                    }
                                    if ui
                                        .add_enabled(
                                            self.model_install_receiver.is_none(),
                                            egui::Button::new("Exit app"),
                                        )
                                        .clicked()
                                    {
                                        self.exit_application(&context);
                                    }
                                },
                            );
                        });
                    });
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(palette.background))
                    .show(ui, |ui| {
                        draw_header(ui, palette, "Settings");
                        ui.add_space(12.0);
                        ui.separator();
                        ui.add_space(12.0);
                        ui.horizontal_top(|ui| {
                            self.draw_sidebar(ui, palette);
                            ui.add_space(12.0);
                            ui.separator();
                            ui.add_space(16.0);
                            ui.vertical(|ui| {
                                ui.set_min_width(580.0);
                                self.draw_page(ui, palette);
                            });
                        });
                    });
            });
    }
}

fn configure_settings_theme(
    context: &egui::Context,
    theme: AppearanceTheme,
    palette: SettingsPalette,
) {
    let mut visuals = match theme {
        AppearanceTheme::Light => egui::Visuals::light(),
        AppearanceTheme::Dark => egui::Visuals::dark(),
    };
    visuals.window_fill = palette.background;
    visuals.panel_fill = palette.background;
    visuals.extreme_bg_color = palette.surface;
    visuals.faint_bg_color = palette.sidebar;
    visuals.override_text_color = Some(palette.text);
    visuals.selection.bg_fill = palette.accent;
    visuals.widgets.noninteractive.bg_fill = palette.surface;
    visuals.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, palette.border);
    visuals.widgets.inactive.bg_fill = palette.surface;
    visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, palette.border);
    visuals.widgets.inactive.fg_stroke.color = palette.text;
    visuals.widgets.hovered.bg_fill = palette.selected;
    visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, palette.accent);
    visuals.widgets.hovered.fg_stroke.color = palette.text;
    visuals.widgets.active.bg_fill = palette.accent_soft;
    visuals.widgets.active.bg_stroke = egui::Stroke::new(1.0, palette.accent);
    visuals.widgets.active.fg_stroke.color = palette.text;
    context.set_visuals(visuals);

    let egui_theme = match theme {
        AppearanceTheme::Light => egui::Theme::Light,
        AppearanceTheme::Dark => egui::Theme::Dark,
    };
    let mut style = (*context.style_of(egui_theme)).clone();
    style.spacing.item_spacing = egui::vec2(12.0, 12.0);
    style.spacing.button_padding = egui::vec2(12.0, 9.0);
    context.set_style_of(egui_theme, Arc::new(style));
}

fn draw_header(ui: &mut egui::Ui, palette: SettingsPalette, section: &str) {
    ui.horizontal(|ui| {
        egui::Frame::new()
            .fill(palette.accent)
            .corner_radius(6.0)
            .inner_margin(egui::Margin::symmetric(9, 6))
            .show(ui, |ui| {
                ui.label(
                    egui::RichText::new("UwU")
                        .size(13.0)
                        .strong()
                        .color(palette.accent_text),
                );
            });
        ui.vertical(|ui| {
            ui.label(egui::RichText::new("UwU").size(15.0).strong());
            ui.label(
                egui::RichText::new(section)
                    .size(11.0)
                    .color(palette.muted_text),
            );
        });
    });
}

fn paint_settings_icon(
    painter: &egui::Painter,
    icon: SettingsIcon,
    rect: egui::Rect,
    color: egui::Color32,
) {
    let center = rect.center();
    let stroke = egui::Stroke::new(1.5, color);

    match icon {
        SettingsIcon::Search => {
            let lens = center - egui::vec2(1.5, 1.5);
            painter.circle_stroke(lens, 4.5, stroke);
            painter.line_segment(
                [lens + egui::vec2(3.2, 3.2), center + egui::vec2(6.0, 6.0)],
                stroke,
            );
        }
        SettingsIcon::Translation => {
            painter.circle_stroke(center, 6.5, stroke);
            painter.line_segment(
                [
                    egui::pos2(center.x - 6.0, center.y),
                    egui::pos2(center.x + 6.0, center.y),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    egui::pos2(center.x, center.y - 6.0),
                    egui::pos2(center.x, center.y + 6.0),
                ],
                stroke,
            );
        }
        SettingsIcon::Shortcuts => {
            painter.rect_stroke(
                egui::Rect::from_center_size(center, egui::vec2(15.0, 11.0)),
                2.0,
                stroke,
                egui::StrokeKind::Inside,
            );
            for x in [-4.0, 0.0, 4.0] {
                painter.line_segment(
                    [
                        center + egui::vec2(x - 1.0, -2.0),
                        center + egui::vec2(x + 1.0, -2.0),
                    ],
                    stroke,
                );
                painter.line_segment(
                    [
                        center + egui::vec2(x - 1.0, 2.0),
                        center + egui::vec2(x + 1.0, 2.0),
                    ],
                    stroke,
                );
            }
        }
        SettingsIcon::Appearance => {
            painter.circle_stroke(center, 3.5, stroke);
            for step in 0..8 {
                let angle = std::f32::consts::TAU * step as f32 / 8.0;
                let direction = egui::vec2(angle.cos(), angle.sin());
                painter.line_segment([center + direction * 6.0, center + direction * 8.0], stroke);
            }
        }
        SettingsIcon::ApiKey => {
            let ring = center - egui::vec2(3.0, 0.0);
            painter.circle_stroke(ring, 3.2, stroke);
            painter.line_segment(
                [ring + egui::vec2(3.0, 0.0), center + egui::vec2(6.0, 0.0)],
                stroke,
            );
            painter.line_segment(
                [center + egui::vec2(3.0, 0.0), center + egui::vec2(3.0, 2.5)],
                stroke,
            );
            painter.line_segment(
                [center + egui::vec2(5.5, 0.0), center + egui::vec2(5.5, 2.0)],
                stroke,
            );
        }
        SettingsIcon::Startup => {
            let points: Vec<_> = (0..=12)
                .map(|step| {
                    let angle = std::f32::consts::PI * 1.25
                        + std::f32::consts::PI * 1.5 * step as f32 / 12.0;
                    center + egui::vec2(angle.cos(), angle.sin()) * 6.0
                })
                .collect();
            painter.add(egui::Shape::line(points, stroke));
            painter.line_segment(
                [
                    egui::pos2(center.x, center.y - 7.0),
                    egui::pos2(center.x, center.y + 1.0),
                ],
                stroke,
            );
        }
        SettingsIcon::SavedWords => {
            let left = center.x - 6.0;
            let right = center.x + 6.0;
            let top = center.y - 6.0;
            let bottom = center.y + 6.0;
            painter.add(egui::Shape::line(
                vec![
                    egui::pos2(center.x, top + 1.0),
                    egui::pos2(left, top - 1.0),
                    egui::pos2(left, bottom),
                    egui::pos2(center.x, bottom - 2.0),
                    egui::pos2(right, bottom),
                    egui::pos2(right, top - 1.0),
                    egui::pos2(center.x, top + 1.0),
                ],
                stroke,
            ));
            painter.line_segment(
                [
                    egui::pos2(center.x, top + 1.0),
                    egui::pos2(center.x, bottom - 2.0),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    egui::pos2(left + 2.0, center.y - 2.0),
                    egui::pos2(center.x - 2.0, center.y - 1.0),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    egui::pos2(right - 2.0, center.y - 2.0),
                    egui::pos2(center.x + 2.0, center.y - 1.0),
                ],
                stroke,
            );
        }
    }
}

fn settings_page_heading(
    ui: &mut egui::Ui,
    title: &str,
    description: &str,
    palette: SettingsPalette,
) {
    ui.heading(egui::RichText::new(title).size(25.0).strong());
    ui.add_space(4.0);
    ui.label(
        egui::RichText::new(description)
            .size(13.0)
            .color(palette.muted_text),
    );
    ui.add_space(18.0);
}

fn settings_card<R>(
    ui: &mut egui::Ui,
    palette: SettingsPalette,
    title: &str,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    egui::Frame::new()
        .fill(palette.surface)
        .stroke(egui::Stroke::new(1.0, palette.border))
        .corner_radius(9.0)
        .inner_margin(egui::Margin::same(16))
        .show(ui, |ui| {
            let available_width = ui.available_width();
            ui.set_min_width(available_width);
            if !title.is_empty() {
                ui.label(egui::RichText::new(title).size(15.0).strong());
                ui.add_space(12.0);
            }
            add_contents(ui)
        })
        .inner
}

fn saved_word_card(ui: &mut egui::Ui, palette: SettingsPalette, saved: &SavedWord) {
    egui::Frame::new()
        .fill(palette.surface)
        .stroke(egui::Stroke::new(1.0, palette.border))
        .corner_radius(12.0)
        .inner_margin(egui::Margin::same(14))
        .show(ui, |ui| {
            ui.columns(2, |columns| {
                columns[0].label(egui::RichText::new(&saved.word).size(17.0).strong());
                columns[0].add_space(4.0);
                columns[0].label(
                    egui::RichText::new(if saved.context.is_empty() {
                        "No context"
                    } else {
                        saved.context.as_str()
                    })
                    .size(11.0)
                    .color(palette.muted_text),
                );
                columns[0].add_space(6.0);
                columns[0].label(
                    egui::RichText::new(&saved.created_at)
                        .size(10.0)
                        .color(palette.subtle_text),
                );

                columns[1].label(
                    egui::RichText::new("TRANSLATION")
                        .size(10.0)
                        .color(palette.accent)
                        .strong(),
                );
                columns[1].add_space(4.0);
                columns[1].label(egui::RichText::new(&saved.translation).size(14.0));
            });
        });
}

fn saved_word_matches(saved: &SavedWord, query: &str) -> bool {
    let query = query.to_lowercase();
    query.is_empty()
        || saved.word.to_lowercase().contains(&query)
        || saved.translation.to_lowercase().contains(&query)
        || saved.context.to_lowercase().contains(&query)
}

fn settings_text_field(
    ui: &mut egui::Ui,
    palette: SettingsPalette,
    label: &str,
    value: &mut String,
) {
    settings_row(ui, palette, label, None, |ui| {
        ui.add(
            egui::TextEdit::singleline(value)
                .desired_width(f32::INFINITY)
                .margin(egui::vec2(10.0, 8.0)),
        );
    });
}

fn settings_row<R>(
    ui: &mut egui::Ui,
    palette: SettingsPalette,
    label: &str,
    description: Option<&str>,
    add_control: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let available_width = ui.available_width();
    let control_width = (available_width * 0.42).clamp(220.0, 360.0);
    let label_width = (available_width - control_width - 16.0).max(0.0);
    let response = ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.set_width(label_width);
            ui.label(egui::RichText::new(label).color(palette.text));
            if let Some(description) = description {
                ui.add_space(3.0);
                ui.label(
                    egui::RichText::new(description)
                        .size(12.0)
                        .color(palette.muted_text),
                );
            }
        });
        ui.add_space(16.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.set_width(control_width);
            add_control(ui)
        })
        .inner
    });
    ui.add_space(10.0);
    ui.separator();
    ui.add_space(10.0);
    response.inner
}

fn argos_language_combo(
    ui: &mut egui::Ui,
    palette: SettingsPalette,
    label: &str,
    value: &mut String,
    options: impl IntoIterator<Item = (&'static str, &'static str)>,
) {
    let options: Vec<_> = options.into_iter().collect();
    let selected = options
        .iter()
        .find(|(option_value, _)| *option_value == value.as_str())
        .map(|(_, label)| *label)
        .unwrap_or("Select a supported language");
    settings_row(ui, palette, label, None, |ui| {
        egui::ComboBox::from_id_salt(label)
            .selected_text(selected)
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                for (option_value, option_label) in options {
                    ui.selectable_value(value, (*option_value).to_owned(), option_label);
                }
            });
    });
}

fn slider_row(
    ui: &mut egui::Ui,
    palette: SettingsPalette,
    label: &str,
    value: &mut u32,
    range: std::ops::RangeInclusive<u32>,
    unit: &str,
) {
    settings_row(ui, palette, label, None, |ui| {
        ui.horizontal(|ui| {
            let value_text = format!("{value} {unit}");
            ui.label(value_text);
            ui.add_sized(
                egui::vec2((ui.available_width() - 4.0).max(80.0), 18.0),
                egui::Slider::new(value, range).show_value(false),
            );
        });
    });
}

fn normalize_argos_languages(settings: &mut AppSettings) {
    if !ARGOS_LANGUAGES
        .iter()
        .any(|language| language.ocr_tag == settings.source_language)
    {
        settings.source_language = ARGOS_DEFAULT_SOURCE_LANGUAGE.to_owned();
    }
    if let Some(language) = ARGOS_LANGUAGES.iter().find(|language| {
        language.code == settings.target_language
            || language
                .name
                .eq_ignore_ascii_case(&settings.target_language)
    }) {
        settings.target_language = language.code.to_owned();
    } else {
        settings.target_language = ARGOS_DEFAULT_TARGET_LANGUAGE.to_owned();
    }
}

fn settings_from_ui(settings: &AppSettings) -> Result<AppSettings, SettingsError> {
    let mut next = settings.clone();
    normalize_argos_languages(&mut next);
    next.lookup_hotkey = hotkey::parse_binding(&settings.lookup_hotkey)
        .map(hotkey::format_binding)
        .map_err(|_| SettingsError::InvalidValue("lookup hotkey"))?;
    next.save_hotkey = hotkey::parse_binding(&settings.save_hotkey)
        .map(hotkey::format_binding)
        .map_err(|_| SettingsError::InvalidValue("save hotkey"))?;
    next.hover_hotkey = hotkey::parse_binding(&settings.hover_hotkey)
        .map(hotkey::format_binding)
        .map_err(|_| SettingsError::InvalidValue("hover hotkey"))?;
    next.validate()?;
    Ok(next)
}

fn keep_existing_key(input: &str, has_saved_key: bool, replacing: bool) -> bool {
    has_saved_key && !replacing && (input.is_empty() || input == MASKED_KEY)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argos_mode_preserves_supported_languages_and_normalizes_legacy_names() {
        let mut settings = AppSettings {
            translation_mode: TranslationMode::Argos,
            source_language: "fr-FR".to_owned(),
            target_language: "Japanese".to_owned(),
            ..AppSettings::default()
        };

        normalize_argos_languages(&mut settings);

        assert_eq!(settings.source_language, "fr-FR");
        assert_eq!(settings.target_language, "ja");
    }

    #[test]
    fn argos_dropdown_covers_the_official_language_catalog() {
        assert_eq!(ARGOS_LANGUAGES.len(), 50);
        assert!(ARGOS_LANGUAGES.iter().any(|language| language.code == "id"));
        assert!(ARGOS_LANGUAGES.iter().any(|language| language.code == "zt"));
    }

    #[test]
    fn gemini_and_google_offline_share_dropdown_normalization() {
        for mode in [TranslationMode::Gemini, TranslationMode::GoogleOffline] {
            let mut settings = AppSettings {
                translation_mode: mode,
                source_language: "fr-FR".to_owned(),
                target_language: "Japanese".to_owned(),
                ..AppSettings::default()
            };

            normalize_argos_languages(&mut settings);

            assert_eq!(settings.source_language, "fr-FR");
            assert_eq!(settings.target_language, "ja");
        }
    }

    #[test]
    fn settings_from_ui_preserves_selected_ocr_engine() {
        let settings = AppSettings {
            ocr_engine: OcrEngineMode::RapidOcr,
            ..AppSettings::default()
        };

        assert_eq!(
            settings_from_ui(&settings).unwrap().ocr_engine,
            OcrEngineMode::RapidOcr
        );
    }

    #[test]
    fn saved_words_search_matches_word_translation_and_context_case_insensitively() {
        let saved = SavedWord {
            word: "Bonjour".to_owned(),
            translation: "Hello".to_owned(),
            context: "A friendly greeting".to_owned(),
            created_at: "2025-01-01".to_owned(),
        };

        assert!(saved_word_matches(&saved, "bon"));
        assert!(saved_word_matches(&saved, "HELLO"));
        assert!(saved_word_matches(&saved, "friendly"));
        assert!(!saved_word_matches(&saved, "missing"));
        assert!(saved_word_matches(&saved, ""));
    }

    #[test]
    fn masked_or_empty_api_key_keeps_a_saved_key_unless_replacing() {
        assert!(keep_existing_key(MASKED_KEY, true, false));
        assert!(keep_existing_key("", true, false));
        assert!(!keep_existing_key(MASKED_KEY, false, false));
        assert!(!keep_existing_key("", true, true));
        assert!(!keep_existing_key("AIzaSyNewKey123", true, false));
    }

    #[test]
    fn settings_search_matches_pages_and_relevant_setting_terms() {
        assert!(SettingsPage::Appearance.matches_search("opacity"));
        assert!(SettingsPage::ApiKey.matches_search("Gemini API"));
        assert!(SettingsPage::Translation.matches_search("Google offline"));
        assert!(!SettingsPage::Startup.matches_search("opacity"));
        assert!(SettingsPage::Translation.matches_search(""));
    }
}
