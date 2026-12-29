# wet design language

wet belongs to the **tde** product family: calm, monochrome-first, typographically crisp, and free of ornament, dashboards, or marketing clutter.

## Brand identity

- **Name:** `wet` (always lowercase).
- **Wordmark:** `wet.` set in **URW Gothic Demi**, white (`#FFFFFF`) on pure obsidian (`#000000`) with a subtle ocean-cyan accent dot (`#38BDF8`).
- **App icon:** `1024×1024` squircle (`rx="230"`), matching `tde`'s exact geometry and silhouette.
- **Typefaces:** `URW Gothic` (Book 400 / Demi 600–700) for UI and wordmark, `JetBrains Mono` (tabular numerals) for transfer speeds, ETAs, and 6-digit trust codes.

## Color tokens

| Role | Light | Dark |
|---|---|---|
| Canvas / screen | `#FCFCFC` | `#0A0A0A` |
| Surface / card | `#FFFFFF` | `#111111` |
| Subtle surface | `#F4F4F5` | `#1A1B1B` |
| Hairline border | `#E4E4E7` | `#1C1C1E` |
| Primary ink | `#27272A` | `#F5F5F5` |
| Secondary ink | `#6F6F79` | `#9A9AA0` |
| Prominent action | `#27272A` on `#FCFCFC` | `#F5F5F5` on `#0A0A0A` |
| wet accent | `#0284C7` | `#38BDF8` |
| Online / success | `#16A34A` | `#4ADE80` |
| Warning | `#BB4D00` | `#FFB900` |
| Danger | `#C10007` | `#FF6467` |

## Interaction principles

- **Zero unnecessary navigation:** One focused surface on desktop (device strip + hero drop zone + transfers) and one focused surface on Android (quick send + devices + transfers), plus a translucent bottom-sheet share overlay for instant sending from Gallery and Files.
- **Native feel:** GTK4 + Libadwaita adaptive theming and native portals on Fedora; Jetpack Compose + Material 3 edge-to-edge sheets and system photo/document pickers on Android.
- **Calm states:** Clean empty states, clear progress with speed and ETA, no looping decorative animations.
