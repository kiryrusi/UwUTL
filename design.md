# Design System Specification (`design.md`)

> Generated directly from measured visual/DOM evidence (`antislop-pixel`). Unmeasured values are omitted rather than guessed.

## 1. Source & Canvas
- **Mode:** Screenshot
- **Source:** `User-provided settings screenshot`
- **Viewport:** 1351 x 768 device pixels

## 2. Confirmed UwU Direction
- **Design Read:** Desktop settings for a game vocabulary utility, using a compact system-settings layout adapted to UwU's teal identity.
- **Dials:** ENERGY 1 / RHYTHM 1 / MOTION 1.
- **Structure:** Search above grouped settings categories in a left rail. The right pane has a page heading and wide, light setting groups with labels and descriptions on the left, controls on the right, and thin row separators.
- **Measured layout:** Left rail about 311 px; search field 287 x 33 px at (13, 118); main pane about 1019 px; visible settings group 928 x 331 px at (350, 281).
- **Adaptation:** Keep UwU's existing teal accent and dark theme option. Use the screenshot's neutral light surfaces and active-row treatment, but retain higher-contrast secondary text than the measured reference. Keep UwU's page names, settings, and Apply/Cancel behavior. Do not copy the source app's logo, icons, or window chrome.
- **Iconography:** Draw small, relevant line icons for search and each settings category; use UwU teal for the selected category and muted text color for the rest. No external icon assets or packages.
- **Scope:** Measurements cover the one supplied General-settings screenshot only. They are used for layout and surface direction, not for reproducing its product-specific settings or labels.

## 3. CSS Tokens (`:root`)
Ready-to-use custom properties derived strictly from the measured evidence below (unmeasured categories are omitted):

```css
:root {
  --color-bg: #fafafb;
  --color-surface-1: #ffffff;
  --color-surface-2: #f2f2f4;
  --color-surface-3: #cbcbcd;
  --color-surface-4: #f2f2f2;
  --color-surface-5: #e7e7e7;
  --color-text: #959597;
  --color-text-2: #7e7e80;
  --color-text-3: #ababad;
  --color-text-4: #2e2e30;
}
```

## 4. Color Palette (Measured)
| Token / Hex | Role / Occurrence | Value |
|---|---|---|
| Surface / Fill | observed (389121) | `#fafafb` |
| Surface / Fill | observed (275774) | `#ffffff` |
| Surface / Fill | observed (239200) | `#f2f2f4` |
| Surface / Fill | observed (8744) | `#cbcbcd` |
| Surface / Fill | observed (8672) | `#f2f2f2` |
| Surface / Fill | observed (4795) | `#e7e7e7` |
| Surface / Fill | observed (1430) | `#f1f1f2` |
| Ink / Text | observed (3) | `#959597 on #fcfcfc` |
| Ink / Text | observed (1) | `#ababad on #fcfcfc` |
| Ink / Text | observed (1) | `#2e2e30 on #fcfcfc` |
| Ink / Text | observed (1) | `#3c3c3d on #fcfcfc` |
| Ink / Text | observed (1) | `#737375 on #f4f4f4` |
| Ink / Text | observed (1) | `#3a3a3b on #fcfcfc` |
| Ink / Text | observed (1) | `#7e7e80 on #fcfcfc` |
| Ink / Text | observed (1) | `#3b3b3d on #fcfcfc` |
| Gradient | base `#e7e7e7` | `#eeeeee -> #e2e2e2 (top-bottom)` |

## 5. Typography
**Loaded / Detected Fonts:** `Measured visually / pixel OCR height (see type scale below; verify font family on render)`

| Measured Cap/Ink Height (device px) | Count |
|---|---|
| `17px` | 10 |
| `16px` | 2 |
| `22px` | 1 |
| `14px` | 1 |
| `11px` | 1 |
| `12px` | 1 |
| `13px` | 1 |
| `15px` | 1 |
