# A Hasselblad-style UI for the X-M1: proposal

Status: design proposal for [#80](https://github.com/skeet70/latent-image/issues/80), accepted on 2026-12-30 as the interface of version 0.1, with the changes below. The screens are mockups; none is implemented. It targets the owned menu system ([#128](https://github.com/skeet70/latent-image/issues/128)), the owned renderer ([#176](https://github.com/skeet70/latent-image/issues/176)) and the settings service ([#127](https://github.com/skeet70/latent-image/issues/127)), not a patch to stock firmware.

Sources: the Hasselblad user manuals for the [X2D II 100C](https://cdn.hasselblad.com/manuals/X2D_II_100C_User_Manual/User_Manual/X2D_II_100C_User_Manual_v1.0_en.pdf), [X2D 100C](https://cdn.hasselblad.com/manuals/X2D_100C_User_Manual/User_Manual/X2D_100C_User_Manual_v1.4_EN.pdf), [X1D II 50C](https://cdn.hasselblad.com/manuals/X1D-II-50C-User-Manual/1.0.0.0/X1D-II-50C-User-Guide-en.pdf) and [907X & CFV 100C](https://cdn.hasselblad.com/manuals/907X_&_CFV_100C_User_Manual/User_Manual/CFV_100C_User_Manual_EN.pdf), reviews cited where quoted, and the [X-M1 owner's manual](https://dl.fujifilm-x.com/support/manual/x/fujifilm_xm1_manual_en.pdf) (cited by PDF page as "X-M1 manual p.N"). X-M1 menu rows and their order are also bound to firmware 1.50 nodes in this repository ([settings byte map](settings-byte-map-150.md), [recipe-bank UI census](recipe-bank-ui-ownership.md), [owner-recorded menus](../docs/camera-menus-human-recorded-1.50.txt)).

## What version 0.1 changes

The [inventory of version 0.1](../spec/11-incremental-firmware-replacement.md#accepted-inventory-of-version-01) decides what the interface has to offer. Where it differs from the sections below, it applies.

- **Silent mode:** 0.1 makes no sounds, so there is no silent mode, no toast for it and no sound row. Holding DISP/BACK does nothing until it gets another job. The flash follows its own setting, and the AF illuminator stays off.
- **Control lock:** left out. Holding MENU/OK does nothing. Holding Q still switches sunlight mode.
- **Rows that are left out:** scene position, Adv. mode and multiple exposure, macro, IS mode, AE/AF-lock button, continuous shooting, long exposure NR, everything under Connect except USB, language, sound, sensor cleaning, and in playback crop, resize, rotate, protect, red-eye removal, favorites, slide show, search, photobook, panorama, voice memo and printing. Also AF illuminator, LCD brightness, image display after a shot, frame numbering, time difference, reset and the Fn assignment. Brightness, frame numbering and the Fn key follow the values stored in the camera, and holding Fn does nothing.
- **After a shot** live view comes back at once. No picture is shown.
- **Red-eye removal at capture and "save original image"** keep their rows.
- **Refused dial positions:** SP, Adv., Portrait, Landscape and Sport show that the position is not in this version, and take no picture. The rule for grey tiles applies to AUTO and SR+ only.
- **Shutter scale:** it ends at 30 s. Bulb is refused.
- **Brackets** switch the flash off, and the drive editor says so.
- **C** is a bank of named settings instead of stock's CUSTOM SET. Turning the dial to C loads the entry chosen as the default. The Control Screen is to open with the focus on the bank at C, so that Q and one turn of the main dial switch the entry; whether that is quick enough is open ([#236](https://github.com/skeet70/latent-image/issues/236)).
- **Aperture control and the focus-ring aids** are shown like the rest and are experimental until a suitable lens has been tested.
- **English only.** The font needs Latin characters.

## 1. What people like about Hasselblad's UI

Hasselblad calls it the Hasselblad User Interface (HUI); the X1D II refined it from the original X1D ([press release](https://www.hasselblad.com/press/press-releases/2019/hasselblad-expands-reach-of-medium-format)). Reviews of the X2D and X2D II praise it for the same few things:

| What reviewers like | Quote | Source |
| --- | --- | --- |
| One menu page, no scrolling | "11 labelled icons to dive-into settings, including exposure, focus, quality and crop modes" | [Cameralabs](https://www.cameralabs.com/hasselblad-x2d-ii-100c-review/) |
| Large, legible type | "large and clear fonts or icons, many of which you can highlight using the joystick or by touch" | [Cameralabs](https://www.cameralabs.com/hasselblad-x2d-ii-100c-review/) |
| One accent colour tied to the body | "orange highlight that matches the shutter button" | [Cameralabs](https://www.cameralabs.com/hasselblad-x2d-ii-100c-review/) |
| Calm, camera-like rather than computer-like | "you're not bombarded with menus and options and clutter that feel more like using a computer than a camera" | [Digital Camera World](https://www.digitalcameraworld.com/cameras/mirrorless-cameras/hasselblad-x2d-ii-100c-review) |
| Exact values, scrolled rather than picked from presets | "the self-timer isn't limited to 2, 5 or 10 seconds ... you simply scroll to how long a delay that you'd like to set" | [TechRadar](https://www.techradar.com/reviews/hasselblad-x2d-100c-review) |
| Rank shown by type size | aperture and shutter in extra-large bold, ISO one step smaller | [Wirecutter](https://www.nytimes.com/wirecutter/reviews/hasselblad-x2d-ii-100c-review/) |

And criticise it for these:

| Criticism | Source |
| --- | --- |
| Four buttons beside the screen marked only with glyphs, "Playstation-style labeled buttons by the screen" | [TechRadar](https://www.techradar.com/reviews/hasselblad-x2d-100c-review), [DPReview](https://www.dpreview.com/reviews/hasselblad-x2d-ii-100c-in-depth-review/) |
| Joystick navigation slower than touch, and inconsistent in playback | [DPReview](https://www.dpreview.com/reviews/hasselblad-x2d-ii-100c-in-depth-review/), [Wirecutter](https://www.nytimes.com/wirecutter/reviews/hasselblad-x2d-ii-100c-review/) |
| Focus point set by touch only on the X2D | [PetaPixel](https://petapixel.com/2025/08/26/hasselblad-x2d-ii-100c-review-hasselblad-finally-delivers-on-its-medium-format-promise/) |
| No live histogram at the X2D's launch, "available in image playback mode" only | [TechRadar](https://www.techradar.com/reviews/hasselblad-x2d-100c-review) |
| Sluggish start and write spinner | [DPReview](https://www.dpreview.com/reviews/hasselblad-x2d-ii-100c-in-depth-review/) |

### Principles taken from it

1. **Few levels.** Live view, one Control Screen, one page of menu groups, then a short list. Nothing deeper than an editor.
2. **Rank by size.** The value that matters most is the biggest thing on the screen; labels are small and grey.
3. **One accent.** Orange marks focus and the active choice and nothing else. Red is reserved for destructive actions and faults.
4. **Silence means default.** A state icon appears only when a setting differs from its default. The X2D shows no drive icon in Single or Continuous and no stabiliser icon in Normal (X2D manual p.35).
5. **Unavailable stays visible.** "Parameters that cannot be adjusted will be displayed in a grey colour" (X2D II manual p.50). We add one line saying why.
6. **Every screen has a button path.** The X2D II drives every screen without touch: the wheels "switch between parameters and options", a press selects or confirms, delete cancels and AE-L "return[s] to the previous menu" (X2D II manual p.18-19). That is the model to port.
7. **Scroll to the value.** Values are edited on a scale with the dials, not picked from a long list.
8. **Fast.** The sluggishness criticism becomes a requirement: every input redraws within one display frame.

What we leave out: touch gestures; glyph-only button labels (the X-M1's keys are printed with their names); the HDR, crop-mode and SSD features the X-M1 does not have; the top display.

## 2. Hasselblad's screens and their X-M1 counterparts

| Hasselblad screen | What it does there | X-M1 counterpart |
| --- | --- | --- |
| Live View overlays | Circle button cycles Exposure Info, +Histogram, +Grid, +Distance Scale, +Spirit Level, None (X2D II p.22) | DISP/BACK cycles Standard, Detailed, Clean and Custom ([§6.1](#61-live-view)) |
| Control Screen | 13 parameters on one screen, sensor off while open (X2D II p.23, X2D p.38) | Control Screen on Q ([§6.2](#62-control-screen)) |
| Main Menu | One page of setting groups (X2D II p.49) | One page of 12 groups on MENU/OK ([§6.3](#63-main-menu-and-lists)) |
| Option list, switch, slider, checklist, date pickers | X2D II p.18, p.54; CFV p.105, p.108; X1D II p.130 | Same editor set ([§6.4](#64-editors)) |
| WB picker with temperature and tint | WB tile opens modes plus a temperature/tint pane (X2D II p.23-24) | WB list plus the X-M1's R/B shift pad |
| Drive mode tile | Mode list with that mode's parameters to the right (X2D II p.37) | Drive editor with the same split |
| Focus point modes and magnify | Spot, Expanded Spot, Custom, Wide; double-tap or joystick press to 100% (X2D II p.15, p.31) | The X-M1's 49-point area with sub-dial sizing, and push-to-magnify ([§6.5](#65-focus)) |
| Browse | Single, 9 or 25 images, folders; overlays; 1-5 star rating (X2D II p.46, X2D p.80) | Single, 9 and 100 images; info and histogram overlays; favourites; action sheet ([§6.6](#66-playback)) |
| Dialogs | Format with Format/Exit; reset; host attach; firmware (X2D II p.43, p.58, p.65) | Same pattern, destructive action never default ([§6.7](#67-dialogs-warnings-and-system-states)) |
| Custom Profiles, C1-C3 | Save and load numbered profiles (X2D II p.55); C1-C3 dial positions (X1D II p.44) | The X-M1's C dial position and CUSTOM SET |
| Custom buttons | Eight assignable controls (X2D II p.55) | Fn, with its 15 stock functions |

## 3. The X-M1 as input and display

Hardware-observed on X-M1 1.50 ([physical input map](input-map-150.md#4-code-to-control-map-and-firmware-comparison)), with stock roles from X-M1 manual p.19-21 and p.138:

| Control | Stock role in shooting | Stock role in playback |
| --- | --- | --- |
| MENU/OK | opens the menu; confirms; hold for control lock | opens the playback menu; confirms |
| ▲ ▼ ◀ ▶ | ▲ focus area, ◀ macro, ▶ white balance, ▼ drive | move; ▲ erase |
| DISP/BACK | cycles display modes; back; hold for silent mode | cycles indicators; favourites |
| Q | quick menu; hold for outdoor (sunlight) mode | none |
| Fn | assigned function, ISO by default; hold for Fn setting | wireless transfer |
| PLAY | playback | back to shooting |
| MOVIE | record | none |
| Main command dial | exposure compensation in P/S/A, shutter speed in M | next or previous picture |
| Sub-command dial | program shift in P, shutter in S, aperture in A and M | zoom and thumbnails |
| Sub-command dial push | magnify the focus area (MF) or the focus point; hold in MF for focus display | zoom on the focus point |
| Shutter | half and full press | half-press returns to shooting |
| Mode dial | AUTO, Adv., SP, Action, Landscape, Portrait, C, M, A, S, P, SR+ | none |

The UI layer is a 720 × 480, 32-bit plane ([display target design](display-render-target-design.md)). Stock text uses a 30 × 36 px glyph em on a 48 px line pitch ([recipe design](recipe-design.md)). The mode dial is physical, so on screen the shooting mode is always read-only.

## 4. Visual language

| Token | Value | Use |
| --- | --- | --- |
| Background | `#0b0b0b` | every screen |
| Surface / raised | `#1a1a1a` / `#262626` | tiles, rows, panels |
| Text / secondary | `#f2f2f2` / `#9a9a9a` | values / labels and hints |
| Unavailable | `#585858` | grey state, still visible |
| Accent | `#f0901e` | focus outline, value being edited, chosen option |
| Fault, destructive | `#e5484d` | card and lens faults, FORMAT and ERASE |
| Confirmed | `#3fb950` | focus locked |
| Type | 72 bold, 48, 26, 20, 14-16 px | hero value, value, list value, row label, captions |
| Grid | 8 px unit, 16 px margins | all layouts |
| Focus | 3 px accent outline, 8-10 px radius | the one focused element |
| Motion | none | screens and values change in one frame |

Hasselblad's typeface and exact colours are not published, so these are ours. The mockups use Inter, an open font; [§10](#10-implementing-it-on-the-owned-firmware) covers glyph coverage.

## 5. Navigation model

```mermaid
stateDiagram-v2
    [*] --> LiveView
    LiveView --> ControlScreen: Q
    ControlScreen --> MainMenu: Q
    MainMenu --> ControlScreen: Q or BACK
    ControlScreen --> LiveView: BACK
    LiveView --> MainMenu: MENU/OK
    ControlScreen --> Editor: OK on a tile
    MainMenu --> List: OK on a group
    List --> MainMenu: BACK
    List --> Editor: OK on a row
    Editor --> ControlScreen: OK applies, BACK cancels
    Editor --> List: OK applies, BACK cancels
    LiveView --> Editor: ▲ ◀ ▶ ▼ or Fn shortcut
    LiveView --> Playback: PLAY
    Playback --> Actions: MENU/OK
    Actions --> Playback: BACK
    Playback --> LiveView: PLAY or half-press
```

A shutter half-press from any state returns to live view; PLAY from any shooting state opens playback.

| Input | Live view | Control Screen, menu, lists | Editor | Playback |
| --- | --- | --- | --- | --- |
| ▲ ▼ ◀ ▶ | stock shortcuts, each opening the same editor as its tile | move focus | move between options or fields | move; ▲ erase |
| Sub-command dial | stock exposure role | move focus in reading order | choose the option | zoom, 9 and 100 images |
| Sub-dial push | magnify | same as OK | same as OK | zoom on the focus point |
| Main command dial | stock exposure role | change the focused value at once | coarse steps on scales | next or previous picture |
| MENU/OK | main menu | open the focused item | apply and close | action sheet |
| DISP/BACK | cycle overlays | back one level | cancel, restoring the old value | cycle overlays |
| Q | Control Screen | toggle Control Screen and main menu | nothing | nothing |
| Holds | keep stock: DISP/BACK silent mode, MENU/OK control lock, Q sunlight mode, Fn its setting | same | same | same |

Two edit paths, on purpose:

- **Quick:** focus a tile or row and turn the main command dial. The value changes and applies at once, like Hasselblad's wheels in live view. Nothing to confirm, and BACK does not undo it.
- **Deliberate:** OK opens the editor, which shows every option and explains what each does. Changes preview but apply only on OK; BACK restores the old value. Hasselblad's X2D II uses this path for Control Screen tiles: "toggle the front or rear scroll wheel to switch between options, and press ... to apply" (X2D II p.30).

The quick path is a deliberate departure from Hasselblad: the X-M1 has a second dial, and spending it on direct edits saves an OK and a BACK on the most common change.

## 6. Screens

### 6.1 Live view

DISP/BACK cycles four overlays, like Hasselblad's circle button: **Standard** (exposure line, mode, frames, battery), **Detailed** (adds histogram and grid), **Clean** (image and focus frame only) and **Custom** (the items ticked in DISPLAY › CUSTOM OVERLAY, the stock DISP. CUSTOM SETTING's 14 toggles). Under silence-means-default, Velvia and DR200 appear below because they are not the defaults; PROVIA and DR100 would not.

![Live view, Standard](modern-ui-proposal/live-view-standard.svg)

![Live view, Detailed](modern-ui-proposal/live-view-detailed.svg)

### 6.2 Control Screen

Q opens it in place of live view. As on Hasselblad, the sensor stops while it is open, which saves power, and a half-press brings live view back at once. Aperture and shutter are the hero values, ISO and exposure one step down, white balance and focus at the top left where Hasselblad puts them, and six secondary tiles along the bottom: metering, drive, flash, dynamic range, film simulation and image size/quality. Focus order is reading order: WB, focus, aperture, shutter, ISO, exposure, then the bottom row from left to right. The screen remembers the last focused tile.

![Control Screen](modern-ui-proposal/control-screen.svg)

OK on ISO opens a scale rather than the stock 21-row list. The scale runs from L100 through 200-6400 in third stops to H12800 and H25600, with AUTO at the end; AUTO's limits are a row in Exposure.

![Control Screen, editing ISO](modern-ui-proposal/control-screen-edit.svg)

In AUTO, SR+, SP and Adv. the camera sets most values, so their tiles go grey and stay readable. Focusing a grey tile shows one line saying what sets it. The availability comes from the per-mode matrix the firmware already carries ([settings byte map](settings-byte-map-150.md)).

![Control Screen in AUTO](modern-ui-proposal/control-screen-auto.svg)

### 6.3 Main menu and lists

One page of twelve groups, like Hasselblad's single page of icons. MENU/OK in live view opens it directly; Q toggles between it and the Control Screen.

![Main menu](modern-ui-proposal/main-menu.svg)

A group opens a list of rows: name on the left, current value on the right. The main command dial changes the focused row's value at once, and OK opens its editor. A grey row stays in the list with its reason underneath. Here DR 400% is unavailable at ISO 400, the runtime rule the stock firmware applies ([settings byte map](settings-byte-map-150.md)).

![Image list](modern-ui-proposal/list-image.svg)

### 6.4 Editors

| Editor | For | Inputs |
| --- | --- | --- |
| Scale | ISO, shutter, aperture, exposure, flash compensation, self-timer | sub-dial or ◀ ▶ fine, main dial coarse |
| Strip | film simulation, film bracket films, image size | sub-dial or ◀ ▶ |
| Option list | 3-10 named choices: metering, focus mode, IS mode, flash mode | ▲ ▼ or sub-dial |
| Switch | ON/OFF rows | OK toggles at once, no editor |
| Slider | LCD brightness, tone and colour (-2 to +2), volumes | ◀ ▶ or either dial |
| Checklist | custom overlay items | arrows, OK ticks |
| Split list | drive, white balance, MF assist, AUTO ISO | ▲ ▼ the mode, ▶ into its options |
| Two-axis pad | WB shift, colour shading of adapted lenses | arrows |
| Fields | date and time, time difference, adapted focal length | ◀ ▶ field, ▲ ▼ or main dial value |
| Keyboard | wireless camera name | arrows, OK types, main dial moves the cursor |

![Film simulation strip](modern-ui-proposal/editor-film.svg)

The drive editor follows Hasselblad's drive tile: modes on the left, the focused mode's options on the right. The stock ▼ shortcut opens it.

![Drive editor](modern-ui-proposal/editor-drive.svg)

![Custom overlay checklist](modern-ui-proposal/editor-checklist.svg)

White balance keeps the X-M1's eight light sources and puts its fine-tuning on the right, where Hasselblad puts temperature and tint. The stock firmware opens the shift dialog after every choice (X-M1 manual p.61); here it is one ▶ away and never forced.

![White balance editor](modern-ui-proposal/editor-wb.svg)

![Date and time](modern-ui-proposal/editor-datetime.svg)

![Camera name keyboard](modern-ui-proposal/editor-keyboard.svg)

### 6.5 Focus

▲ in live view, or OK on the focus tile, opens the focus area over the live image: the arrows move it across the X-M1's 7 × 7 grid (X-M1 manual p.140), the sub-command dial sizes it, BACK centres it and OK sets it. In MF, pushing the sub-command dial magnifies, and holding it chooses the focus display (STANDARD or peaking), as on stock.

![Focus area](modern-ui-proposal/af-area.svg)

### 6.6 Playback

Single picture with three overlays on DISP/BACK (none, details, details with histogram), and the stock sub-dial thumbnails (9 and 100). Favourites show as accent stars. MENU/OK opens an action sheet with the playback menu's actions as tiles; ERASE is red. An action that does not apply to the current file stays grey with its reason.

![Playback, single picture](modern-ui-proposal/playback-single.svg)

![Playback, nine pictures](modern-ui-proposal/playback-grid.svg)

![Playback actions](modern-ui-proposal/playback-actions.svg)

### 6.7 Dialogs, warnings and system states

Confirmations name the consequence and the count. The safe choice holds focus when the dialog opens, and the destructive button is red.

![Format dialog](modern-ui-proposal/dialog-format.svg)

A fault that stops shooting takes the top of live view in red, says that the shutter is disabled, and gives the fix in the card tile. The other X-M1 card states (NO CARD, CARD NOT INITIALIZED, PROTECTED CARD, MEMORY FULL, WRITE ERROR, READ ERROR, FRAME NO. FULL; X-M1 manual p.134-135) and the lens faults (LENS CONTROL ERROR, LENS ERROR) use the same banner. Low and exhausted battery use the battery icon's red states, as stock does (X-M1 manual p.33).

![Card error](modern-ui-proposal/warning-card.svg)

First start keeps the stock order, language then date and time, with BACK skipping a step until the next start (X-M1 manual p.34).

![First start, language](modern-ui-proposal/first-start-language.svg)

Toggles made by a held key (silent mode, control lock, sunlight mode) show a short toast and leave a state word in the status line while they are on.

![Silent mode toast](modern-ui-proposal/toast-silent.svg)

## 7. Where every X-M1 function goes

Stock origin codes: S*n* = shooting menu row *n*, P*n* = playback menu row *n*, U*n* = set-up menu row *n* (row order as in firmware 1.50), Q = quick menu cell, K = key.

| New home | Contents |
| --- | --- |
| Control Screen | mode (dial, read-only); WB (K ▶); focus mode and area (S24, K ▲); aperture and shutter (dials); ISO (S2, Fn default); exposure (main dial); metering (S22); drive (K ▼); flash mode (S29); dynamic range (S5); film simulation (S6); image size and quality (S3, S4); card and frames; battery; AE/AF lock state |
| Menu › Exposure | ISO with AUTO ISO's default, maximum and minimum shutter (S2); metering (S22); self-timer (S8); long exposure NR (S14); SCENE POSITION (S1, SP only); Adv. MODE filters and multiple exposure (S0, Adv. only) |
| Menu › Focus | focus mode (S24); face detection (S23); MF assist (S25); AF illuminator (S26); AE/AF-lock button (S27); macro (K ◀) |
| Menu › Image | image size (S3); image quality (S4); dynamic range (S5); film simulation (S6); colour, sharpness, highlight tone, shadow tone (S9-S12); noise reduction (S13) |
| Menu › Drive | drive mode with continuous speed and AE, ISO, film and DR brackets (K ▼); film simulation bracket films (S7) |
| Menu › Flash | flash mode (S29); flash compensation (S30); red-eye removal (S31); save original image (S32) |
| Menu › Movie | movie size and focus mode (S28) |
| Menu › Lens | IS mode (S21); shoot without lens (S20); mount adaptor lens profiles 1-6 (S19); focus ring direction (U7); focus scale units (U12) |
| Menu › Display | custom overlay items (S17); framing guideline (S18); image display after shooting, LCD brightness, sunlight mode, autorotate in playback (U6); HDMI display aspect (P11) |
| Menu › Custom | save settings to C (S15); reset C (U13); Fn assignment (S16) |
| Menu › Storage | format (U18); frame numbering (U9); date stamp (U10) |
| Menu › Connect | wireless settings: camera name, resize for smartphone, PC auto save destinations (U15); PC auto save setup (U16); geotagging (U14); instax printer (U17) |
| Menu › General | date and time (U0); time difference (U1); language (U2); sound and volumes (U5); silent mode (U4); power management (U8); sensor cleaning (U11); reset shooting or set-up settings (U3); firmware versions |
| Playback actions | erase (P0); crop (P1); resize (P2); protect (P3); rotate (P4); red-eye removal (P5); RAW conversion and its 11 settings (P15); favourites; send: wireless transfer, PC auto save, PictBridge print, print order (P12, P13, P14, P10); slide show (P6); search (P9); photobook (P7) |

Changed or dropped:

- MARK FOR UPLOAD TO (P8) tags pictures for YouTube, Facebook, mixi and MyFinePix.com uploads; the proposal drops it, pending a check that nothing still reads the tag.
- BACKGROUND COLOR (U6) chose the stock menu's colour theme; the fixed dark theme replaces it.
- The Q menu's 16 cells move: seven to the Control Screen (mode, focus mode, ISO, dynamic range, image size and quality, film simulation, flash mode), tone, colour, sharpness and noise reduction to Image, self-timer to Exposure, IS mode to Lens and LCD brightness to Display.
- The four held keys keep their stock meanings, so existing users lose nothing.

## 8. Edge cases

| Situation | Behaviour |
| --- | --- |
| Mode dial turned while a menu or editor is open | The open editor cancels and the screen redraws with the new mode's availability; a list keeps its focus. |
| Half-press while an editor is open | The editor cancels and the camera returns to live view, like BACK then shoot. Values already changed by the quick path stay. |
| Value unavailable in this mode | Grey, focusable, with a one-line reason; the main dial does nothing and OK opens the editor read-only. |
| Option depends on another value | The dependent option stays in the list in grey with its rule, e.g. DR 400% below ISO 800. Changing ISO back does not restore DR by itself. |
| Choice forces another setting | Said in the editor before applying: continuous drive turns the flash off until it ends (X-M1 manual p.75). |
| Card removed or failing in a menu | The card tile and status update live; FORMAT goes grey with the reason. |
| Control lock on (MENU/OK held) | Every key but the shutter and power shows the lock toast; the lock word stays in the status line. |
| No lens, or shoot without lens off | The aperture tile shows a dash; focus is MF only; the shutter stays disabled under the stock rule (X-M1 manual p.89). |
| Adapted lens | Aperture shows a dash (set on the ring); the lens profile row shows the selected profile and its focal length. |
| Bulb in M | Shutter shows B; during the exposure the hero value becomes the elapsed time. |
| Movie recording | Control Screen and menus are closed; only exposure compensation and the stop button act. |
| Low battery during an edit | The battery icon turns red; an exhausted battery saves the applied values and shuts down as stock does. |
| Auto power-off in a menu | An open editor cancels; applied values are already saved. |
| Long or translated strings | Tiles fit 12 Latin characters at their size; longer strings drop one type size, then abbreviate from a per-language table, never truncating mid-word. |
| No pictures on the card | Playback shows "No pictures" with the frames count; the action sheet holds only send and search, greyed. |
| Protected or other-camera files | Erase and RAW conversion stay visible and grey with the reason. |
| First start skipped | Language and date return at the next start, as stock. |
| Wi-Fi transfer in progress | A progress screen owns the display; BACK cancels after a confirmation. |

## 9. Cost of common tasks

Stock counts are emulated: stock 1.50 in the FujiMod emulator, each task from a fresh boot with the mode dial on S and the settings the emulator boots with (ISO 200, PROVIA, AWB). In that state MENU/OK opens on SHOOTING MENU 1 at ISO, Q opens on FOCUS MODE and reopens on its last cell, and the first DISP/BACK opens the display-mode selector. Proposed counts are estimates from the focus model above until a candidate runs. Turning a dial by one detent counts as one.

| Task | Stock path | Stock | Proposed path | Proposed |
| --- | --- | ---: | --- | ---: |
| Film simulation PROVIA to Velvia | Q, ▼, ▶ ▶, sub-dial 1, Q | 6 | Q, ▼ ▼ ▶ ▶, main dial 1, half-press | 7 |
| Same, second time | Q, sub-dial 1, Q (cursor kept) | 3 | Q, main dial 1, half-press (focus kept) | 3 |
| ISO 400 to 1600 | Fn, ▲ × 6, OK | 8 | Fn, main dial 2 (coarse = 1 stop), OK | 4 |
| White balance to shade | ▶, ▼ × 3, DISP/BACK (OK opens WB SHIFT instead) | 5 | ▶, ▼ × 3, OK | 5 |
| Format the card | MENU/OK, ◀, ▲ (wraps to SET-UP 3), ▶, ▼ × 4, OK, ▲ (from CANCEL), OK | 11 | MENU/OK, ▼ ▼ ▶, OK, OK, ▶, OK | 8 |
| Turn on the live histogram | DISP/BACK, ◀ (wraps to CUSTOM, whose default list includes the histogram), MENU/OK | 3 | DISP/BACK × 1 to Detailed | 1 |

The main menu's focus starts on its first tile and is remembered afterwards; the Control Screen's starts on aperture. Stock is one input shorter on a first film-simulation change and ties on the second and on white balance. The proposal saves four inputs on ISO, where a scale replaces a list in one-third-stop rows, three on formatting and two on the histogram; the stock menu's wrapping tab column and the CUSTOM display already keep those two short.

## 10. Implementing it on the owned firmware

- **Presentation, not semantics.** Settings values, their per-mode availability and the runtime rules stay in the settings service (#127) and the menu engine's value handling (#128). This UI adds a layout and focus model, the editor set, and a reason string for every availability rule. Existing behaviour that a stock flow still owns, such as RAW conversion's processing, is reached from the new screens without changing.
- **Renderer.** Rounded rectangles, filled and outlined; anti-aliased text at five sizes; a polyline for histograms; partial redraw of the focused element. The panel plane is 720 × 480 × 32-bit ([display target design](display-render-target-design.md)).
- **Fonts.** The stock FONT_LATIN covers 1022 codes, including Latin-1, Latin Extended, Greek, Cyrillic and Vietnamese ([recipe design](recipe-design.md)). An open font must cover at least the same set, plus every script in the stock language list, rasterised at build time at the five sizes. Stock glyphs scaled up would have to stay private.
- **Speed.** One display frame per input, measured in the emulator for every screen in §6. Hasselblad's sluggishness is its most repeated criticism.
- **Order of work.** First the Control Screen as Q's replacement, which is self-contained; then the live-view shortcuts opening the same editors; then the main menu and lists over the existing menu tree; then playback actions; then system dialogs and first start.

## 11. How to evaluate it

1. Render every screen in §6 with the owned renderer in the emulator and compare them with these mockups.
2. Measure §9's tasks on the candidate in the emulator; the stock column is already measured.
3. Hand-test on the camera once a candidate exists: whether the quick path (main dial) and the deliberate path (OK) are learnable, whether anything changes by accident, and whether the grey reasons are read.

## 12. Open questions

- Whether the Control Screen should keep live view running dimmed behind it rather than stopping the sensor as Hasselblad does. Stopping saves power; keeping it lets film simulation and WB preview live.
- Which twelve values the Control Screen holds by default, and whether the owner can rearrange them as on the X1D II's favourites.
- Whether exposure compensation's live-view main dial should also work while the Control Screen is open (it would conflict with the quick path).
- The open font: Inter is the working choice; CJK coverage needs a second family.
