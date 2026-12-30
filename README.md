# UwU

UwU is a native Windows app for looking up one game word at a time.
It captures a small area around the cursor, selects the word under it with its
line as context, and shows a translation in the configured target language in a
non-activating bubble. Source and target languages can be changed in Settings;
Indonesian is only the default target. The screenshot is used only locally for
OCR and is never sent to Gemini.

UwU is a vocabulary-building tool: it looks up and saves one selected
game word at a time. It is not a full-screen or whole-sentence translator.

## Project note

UwU is an early-stage, vibe-coded learning project for experimenting
with Rust, Windows APIs, OCR, and translation. It is a personal learning tool,
not production-ready software; expect bugs and verify its behavior before
relying on it.

## Requirements

- Windows 10 version 2004 or later (or Windows 11)
- Stable Rust and Cargo
- A Windows development target (the current environment uses
  `x86_64-pc-windows-gnu`)

## Build and run

```powershell
cargo build --release
.\target\release\wordbubble-ai.exe
```

The app starts in the notification area. Press `Alt+Q` to display the loading
bubble at the cursor. Right-click the tray icon and choose **Settings**. The
Settings window contains preferences, the saved-word library, and an **Exit app**
button. **Apply** saves without closing Settings; **Cancel** discards unapplied
changes without closing it. The tray app and hotkeys remain active.
Changes are reloaded when the Settings window closes. A launch with `--settings`
opens Settings before starting the tray app; after the window closes, UwU
continues in the notification area.
A hotkey conflict is reported in the bubble; use Settings to select another
binding. Hover mode is off by default; press `Alt+W` to toggle it.

## Build the Windows installer

Install Inno Setup 7, then run:

```powershell
.\scripts\build-installer.cmd
```

The script builds the release app and creates
`dist\UwU-Setup-0.1.0.exe`. The installer is per-user and does not require
administrator access. It includes the MIT license; settings and saved words
remain in `%LOCALAPPDATA%\WordBubbleAI` after uninstall. The installer is not
code-signed, so Windows may display a SmartScreen warning.

## Gemini setup

1. Create a Gemini API key in [Google AI Studio](https://aistudio.google.com/apikey)
   and restrict it to the Gemini API where possible.
2. Open **Settings > API key**. The input is masked and the key is saved to
   Windows Credential Manager for your Windows account. The app does not save
   it in a config file or log it.
3. Use `Alt+Q` over a word. Gemini receives only the OCR-selected word and its
   OCR line as text, not the captured image.

Google enforces per-model request and usage quotas. A `429` message means
Gemini was reached but refused the request; check the key's project usage and
quota in Google AI Studio, and wait for the applicable limit to reset.

The default model is `gemini-3.5-flash-lite`. Change it, the source/target
languages, lookup hotkey, hide delay, text size, or opacity from **Settings**.
The source language uses a Windows OCR language tag, such as
`en-US`; its OCR language pack must be installed. The app validates the model
name and hotkey before applying them.

## Argos offline mode

Argos (offline) is the default translation mode. Existing settings that
explicitly select Gemini are preserved; settings without a saved mode default
to Argos. To use Gemini, select it under **Settings > Translation**. Argos needs
Python 3, Argos Translate, and a model package for the selected language pair
installed in the same Python environment. In PowerShell, install the default
English-to-Indonesian pair with:

[Argos Translate on GitHub](https://github.com/argosopentech/argos-translate)
[Argos model catalog](https://github.com/argosopentech/argospm-index)

```powershell
python -m pip install argostranslate
argospm update
argospm install translate-en_id
```

The default Argos model package is about 68 MB. Install model packages while
online; lookups then run locally without sending text to Gemini or any other
service. If the `python` command is unavailable but the Python launcher is
installed, UwU also tries `py -3`. Alternatively, choose the source and
target in **Settings > Translation** and click **Download missing Argos models**
to download and install packages for the selected languages. This requires an
internet connection and only starts after you click the button. The Argos
dropdown lists the 50 languages in the Argos model catalog, but not every
language pair has a direct model. UwU can chain installed models through
an intermediate language; the needed package route must be available, and the
source also needs a matching Windows OCR language pack. Argos translates only
the selected word, which keeps the bubble useful for vocabulary saving. If
Argos returns a word unchanged, UwU leaves it in the source language rather
than translating the full OCR line. Inflected forms such as `fallen` may
remain untranslated even though they have a meaning.

Settings is arranged into Translation, Shortcuts, Appearance, API key, Startup,
and Saved words sections. Appearance offers light and dark themes for the
Settings window and controls the gameplay bubble's size, opacity, and hide delay.
The Startup section can add or remove the app from Windows login startup entries
for the current account.
In Translation settings, Argos offers source and target language dropdowns;
Gemini and Google Translate keep editable language fields.

## Google Translate offline mode

Google Translate (offline packs) uses the
[offline-translate project](https://github.com/asimon655/offline-translate) to
run Google's on-device translation models locally. It does not use the Cloud
Translation API or send selected words to a translation service. Downloading
the catalog and language packs requires an internet connection; after download,
lookups run locally. Google provides the language packs, which remain subject
to Google's terms. The offline-translate project is not affiliated with Google
and is marked Alpha.

Install Python 3.10 or newer, then install the package in the same Python
environment UwU can access:

```powershell
python -m pip install offline-translate
```

Select **Google Translate (offline packs)** in **Settings > Translation**, set
the source OCR language tag and target language, then click **Download missing
Google offline packs**. UwU stores the model files under
`%LOCALAPPDATA%\WordBubbleAI\google-offline-models`. English is built in; other
selected languages need supported packs. Some languages in Google's catalog
use an unsupported model format and cannot be downloaded by the package. The
source also needs its matching Windows OCR language pack when Windows OCR is
selected.

## Settings and translation cache

Settings and translation results are stored in
`%LOCALAPPDATA%\WordBubbleAI\wordbubble.sqlite3`. Cache entries are keyed by
the selected word, its OCR line (for Gemini), source language, target
language, and selected translation backend/model. A cache hit skips the
translation work. Argos and Google Translate offline packs are word-only
translators, so they share a cache entry per word across different OCR lines
while keeping separate backend keys from Gemini. The Gemini API
key remains in Windows Credential Manager and is never written to SQLite.

Per-lookup timings are written to
`%LOCALAPPDATA%\WordBubbleAI\performance.log`. The log records lookup timings
and hotkey registration/dispatch events. It does not record words, OCR context,
or API keys, and it is truncated after reaching 1 MB.

The bubble hide delay can be set from 1 to 15 seconds, text size from 14 to 36,
and opacity from 50% to 100%. Lookup, save, and hover-toggle hotkeys are
configurable; defaults are `Alt+Q`, `Alt+S`, and `Alt+W`. Escape is not
accepted. If a hotkey is already registered by another application,
UwU reports the conflict and keeps the previous binding.

## Hover mode

Press `Alt+W` to enable or disable hover mode. When enabled, UwU samples
the cursor position every 80 ms. It captures and OCRs a region around the
pointer, then reuses recognized word bounds while the pointer moves within that
region. A new capture is made when the pointer leaves the region, after a
missed scan with no recognized words, or after dwelling on empty space for at
least 500 ms (and moving at least 12 pixels from the scan origin). Toggling
hover mode shows a brief non-activating status indicator (`Hover ON | <translator> | <OCR>`
or `Hover OFF`), and the tray tooltip and right-click menu reflect the current
hover state and active modes. Hover stays hidden when the pointer is not
over a recognized word; while translating, the bubble briefly shows the word
OCR selected. Ambiguous cursor gaps and OCR tokens containing replacement
characters are ignored rather than guessed.
Hover mode is toggled with `Alt+W`. Hover mode off does not capture or poll.
Moving onto a different word or OCR line triggers a new
lookup; an identical word and line can reuse the previous translation.

Launch with `--hover` to start directly in hover mode, or `--settings` to open
Settings at startup. Both options can be combined. Normal launches still
default to hover mode off.

## Saving words in UwU

Look up a word with `Alt+Q`, then press `Alt+S` to save the word, translation,
and OCR context in the local library. Open **Settings > Saved words** to search
and view the entries. Saving the same word and translation again shows
**Already saved**; a different translation is stored as another meaning.
The library is stored in the app's SQLite database at
`%LOCALAPPDATA%\WordBubbleAI\wordbubble.sqlite3`. No Anki installation or
AnkiConnect add-on is used.

## Implementation and safety

- The bubble is a separate Win32 layered popup rendered with Direct2D and
  DirectWrite and composited with `UpdateLayeredWindow`.
- Settings, including API key entry and the saved-word library, use eframe/egui
  with a light theme; the small gameplay bubble remains a native layered window
  for low-interruption rendering.
- `WS_EX_NOACTIVATE`, `WS_EX_TRANSPARENT`, and `SW_SHOWNOACTIVATE` keep the
  bubble from taking focus or intercepting game input.
- The window requests `WDA_EXCLUDEFROMCAPTURE`; this has not yet been verified
  against Windows Graphics Capture with a layered window.
- The process requests Per-Monitor V2 DPI awareness and uses global
  `RegisterHotKey`; it does not install keyboard or mouse hooks or interact
  with game memory or graphics APIs.
- Each lookup starts one Windows Graphics Capture session for the monitor
  under the cursor. Both `Alt+Q` and hover capture a 1280×192-pixel crop
  centered on the cursor and clamped to the monitor. The session stops after
  one frame. The first OCR pass uses 2×
  bilinear upscaling with contrast adjustment. If hover finds no word, a later
  retry falls back to 1× grayscale without contrast stretching; the app does
  not vote across scale results. OCR uses a persistent worker
  and reuses its language engine between lookups. Windows OCR requires the
  matching Windows OCR language pack (English by default). No captured image
  is stored or sent over the network. Settings let you choose Windows OCR or
  PaddleOCR through RapidOCR with PP-OCRv6 small. RapidOCR needs internet on
  first use to download its model to
  `%LOCALAPPDATA%\WordBubbleAI\models\rapidocr`; subsequent recognition runs
  locally. RapidOCR uses CTC token alignment to estimate word selection boxes;
  those boxes are approximate, unlike Windows OCR's word boxes.
  `scripts\build-installer.cmd` also downloads the pinned ONNX Runtime package
  and verifies its SHA-256 before packaging it. Non-installer builds need
  `ORT_DYLIB_PATH` set to a compatible ONNX Runtime 1.24.x DLL unless the DLL
  is placed beside the executable.
- Gemini uses the REST `generateContent` endpoint with a JSON response schema.
  Requests have a six-second timeout and include only the selected word and
  source line in the user content.
- Exclusive fullscreen is out of scope. Use windowed or borderless-windowed
  mode. Elevated-game hotkey behavior and display-scaling behavior still need
  in-game testing; run the app with matching elevation if Windows prevents a
  non-elevated app from interacting with an elevated game.

## Milestone status

| Milestone | Status |
| --- | --- |
| 1. Tray, hotkey, non-activating bubble | Implemented; desktop smoke checks pass and the user reports successful use in a game. |
| 2. Capture, OCR, word selection | Implemented; user reports a successful lookup in one game. Game/font/DPI details, capture exclusion, and FPS were not measured. |
| 3. Gemini and protected API key storage | Implemented and compile/unit-tested; live Gemini response still needs testing with the user's API key. |
| 4. Cache, settings, error handling | Implemented; native settings UI has not yet been manually exercised. |
| 5. Local saved vocabulary | Implemented; local database save, duplicate detection, and saved-words list have unit coverage. |
| 6. Hover mode | Implemented; cached OCR word selection, repeated-word reuse, and configurable hotkey are unit-tested. |

Unit tests cover crop coordinates (including negative monitor origins), OCR
preprocessing, single-word selection with line context, Gemini JSON parsing and
request construction, configurable hotkeys, settings validation, cache keys,
local saved-word storage, duplicate detection, saved-words display formatting,
and hover debounce/no-repeat behavior. Tests do not exercise live Windows
capture/OCR, the native settings or saved words dialogs, or a live Gemini
request. No gameplay FPS, multi-game
compatibility, 150% scaling, stylized-font OCR accuracy, or Gemini latency
has been measured.

## License

This project is licensed under the MIT License. See [LICENSE](./LICENSE).
