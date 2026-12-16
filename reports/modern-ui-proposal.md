# A Hasselblad-style UI on X-M1 controls: proposal

Status: a design proposal for [#80](https://github.com/skeet70/latent-image/issues/80) to evaluate. No decision and no implementation; it targets the owned menu system ([#128](https://github.com/skeet70/latent-image/issues/128)) and renderer ([#176](https://github.com/skeet70/latent-image/issues/176)), not a patch to stock.

## 1. What we take from the reference

The reference is Hasselblad's current touch UI ([video](https://www.youtube.com/watch?v=3SCdkoBd8Fk)). This proposal keeps four of its ideas and replaces only the touch input:

1. **A control screen.** One full screen shows the shooting state as a few large tiles, each tile a setting name over its current value. Opening a tile edits that value in place.
2. **A shallow menu.** The main menu is a grid of large tiles, one per settings group. A tile opens a single-column list, and a list row edits its value. Nothing sits more than two levels below the grid.
3. **Values in place, no confirm step.** A row or tile always shows its current value, and turning a control changes it immediately. Leaving is the only commit.
4. **Few, large, consistent elements.** Dark background, two type sizes, one accent for focus, the same layout on every page.

What does not carry over: swipe, tap and pinch, and anything that assumes a pointer can reach any element directly. The X-M1 reaches elements by moving focus, so focus order becomes part of the design.

## 2. The X-M1's controls

From the [physical input map](input-map-150.md#4-code-to-control-map-and-firmware-comparison), hardware-observed on X-M1 1.50:

| Control | Kind | Firmware name |
| --- | --- | --- |
| MENU/OK | button, hold reported | `KEY_OK` |
| UP / DOWN / LEFT / RIGHT | buttons | `KEY_UP` … `KEY_RIGHT` |
| DISP/BACK | button | `KEY_DISPBACK` |
| Q | button | `KEY_Q` |
| Fn | button | `KEY_FUNCTION` |
| PLAY | button | `KEY_PLAY` |
| MOVIE | button | `KEY_MOVIE_REC` |
| Sub-command dial | detented rotation plus push | `KEY_CMDL_LEFT/RIGHT`, `KEY_CMDL_PUSH` |
| Main command dial | detented rotation, no push | `KEY_DIAL_UP/DOWN` |
| Shutter | half and full press | `KEY_S1`, `KEY_S2` |
| Mode dial | 12 detents | `KEY_AUTO_MODE` … `KEY_SR_AUTO_MODE` |

The UI layer is a 720 × 480, 32-bit plane ([display target design](display-render-target-design.md)). Stock menu text uses a 30 × 36 px glyph em on a 48 px line pitch ([recipe design](recipe-design.md)), so the panel fits at most ten stock rows.

## 3. Screens

| Screen | Opened by | Contents |
| --- | --- | --- |
| Live view | power on, shutter half-press from anywhere | the image with a minimal overlay: exposure line, battery, shots left |
| Control screen | Q | six tiles in a 3 × 2 grid; a second page for the rest |
| Menu home | MENU/OK in live view | six group tiles per page: Image, Focus, Exposure, Drive, Display, Setup, then Connect, Playback and Custom |
| List | OK on a menu tile | one column of rows, each a name over its current value |
| Value | OK on a list row with more than a few options | the option strip, with the current option centred |

Six tiles per page leaves each tile about 224 × 204 px, enough for a six-character value at 48 px, a third taller than the stock 36 px em.

## 4. Control mapping

| Action | Touch form | X-M1 form |
| --- | --- | --- |
| Move focus between tiles or rows | tap the target | UP/DOWN/LEFT/RIGHT; the sub-command dial steps through the same order |
| Open a tile or row | tap | MENU/OK, or push the sub-command dial |
| Change the focused value | tap, then scroll a wheel | the main command dial, applied at once |
| Next or previous page | swipe sideways | LEFT/RIGHT past the edge tile; the sub-command dial continues onto the next page |
| Back one level | swipe or tap back | DISP/BACK |
| Leave to shooting | tap the image | shutter half-press, at every level |
| Quick settings | swipe down from live view | Q, opening the control screen |

Rules that keep this predictable:

- The main command dial always changes a value and the sub-command dial always moves focus, on every screen. Neither dial navigates on one screen and edits on another.
- Each button does one thing at every level: OK opens, DISP/BACK leaves, Q toggles the control screen, the shutter returns to shooting.
- No long-press meanings. On stock, holding Q at USB attach also triggers its long-press function and persists that setting ([#81](https://github.com/skeet70/latent-image/issues/81)); a held key is too easy to trip.
- Fn and MOVIE keep their assigned functions, and the mode dial keeps its detents.

## 5. Mockups

![Control screen](modern-ui-proposal/control-screen.svg)

![Menu home](modern-ui-proposal/menu-home.svg)

Both are drawn at the panel's 720 × 480. Neither has been rendered on the camera or the emulator.

## 6. How to evaluate it

1. Render both screens with the owned renderer in the emulator, so that type size, contrast and focus outlines are judged on real pixels rather than on the SVGs.
2. Count key presses for common tasks on stock and on this mapping: changing ISO, film simulation, white balance, focus mode, drive mode and image quality, and formatting a card. Stock counts come from emulator runs, not from the manual.
3. Hand-test the dial rules on the camera once a candidate exists: is the split between the main dial (values) and the sub-command dial (focus) learnable, and does anything trip by accident?

## 7. Feasibility and open questions

- The owned menu engine already owns dispatch and value handling for the stock tree ([#128](https://github.com/skeet70/latent-image/issues/128)), and setting values live in the settings service ([#127](https://github.com/skeet70/latent-image/issues/127)). This UI is a new presentation over the same settings, so it needs a layout and focus model, not new setting semantics.
- Larger type needs glyphs at 48 px that we can redistribute: either scaled stock glyphs, which would have to stay private, or an open font rasterized at build time.
- Groupings: which stock items go under which tile, and what the six control-screen tiles are by default. A first cut is ISO, shutter, aperture, exposure compensation, white balance and film simulation, with focus mode, drive, image quality and dynamic range on page two.
- Modes where the camera picks values (AUTO, SR+, SP) need read-only tiles. Whether they show the chosen value or a mode badge is open.
