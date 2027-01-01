# Intended differences from stock, X-M1 1.50

Where owned code behaves differently from stock on purpose. A unit adds its row when it settles the difference, with the case, both behaviors and what someone could notice. Corrections with longer contracts stay where they are: [the measurement and saclac corrections](../spec/11-incremental-firmware-replacement.md#compatibility-and-redesign) and [the general heap](../reports/general-heap-cutover.md#declared-corrections-and-caller-evidence).

**State:** *decided*, *written* (code and host comparison), *image* (in a staged image), *body* (ran on a camera). A state says nothing about whether the case itself ever occurred.

## What the owner can notice

| Case | Stock | Ours | State |
| --- | --- | --- | --- |
| The sensor's supply is switched on without a clock | goes on: second supply on, reset let go, the readout begins | the second supply and the reset stay low, the whole off list follows, and nobody is told that the sensor is on; live view stays dark | host only, no image yet |
| The block at `0xfff11000` does not come out of its reset after a change of the readout | Task 47 waits forever (`0xee8e88`) | the wait ends after 100 ms, is counted at `0x0169b3b4`, and the readout goes on | compared with stock's code on the host; how long a reset takes on a body is not known |
| The first task cannot be created | goes on, and the camera stays dark without a sign | lamp blinks 8 until the switch stays off, then power off (`loader_start`, `record_failure`) | written |
| Core 1 does not finish its boot record | waits forever | after 2 s the lamp blinks 5 (`record_failure`) | image |
| Core 1 does not come to the loaders' meeting | waits forever | after 10 s the lamp blinks 6, or 7 if core 1 has faulted (`loader_start`) | written |
| A file with that name exists, in any spelling the card's format treats as equal | overwrites it | the picture takes the next free number, and the old file stays (`card_create`, `next_name`) | image |
| RAW with JPEG, and one of the two names is taken | opens each file by itself, so it overwrites or damages the taken one | both files take the next number (`card_create`) | image |
| No picture name is free | finds out after the shot | refuses the shot before it is taken, with stock's own message FRAME NO. FULL | image |
| A save is cancelled while the file machine is idle | deletes the last finished file | deletes only the file the cancelled request created | written |
| A write to the card would damage the root folder | the camera loops forever | the write reports an error and is counted, and the camera goes on (`card_host`) | image |
| A write to the card fails four times, and the card then answers ready | counts as good | an error, which the caller learns | image |
| The card reports an error only after the data of a write | not noticed: the answer to the command comes before the data | the card is asked once more after the data, and an error repeats the write | image |
| A write to the card makes no progress | up to four tries of 20 s each | two tries, each ends after 2 s without progress and at the latest after 20 s | image |
| An operation fails while a shot is developed (`0xe93d0c`, a status other than 1) | withholds the step's mark, and what waits for it waits forever | the operation counts as failed, and what needs it is passed over, so the picture ends. A file that does not depend on it is still saved; a save that cannot run counts as begun and ended (record `+0x3a8`, `+0x3a9`). A cancelled operation and the end notice `0xac27` are as in stock (`develop`, DEV1) | written |
| The card needs a check when a developed picture is to be saved (client status 15) | has no such status | reports `0x173`, returns -5 and sets the status word `0x154d970` to 3 (`develop`, DEV1) | written |
| The red-eye search, its correction or its JPEG fails | keeps the corrected picture's route whatever its steps gave (conditions `0x0d`, `0x0e`, set at `0xe804c0`) | takes the plain picture's route: the picture is saved without the correction (`develop_settings`) | written |
| The exposure or the dark frame of a series fails | waits for its end mark (conditions `0x1c`, `0x1d`, `0x32`, marks `0xd4` to `0xd6`) | a failed one counts as over, and what follows the series still runs (`develop_settings`) | written |
| A card command still fails after the last try, and the card is ready again | reports success | reports the failure (`file_backend`) | image |
| The card never becomes ready after a failed command | polls on | gives up and reports it (`file_backend`) | image |
| The display's clock does not answer at the start | waits forever with a dark screen and no sign | after 100 ms the camera stops: the screen stays dark and the lamp blinks panic unit `0x32`, about two seconds after switching on (`clocks`) | written |
| The ADC finishes no first round at the start | waits forever with a dark screen and no sign | after 100 ms the camera stops: the screen stays dark and the lamp blinks panic unit `0x33`, about two seconds after switching on (`adc`) | written |
| The sensor's clock is not ready | waits forever, with interrupts masked | after 100 ms the request is taken back and -255 is returned and counted (`clocks`). Stock's sensor code still drops that answer and goes on; once it is owned: no sensor start, one error, no shot | written |
| Zoomed picture, last move to the photo's edge | up to 88 pixels in one move | stops at the edge; every move is at most 64 | written |
| Erased pictures on the upload-mark list | taken off the list | the list is not touched. Back on stock it can name pictures that are gone | written |
| IMAGE SEARCH, or PHOTOBOOK ASSIST with SELECT BY IMAGE SEARCH | searches the pictures | shows stock's "SEARCH ERROR" and returns to the photo (`closed_requests`) | image |
| WIRELESS TRANSFER, all three rows | connects to a phone | shows stock's "CONNECTION LOST" and returns to the photo (`closed_requests`) | image |
| HDMI at 480 lines | canvas 640 wide | canvas 720 wide, so no column of our screen is cut | written |
| A clip reaches its time limit | its own limit | ends at 7,198 s (`movie`) | written |
| The owner changes a setting | saved in internal memory at power-off | written to the card 2 s later, 10 s for dials (`settings_keeper`) | written |
| The camera starts with another card, without one, or with one another camera wrote | keeps his settings | starts with the settings the stock firmware saved last; the screen says that settings are not kept | written |
| Core 0 faults, or stops for good | the pins stay as they were, so a shutter motor can stay under current | motors, drive B, curtain outputs, charger, flash trigger and lens supply go to their idle level first, then the lamp (`idle-park`) | image |
| Core 0 waits 200 ms for a kernel lock | waits on, the motors as they were | sets both shutter motors to their idle level and waits on (`idle-park`) | image |
| A fault, or Root's panic with interrupts masked, while an output is armed | the pins stay as they were | outputs low, all pads and the power hold released, so the camera switches off without a report. If a supply keeps it on, the lamp names the cause (fault path, which excludes `idle-park`) | image |
| A switch-off does not end | the camera stays on, dark and without a sign | 2 s after the hold's release, or 15 s after the last part's answer, the outputs go idle, the lamp says so and names the parts that answered, and core 0 parks. A part that never answers is reported too. Only a file task that never answers gives no sign, as in stock, so that no card write is cut | written; OFF1's image counts the 15 s from the start of the switch-off, and the 2 s only if the hold has read 1 before in that boot |
| A shutter motor runs longer than its limit in a shot | runs until its own timeout, or forever if that is lost | the camera switches off. The limit is not measured yet (SHOT0) | written |
| A movement of the lens (focus, aperture, start) does not end within 3 seconds | waits for pin 0.7 without a limit; the lens keeps its supply | core 0's tick cuts the lens's supply (deadline word `0x40b20fc4`), the asker is released 200 ms later, and the lens does not move again until the next start. The camera stays on (`lens_control`) | written |
| The fault path has cut the lens's supply after a missed deadline, and someone asks for an attach | switches the supply on again | the lens counts as taken off until the next start: no supply, the attach gets -10, and a lens put on again is not noticed (`lens_watch`) | written |
| A lens whose tables give no range of travel | is driven to focus | gets no focus drive; the asker is called back at once (`lens_control`) | written |
| A focus target outside the lens's own travel | is sent as it is, and place plus distance wraps on 16 bits | goes to the nearer end of the travel, the outermost of the two ranges stock's `0x74b05c` gives with margins (`lens_control`) | written |
| The switch is turned off on the external supply | sleeps, and keeps the power hold | the switch always leads to off | decided |
| A device does not answer its reset within the limit | waits forever | the device is lost until the next start | written for the four resets of development (`develop`, 1,000,000 polls), decided for the others |
| A service refuses an operation of development, or its configuration is invalid | the task stops for good | the operation never starts and ends as cancelled (`develop`: still processor, warp engine, motion search) | written |
| The output of a raw frame or of the finished picture does not start or never answers, or a frame fails (`0x3f0a`), in Tasks 47 and 48 | ignores the failed start, and waits forever; no capture state handles `0x3f0a` | one limit for each unit: requested exposure, readout and a stated margin. Then, or at a failed start, it stops its outputs, reports one error and is ready again, without a second try. What follows for the picture is in the next row. Shutter motors and curtain follow SHOT0 | decided |
| Full press with the dial at Portrait, Landscape, Sport, SP or Adv. | takes the scene's picture | refuses it with `0x838` (`picture_sequence`); the screen is to say that the position is not in this version (UiZero, not in an image yet) | written |
| Full press before the half press has measured | taken at once, the exposure waits for the measurement | held back until the half press has ended, then taken; the exposure begins about 1 ms later. If the half press does not end within 5 s, the press is refused (`picture_sequence`) | written |
| Full press when the owned Root does not take the picture: too long for a frame, flash may fire, not in its table | exposes | refuses it with `0x838`; the camera stays ready and the next press is asked anew (`picture_sequence`) | written |
| A picture or its file never comes | the task waits for good, and the switch does not work | the picture is told as lost (`0x906`) after its limit, 5 s for the raw frame and 16 s for the file, once no other picture can still be saved; the switch works (`picture_sequence`) | written |
| SR+, handheld, in low light, when the scene recognition asks for "digital shake reduction" (`0xdd9098`, `0x7393a8`) | takes several exposures and combines them into one picture | takes one ordinary picture, with more noise or blur. The owner can overrule this | planned |
| No raw frame comes after the press | the picture never ends, and the switch does not turn the camera off | after a limit the picture ends without a file. If the unit answers -1, nothing has moved and the next shot is allowed. At -2 or without an answer the shutter's position is unknown: further shots are refused until the next start, and the screen asks for a restart and names the battery (`picture_sequence`) | decided |
| Live view does not come back after a shot | waits forever | the file is still saved, then further shots are refused until the next start, with the same notice | decided |
| The still processor, the card or the media task (free space) never answers a shot | waits forever | after a limit the picture ends, and further shots are refused until the next start. A file may be incomplete; it is not deleted | decided |
| The switch is turned off after a picture that did not end | the camera does not go off | it goes off, without stopping live view first (`picture_watch`) | written |
| The JPEG decoder, the warp, copy or resample engine or the still processor did not come back from a reset | the next picture may wait forever | every full press is refused until the next start, and the screen asks for a restart (`picture_watch`) | written |
| A message of the recording task cannot be posted | Task 3 loops at `0xdcb6b4` and holds every task below it | the picture ends, and further shots are refused until the next start | decided |
| The capture unit reports that an exposure never started | no such report exists | the picture ends with a notice, and the next one is allowed once live view runs | decided |
| The still processor never answers | waits forever | the picture ends without a file, further shots are refused, and the screen asks for a restart | decided |
| A shutter motor is still commanded to run when the image unit is about to start again | starts it, which clears the command and leaves the pins | waits up to 450 ms from the run's start, then never starts it, and the outputs go off | written |
| A clip's file time | 22 seconds or more too late, because leap seconds are counted | without leap seconds (`movie`) | written |
| Focus mode TRACKING, or face detection on with a face in live view | asks Task 65 to follow the subject (`0x5100`) | never asks. Task 65 does not run, and in TRACKING nothing follows the subject. The list of faces and every message to Task 43 stay the same | decided: not in 0.1 |
| Live view in P, S, A and M | stock's overlay, which DISP/BACK changes | our overlay, one layout (`ui_interface`) | image |
| Q is pressed | stock's Quick Menu | our Control Screen | image |
| An arrow key is pressed in live view | opens one of stock's menus (white balance, drive and others) | does what the owner's list says | image |
| MENU/OK in live view | opens the menu | UI1: a short press does nothing. Later: eight groups with lists (`ui_interface`). In both, holding it opens stock's menu, until formatting is ours | image |
| The mode dial stands on Portrait, Landscape, Sport, SP or Adv. | shoots with the scene's program | shows "Not in this version", and no half press is passed on. In UI1, AUTO, SR+ and C keep stock's screens | image |
| A burst drive or another value that 0.1 leaves out is stored | uses it | the default takes its place when live view opens | image |
| The aperture without a lens | F0 or F--- | a dash | image |
| White balance FINE | called FINE | called DAYLIGHT, the same setting | image |
| A fault or a warning in live view | small signs and texts | one banner that says what is wrong and what to do (`ui_interface`) | image |
| A picture, or one of its files, is not on the card | shows no sign | JPEG NOT SAVED, RAW NOT SAVED or PICTURE LOST, until a key or a half press (`ui_screens`) | written, seen in the emulator |
| The camera takes no further picture because its room for unsaved ones is full | shows its waiting sign | SAVING stands in place of the count (`ui_screens`), while `picture_sequence` says at `0x40f9c728` that a press would be refused | written |
| DISP/BACK in live view | asks for one of stock's displays | goes on at once: values, values with guidelines, focus frame alone (`ui_screens`) | written, seen in the emulator |
| One of our own tasks reports a fault | no such report | a red banner, and the shutter is held (`ui_screens`) | written, seen in the emulator |
| The date screen | the same screen | the same; the year stays when the month goes from December to January. Setting the clock needs CLOCK1 (`ui_screens`) | written, seen in the emulator |
| The camera needs a restart | has no such screen | every control but the power switch is locked, and the screen asks for it (`ui_interface`) | written |
| The self-timer runs | shows a large number | its own countdown, and BACK stops it (`ui_interface`) | image |
| AUTO and SR+ | a sign for the recognized scene | no such sign (`ui_interface`) | image |
| The mode dial stands on C | one set of settings | up to seven, chosen with the main dial (`ui_interface`) | written |
| Fn | does what the owner has assigned | opens ISO (`ui_interface`) | image |
| Custom white balance | stock's pages, and the result is kept | own pages with stock's measurement. The result is gone after switching off (`ui_interface`) | image |
| Manual focus | the distance bar | its own bar and frame. Seen only without a lens (`ui_interface`) | image |
| The magnifier in live view | ends with a push of the sub-dial | ends with any key too (`ui_interface`) | image |
| Playback | stock's marks and layout | own marks, 1, 9 or 100 pictures. Only with the owned player (`ui_interface`) | written |
| A picture is erased | stock's menu | a question with KEEP chosen first (`ui_interface`) | written |
| A setting that the card does not keep | no sign | "NOT SAVED" in live view, and the reason in the Control Screen | image |
| A television never ends the read of a capability block | waits until the cable is out | gives it up after 100 polls, 1.2 s (`cold-television`) | written |
| A key or another operation asks for its sound | plays it, if its volume is on | stays silent (`cold-key-sounds`) | written |
| A clip, a track or a stream asks for its sound | plays it | stays silent; a stream's user gets "ready" and "stopped", never "played" (`cold-silent-sound`, placed only with the movie unit) | written |
| The television is connected | gets picture and sound | gets no sound (`cold-television`) | written |
| The clock chip gives no usable date at a reading | sets it to the start of 2000 at once | sets it only after three lost readings in a row, only when there was no good date since the start, and once (`cold-calendar`) | written |

## What only another part of the firmware can notice

| Case | Stock | Ours | State |
| --- | --- | --- | --- |
| Message `0x3c10` with configuration byte `0xa8` bit 7 set and an address in request word `0xd8` | writes a diagnostic record there (`0xfe1fac` to `0xfe3cac`, 7,408 B). Body B has 0 in the byte | has no code for it; the closing trace call stays | decided |
| Messages `0x3c02` and `0x3c10`: a 32-bit division by 0 | stops the camera (`svc 0x1010` at `0x4360c`, then an endless loop) | goes on with the largest number, or with the ramp's start. Only made-up settings reach it | written |
| Message `0x3c02`: another readout (`0xf66bec`) and the choice at `0xf79f10` | has code for both; no option gives readout 21, and `0xf7396c` always answers 0 | has no code for them | written |
| A bracket of more than three shots (`0x3c02`, `0x3c10`) | would write past its three records | follows three | written |
| Sensor's clocks: the AV clock is not ready | selects the divider and opens the sensor's gate all the same (`0xef3130`) | does neither; the start answers `0x86` | compared on the host |
| Sensor's supply: a request in the middle of a switch | runs a second list beside the first, so the pins of both mix | waits until the switch has ended, then runs whole; the last request counts | host only, no image yet |
| Sensor's supply: on or off for what is so already | decides by the read-back of pin 5.7; the cleaning's switch does not ask and drives all steps again | decides by its own state, drives nothing, and counts a pin that does not agree | host only, no image yet |
| Sensor's supply: "is it on?" (`0x1003020`) during a switch | reads the pin: 0 up to the first step of on, 1 up to the last 2 ms of off | answers for the end of what runs and waits, so that an on during an off is asked for | host only, no image yet |
| Sensor's supply: a sensor without a clock, whose switch-off finds no place in the timer list | cannot happen, stock goes on without a clock | stays half on and is counted; a later switch to on is not answered, a switch to off works | host only, no image yet |
| Converter `0xfff42000`: a transfer of another kind than 3, or a length or picture address that is negative or not a multiple of 8 | stops for good in one of 32 endless loops | writes nothing, counts it and starts nothing until the next reset; the start answers 1 | host only, no image yet |
| Converter: the other user does not give it back | waits without end (`0x724b68`, semaphore 42) | waits 10 s, counts it and goes on without asking for the clock, as stock does after any other refusal of the kernel | host only, no image yet |
| Development's register drivers (`0xfff30000`, `0xfff38000`, `0xfff40000`): a value too large for its field | stops for good (`0x6742cc`, `0x688e7c`, `0x68b674`) | writes nothing of the request, counts it and answers 1; development does not look at the answer yet, it is to end the picture as failed | host only, no image yet |
| The same drivers: the picture's centre (`0xfff41004`, `0xfff44730`) | six bits between the two values come from the stack | they are 0 | host only, no image yet |
| The panel goes to a state for which stock has no list of steps (21 of 196 pairs, from or to its alternate states 6 and 7) | copies steps past its block without an end (`0x6d3d24`) | reports an error and stays in its state (`panel_task`) | written |
| Image format 13 while the light is set | stops for good in the task (`0x6d3c20`) | leaves the light as it is (`panel_task`) | written |
| The three colour bytes the panel's steps copy to the stack (`0x6d0ea0`) | are read and left | are not read (`panel_task`) | written |
| `0x96bd94` in the panel's block | 0 | the state the running list leads to (`panel_task`) | written |
| The word after the configuration in the message `0x3800` (`0x6d22f0`) | whatever was on the stack | 0 (`output_task`) | written |
| Colour correction (`0xf55aec`, also called by `0x3d01`) for cells more than 2.5 stops above the scene's level | reads on behind its table of tones (`0xf5b220`, 4,096 entries) up to 4.1 stops: two other tables, then other data and code | keeps the last tone. The count of coloured cells it keeps can differ. The corrected level is the same as stock's on Body B's settings in all 6,309 pairs of a sweep over 0 to 7 stops | written |
| A task's queue n is deleted (`0x4d654`) | also clears the settings of event flag n-1, for example task 7's when queue 8 goes and task 40's when queue 41 goes | the flag stays usable (`loader_services`). After the deletes of queues 8 and 41 at the switch-off nothing touched the two flags in the recorded runs | written |
| A mailbox is created | creates it | halts with panic unit `0x27`. No caller was found | written |
| A word-aligned copy with both addresses below `0x40000000`: 8 to 1,024 bytes in image 4, 4 bytes or more in the loaders | loads and stores halfwords (image 4) or bytes (loaders) | loads and stores words (`runtime_helpers`) | image |
| An unsigned number is written as decimal digits | pads the whole width, then writes the digits over it | stores each digit and pad once, from the end (`runtime_helpers`) | image |
| A picture is erased | the search part is also asked to update its list | that request is refused and counted; the erase itself is unchanged (`closed_requests`) | image |
| A service command arrives over USB (configuration `+0x80`, 66 to 73) | runs the service function | the settings byte is stored, the function is refused with -255 and counted (`closed_requests`) | image |
| A computer deletes a file or formats the card over USB | deletes, unless the file or the card is write-protected (`0xd8bf1c`); formats (`0xd86b10`) | every delete gets stock's answer for a write-protected card, formatting is not supported (`usb`) | written |
| The kernel refuses a message or a flag signal of the image task's callbacks | loses it without a sign | loses it too, and counts it with the first one's header at `0xbf19f8` (Root) | image |
| Live view starts or stops (`0x3f26`, `0x3f27`) | sends the message | first marks the shutter's motors as watched for 3 s and keeps the position inputs at `0xbf19b4` (Root) | image |
| The settings task starts | takes its first message at once | first waits for the settings on the card, 1 s at most (`settings_unit`) | written |
| The start-up image loader gets no answer | waits forever | after 30 s Task 59 parks and the start does not finish | image |
| A display register is not ready when a capture is reset | waits forever | goes on after 0.5 s and counts it in the journal (`display_scanout`) | image |
| The panel does not acknowledge a frame | stock only writes that register | the frame goes to stock's renderer | image |
| The tick timer stands still in a short delay | waits forever | stops with panic unit `0x25`, line 1000 (PL2a) | image |
| A log name shorter than 8 characters (`0x42188`) | stores the stack bytes behind it | stores zeros | written |
| The log is off (`0x41a34`) | copies a record over the header | does nothing | written |
| An interface table of another version, or no tick at the first wait | hangs later without a sign | stops with a numbered panic (`time_services`, `startup_dispatch`) | image |
| A task's first delay while another task waits | the delay can end at once | the delay lasts its time (`time_services`) | written |
| A timer entry that has already run is removed again | disturbs another entry | does nothing (K1) | body |
| Task creation or deletion for slot 0, a slot above 120, a priority outside 1 to 16 or a size above `0xfffffffc` | returns 0 | returns -18 (KD2; core 1's kernel since KD3a) | image |
| A cyclic handler with a number outside 1 to 64 is created or deleted | indexes outside its table | create returns -18, delete 0; nothing is written (`rtos_cyclic`) | image |
| A semaphore with a number outside its table is created or deleted | indexes outside the table | refused as an invalid number (`rtos_semaphore`) | image |
| A task waits for a held kernel lock | the lock word holds 1 | it holds the waiter's return address (core 1 since KD3b) | image |
| A nested interrupt or a task switch ends | the status word's abort mask stays as it is | the exit clears it (`rtos_scheduler`; the interrupt exit with KD4c) | image; KD4c written |
| An interrupt line with a negative number | addresses outside table and controller | returns -1 (`rtos_irq_control`) | image |
| The interrupt mask is restored with I and F moving in opposite directions | one write | up to two; the end state is equal (`rtos_irq_control`) | image |
| A fast interrupt arrives | pushes on its own stack | takes the lamp code's stack first (KD4c) | written |
| Where core 0's exceptions put their stacks | interrupts 4 KB from `0x70001000`; abort and undefined 512 B each below `0x70000c00` | interrupts 6 KB from `0x70000800`; abort and undefined 1 KB each below it, in the boot record's old stack (`loader_start`) | written |
| Core 1's vectors cannot be switched | the call for it stops forever | the journal says "core 1 not switched" and the camera goes on (KD4c) | written |
| A clock number above 9, or an AV user above 1 | writes past its tables | the clock number returns -30, the AV user stops with panic unit `0x32` (`clocks`) | written |
| The tick's timer stands still while a clock or the ADC is waited for | waits forever | the wait ends after 1,000 equal readings (`bounded_wait`) | written |
| Message `0x3d00`: a start with 12 or more history slots | writes past the planes | writes only the planes (`frame_measurement`). Recorded value: 2 | written |
| Message `0x3d00`: more than 10 selected areas | reads past the table | uses 10 | written |
| Message `0x3d00`: a repeat before any start | copies from address 0 | copies nothing | written |
| Message `0x3d00`: answer bytes `+0x3a`, `+0x40`, `+0x48`, and the debug copies of `0x3d00` and `0x3d02` | answer bytes keep what was there; copies are written | answer bytes are 0; copies are not made. No reader was found that runs | written |
| Message `0x3d01`: configuration `0xe8` bits 3 and 11, the text dump and two log lines | written to the log when the bits are set | never written (`frame_measurement`) | written |
| Message `0x3c0c`: configuration `0x11400` bits 1 and 2 | bit 1 writes the detector's status on the screen; bit 2 finds the brighter rows by 16-bit levels instead of the sums. Body B has 1 in the byte | neither bit is read (`calculation_messages`) | written |
| Message `0x3c0e`: configuration `0xa8` bit 7 | writes a diagnostic record (`0xfb22e0` to `0xfb2358`). Body B has 0 in the byte | has no code for it (`calculation_messages`) | written |
| Message `0x3c00`, the evaluation at the half press: a grid other than 16 by 16 | is followed | 16 by 16 is always taken. No recorded call and no call of Root's sends another | written |
| Message `0x3c00`: more than 10 faces | reads and writes past its tables | takes 10 | written |
| Message `0x3c00`: a divisor wraps to 0 | divides by 0 | divides by 1 | written |
| The image input block does not end its reset, or a channel of it does not stop | waits forever | after 100 ms the wait ends, -255 is returned and counted, and the channel is given back (`image_input`). Stock's caller of the reset still drops that answer | written |
| A request to the image input block has one field out of range | writes the registers before that field, then refuses with -30 | refuses with -30 and writes nothing (`image_input`) | written |
| The interrupt of an image input channel cannot be attached | the channel counts as started, so every later start is refused | the start fails with -255 and can be tried again (`image_input`) | written |
| The USB service command `0xdc0e08` reads a sensor register back | returns the register | returns zeros and -30 (`image_input`) | written |
| Bits 1 to 31 of `0xfff1035c` when a raw frame's channel is set up | whatever the stack held: `0x662f90` at the channel's start, the channel's handle at a new address | always `0x662f90` (`image_input`). Zero comes later as a change of its own | written |
| The image input block refuses a request | writes a log line | counts it in its telemetry (`image_input`) | written |
| A channel of the statistics block `0xfff18000`, or the whole block, does not come to rest after a stop (`0x67ba44`, `0x676344`) | waits forever | after 100 ms the stop goes on as stock does after its wait, returns -255 and counts the lost wait (`image_statistics`) | written |
| A statistics channel keeps its end mark (`+0x8f4`, `+0x9f4`) in the interrupt | `0x67bfdc` waits forever inside the interrupt | after 10 ms for each channel the interrupt goes on, tells the callers and counts the lost wait (`image_statistics`) | written |
| The statistics interrupt cannot be attached at a channel's start | the channel stays marked as started and keeps its caller | the channel is free again and has no caller; the result is stock's -255 (`image_statistics`) | written |
| A setting of the statistics block is refused | the registers before the bad field are written | nothing is written; only the two tables of ten windows (`0x6771b0`, `0x678f60`) are written up to the bad entry, as in stock (`image_statistics`) | written |
| Bits 1 to 31 of the statistics block's `+0x000`, `+0x880` and `+0x980` at its stop | whatever the stack held (0 in the emulator's runs) | 0 (`image_statistics`) | written |
| The statistics block refuses a request, or gets one from a foreign session | writes a log line | counts a refused request in its telemetry; writes nothing for a foreign session, which both let pass (`image_statistics`) | written |
| The level block `0xfff28000` does not take a reset (`0x685100`) | waits forever for bit 28 of its control register | after 100 ms the reset returns -255 and counts the lost wait (`image_levels`) | written |
| An output channel (`0xfff12000`, `0xfff13000`) does not come to rest after a reset (`0x673f1c`, `0x671cc0`) | waits forever for bit 0 of its control register | after 100 ms the reset goes on as stock does after its wait, returns -255 and counts the lost wait (`image_outputs`) | written |
| A pipeline output is to start, and one step before the start is refused: raw frame (`0xedb630`), exposure statistics (`0xed9f54`, `0xee39c4`), display pair (`0xed9040`) | starts the raw frame and the statistics anyway and reports success. For the display pair it reports only a refused start, and the first picture runs on when the second is refused | does not issue the start, gives back what was claimed and answers `PipelineRefused`; the next start succeeds (`profile_geometry`). The refusals are software states: a handle or lock held by someone else. None has been seen on a camera | written |
| A register of the image input, statistics, level or output blocks is changed in part while another task or an interrupt changes it too | has room between the read and the write, so the later write undoes the other's change. No collision was seen | reads, changes and writes in one critical section (`image_input`, `image_statistics`, `image_levels`, `image_outputs`) | written |
| The pulse unit `0xfffa9000` is asked for an inverted output, a group of channels, or a wave of another form than stock's one caller builds | carries it out | answers -30, writes nothing and counts it (`timer_channels`). No live caller asks for it | compared on the host; in the emulator two photos with a lens, playback and switch-off are equal |
| A channel of the pulse unit or the periodic timers is stopped on one core while the other core releases it and gives it to a new owner, who starts it | marks the channel as at rest at the end of the stop (`0x652b90`, `0x655fe8`), so the new owner's stop is refused with -11 and the timer runs on | the new owner keeps the channel and can stop it (`timer_channels`) | forced on the host, not seen in a run |
| Eight settings of the level block that stock's own questions never ask for (`0x685a84`, `0x68604c`, `0x686308`, `0x686904`, `0x6873b8`, `0x687474`, `0x68752c`, `0x6879a8`) | carries them out. No caller reaches them | refuses them with -30, counts them and writes nothing | written |
| A command to the sensor whose link never ends | waits without a limit | ends after 100 ms with `0x86` and counts it; the next transfer ends the old one. The limit is not measured on a camera | written |
| A setting at Task 47's routes that the block does not take (frame period, routing, picture format, bit 4 of the format) | answers `0x86` and writes what the stack held, or 0 | answers `0x86`, counts it and writes nothing | written |
| A list of 0 or of more than 512 commands to the sensor | is sent in the form of the last list. Stock's list holds 512 | is refused with `0x86` and counted, and nothing is sent | written |
| A register of the sensor is read back | done for a USB service command (`0xdc0e08`) | refused with `0x86` and counted; the service command is left out | written |
| The session of the image input block at Task 47's routes | taken and given back around each route; a held session is only logged | not taken | written |
| Two routes ask whether the planes are on | reads all five registers of a plane | reads the one that holds the answer | written |
| The copy engine of development needs a reset | waits for its end in the interrupt | the interrupt masks and drops the line and begins the reset; the next user waits for the end, on its task (`develop`, DEV1) | written |
| Which operations of a picture failed | not kept | one bit per picture and operation in `xm1_pipeline_order_failed`, 201 times 4 words, written under the kernel's lock (`develop`, DEV1) | written |
| The interrupt of an output channel cannot be attached at its start | the channel stays marked as started and keeps its caller | the channel is free again and has no caller; the result is stock's -255 (`image_outputs`) | written |
| A request names an output channel other than 0 or 1 | stores in the page of that number, outside the block | is refused with -30, and nothing is written (`image_outputs`) | written |
| The last operation in the session records of the statistics, level and output blocks (`0x820f44`, `0x820f8c`, `0x820f34`) | every request writes its number there | only taking and giving back a session write it. Only stock's log reads it | written |
| The level or output block refuses a request, or gets one from a foreign session | writes a log line | counts a refused request; writes nothing for a foreign session, which both let pass (`image_levels`, `image_outputs`) | written |
| The lens link: a port, timer or transfer is refused | writes a log line, and the request never ends | the request ends with a failure and the link closes (`lens_link`) | written |
| The lens link fails and setting `0x4051` is 1 | blinks the lamp at `0xfff893c0` forever inside an interrupt | reports the failure, whatever the setting holds (`lens_link`) | written |
| More commands to the lens than the 16 places of its reply queue or the 18 of the queue to it | are sent; later replies go to the wrong callers, or the ones too many are lost and their asker waits for good | are refused whole with status 1 (`lens_link`) | written |
| The lens replies when no command waits | is answered from a record on the stack that was never filled | is ignored (`lens_link`) | written |
| A page for the lens is asked for while another is on its way | is built at once, over a word that may still be sent | is built when it is sent (`lens_link`) | written |
| A page for the lens is longer than the 2,080-byte buffers | writes past them | is refused (`lens_link`) | written |
| The receive channel of a DMA exchange on a serial port does not start (`0x64c61c`) | waits for it, then returns success | the transmit channel stops and an error is returned (`serial_port`) | written |
| The DMA end functions of serial ports 0, 1 and 3 | exist; the ports' descriptors have no DMA | gone (`serial_port`) | written |
| The lens link's log lines | written | never written (`lens_link`) | written |
| A lens reports a page count outside 4 to 128 | takes any count; from 129 pages on it writes past the settings bank | takes the default profile (`lens_data`) | written |
| A lens never ends its identification | asks every 10 ticks for good (`0x6c0690`) | takes the default profile after 10 seconds (`lens_data`) | written |
| The lens watch does not confirm the pause within 5,000 ticks | sleeps without a limit (`0x6c0750`) | ends the load with the default profile (`lens_data`) | written |
| The late answer to a lens page that was given up | counts as the first answer of the next load | is forgotten (`lens_data`) | written |
| A profile read from the lens (request `0x7401`) | is kept in the flash memory at power-off (`0xec2d18`, `0xec4618`) | is not kept; the request is answered with success. A lens that stock never kept is read again after each start (`lens_data`) | written |
| Requests of the lens service: `0x7400` with a purpose other than 0, `0x7403` to `0x7405` | are carried out | are refused (`lens_data`) | written |
| The lens profile load's log lines | written | never written (`lens_data`) | written |
| A request to the lens whose message cannot be posted | writes a log line, and the caller waits for good | ends with status 1 at its caller (`lens_requests`) | written |
| The requests `0x7241` and `0x7242` (`0x6bb050`, `0x6bafa0`) | are sent | are never sent and end with status 1; `0x96b04c` and `0x96b050` count them and hold the last caller's task (`lens_requests`) | written |
| `0x96b054` and `0x96b056` | unused | count the focus drives (`0x721d`) and aperture drives (`0x7222`) sent (`lens_requests`) | written |
| The lens link's answer to an order or a question does not come | waits without a limit (`0x76a734`) | after 5,000 ticks the movement ends like a failed one (`lens_control`) | written |
| A movement of the lens is ordered while pin 0.7 still belongs to the one before | takes the pin from the first, whose asker is never called | waits until the first has ended; if that one misses its deadline, the second is not sent (`lens_control`) | written |
| The lens starts anew | leaves out the place kept for the same lens while the load test is set (`0x742054`), and writes log lines | goes to the kept place, writes no log lines, and closes the deadlines of the movements before it; their askers are not called, as in stock (`lens_control`) | written |
| The wait for pin 0.7 is over at once | calls the asker back and drives all the same | ends the movement, and no drive goes out (`lens_control`) | written |
| An aperture drive fails while the focus moves | gives up pin 0.7 (`0x76a910`), and the end of the focus drive is never reported | leaves the pin to the focus (`lens_control`) | written |
| Two focus drives nothing in the camera orders (`0x76c8f4`, `0x76ca68`) | drive the lens | only call the asker back (`lens_control`) | written |
| The lens's test target from setting `0xa8` bit 5 (`0x772a8c`), the load test's hooks (`0x742064`, `0x76c428`), its log lines, and the refusal of calls from other tasks | exist | do not exist (`lens_control`) | written |
| A lens order fails | has a word for each kind of order | keeps one word, `0x95b35c` (`lens_control`) | written |
| A lens request ends | counts in three words what it waited for (`0x942b50`, `0x942b54`, `0x942b58`); nothing of stock's reads them | does not count (`lens_control`) | written |
| The start of a lens gets stock's event `0x53` | goes to a state that behaves like the one before | has one state for both (`lens_control`) | written |
| The wait for the lens's pin is over before a movement's order has gone out (seen when the lens's link closes) | tells the asker that the movement is over, and sends the order all the same | tells the asker, and sends no order (`lens_control`) | written |
| A service command for the lens comes (`0x4215`, `0x4216`, `0x4218` to `0x421a`, `0x421c`, `0x421d`) | carries it out | tells its asker at once that it is over, moves nothing (`lens_control`) | written |
| The lens watch is asked to stop while a first stop is under way (`0x6c20b4`) | calls a stack word its sender never set (`0x6c5a54`) | answers "refused" (`lens_watch`) | written |
| A refused request to suspend or resume the lens watch names no caller | calls address 0 | drops it (`lens_watch`) | written |
| A lens is taken off before anyone has asked whether one is on (`0x6c62a8`) | takes the outputs of all 16 ports away (`0x6568ec`) | does not reset the camera's ports (`lens_watch`). In the emulator, with the lens taken off while its profile is read at the start, stock switches the camera off at 0.257 s; ours stays on and takes the lens when it is put on again | written, seen in the emulator |
| The restricted use of a lens older than the camera (`0x6c4860`, answer `0x1a`) | has the code; byte 3 is 0 in all 15 rows of its table `0x7cafb0`, so it never gets there | the code is left out (`lens_watch`) | written |
| The acknowledgement flags at the start of a DMA exchange on a serial port | carry the bits of a stack word that was never set | hold the flags alone (`serial_port`) | written |
| The green or red light is switched while the witness has the status lamp | stores into the running frame | leaves them alone and counts the change. Stock's green-off at each start, which falls into the frames, is left out (`lamps`) | written |
| A television's capability block has a wrong checksum or length | is used | adds nothing (`cold-television`) | written |
| The date turns over while it is read, or names a day that does not exist | is taken | is read again; such a day is no date for the clock (`cold-calendar`) | written |
| A print order file holds a text that is no date | takes the digits it can read, and leftover memory for the rest | takes the start of 1990 (`cold-calendar`) | written |
| The date is set | writes a line to the text log | writes none (`cold-calendar`) | written |
| The companion chip does not answer a transfer (`0x6a5798`, `0x6a5854`, `0x6a58c4`) | waits forever | after 20 ms the transfer counts as silent and reads 0 (`clock_chip`) | written |
| A field of the companion chip is written (`0x6a59b8`, 35 fields) | writes it | makes nine writes only: set-up after a lost supply, the start's mark, registers `0x68`, `0xf0` and `0xf4`. The others answer 0 and are not made (`clock_chip`); KD1's guard refuses them too | written |
| Fields 0 to 4 of the companion chip are read | sends a write command | reads 0 and sends nothing (`clock_chip`). No caller reads them | written |
| One read of the date from the companion chip gets no answer | waits forever | that read gives stock's default date and counts as a silent transfer (`clock_chip`) | written |
| The clock stands past 2050 | reads as its year | reads as year 51, for which stock's calendar takes the same default (`clock_chip`) | written |
| The camera switches off and item `0x3ba` is not 0 | makes four more writes to the companion chip | leaves them out (`clock_chip`). The item is 0 on Body B | written |
| The light on pin 15.1 is told to blink | its timer changes another light, because `0x828538` names one handler twice | changes pin 15.1 (`lamps`). No caller asks for it | written |
| The crop of a picture is aligned (`0xee71fc`) while the byte at `0x1698b28` is 0 | divides by it, throws the quotient away, and the task stops | does not divide and goes on (`saclac/profile_geometry`). The byte was never 0 in the recorded calls | image |
| The frame length is worked out during the load test (`0x10058ec`, `0x742054`) | has a branch for it | the branch is left out (`exposure`). The load test is a service mode | written |
| The scan rate is worked out while the first configuration word is 0 (`0x1007ce0`) | the division stops the task | gives 0 (`exposure`). No table read so far holds a 0 there | written |
| The gain is worked out for a speed about 17 stops below the base (`0x1006360`) | takes the logarithm of a value from its stack | takes a defined value (`exposure`). No setting asks for that speed | written |
| Diagnostic values of the exposure calculation (`0x3c01`, `0x3c10`, `0x3c11`) in the block of `0xed800` bytes at `0x5fec35c0` | writes every intermediate value there. The picture output appends the block to the file when configuration byte `0xa8` has bit 7 (`0xe726e4`) | does not write them (`exposure`). Body B has 0 at `0xa8`, so its files never hold the block | written |
| No display buffer has been shown yet (`0x103fd88`) | marks index `0xffff` of a pool of seven, which writes a 6 to `0x187ed14` | writes nothing (`live_view`) | written |
| A sensor mode without a frame time (`0x1005f60` answers `0x85` and stores nothing) | keeps a stack word as the display buffer's frame time | keeps the last frame time (`live_view`) | written |
| The small copies of the live frame, in stills (`0x1031664`) | makes none while the movie size at state `+0x44b4` is 8 to 10, a word nobody sets in stills | looks at that word in movie mode only (`live_view`). The code has no movie mode yet | written |
| Live view's callback `0x1031a88` and its query `0xed95b4` | calls both; the first has no effect, the result of the second is discarded | calls neither (`live_view`) | written |
| Half press with the dial on Sport (`0x4004` with `+0x4545` = 1) | measures in sensor mode 20 or 21, the latter with overlapping frames | refuses, counts it at `0x17030f1`; live view runs on and the sender gets its usual answer. Sensor mode 21 is replaced by 20 wherever live view asks for it (`live_view`) | written |
| The coefficient record of a still picture, words `+0x178` to `+0x188` | keep the values of an earlier picture made from several frames | are 0 (`develop_settings`). Stock reads them only for record kind `0x35`, so not for a still in P, S, A or M | written |
| The journal writes its 8 sectors | in one command through the data port | in 8 commands by DMA through the bounce buffer | image |
| Repeated parameter sets in a clip | counted into the picture's length | not counted (`movie`) | written |
| The sound channel, clock or chip does not answer | waits forever | 5 ms each, 150 ms for a missing interrupt (`movie`) | written |

## Only until a later image

| Case | Stock | Ours | Ends with |
| --- | --- | --- | --- |
| Burst and brackets on the owned Root | taken | refused with `0x838` until machine 18 is owned (`picture_sequence`) | written |
| The camera is to clean its sensor at the switch-off | cleans, and waits for it | Root reports it as done without cleaning, and the switch-off goes on | OFF2 |
| The shutter is pressed all the way | takes the photo | no photo request is sent and Task 43 stops: the picture stands still. In the emulator the camera then did not switch off for at least 8 s | SHOT0 |
| A shot in a mode other than P, S, A or M, a burst, a multiple exposure, a picture made from several frames, one that is not saved, or a service shot | is developed | its conditions are refused, and the picture ends without a file (`develop_settings`) | MODE1 for SR+ and Auto; the others stay closed in 0.1 |
| The photo request differs from the one measured on the body, in a byte that did not vary between shots | sends it | the shot is refused and Root stops (`saclac/peers/shot.rs`) | the image whose request no longer depends on the measured table |
| White balance is set to custom | the choice and its gains are kept | both work while the camera is on; after the next start it has the white balance stored last | their entry in the settings area, before 0.1 |

## Only while images start from the SD card

| Case | Stock | Ours |
| --- | --- | --- |
| A write to internal memory: settings header, calendar, calibration | writes it | refused. The admitted keys are listed with the guards |
| The built-in flash's capacitor | charges when the camera starts | the charge is refused |
| A fault on either core | the reaction depends on the place | both cores stop and the lamp reports it. USB can read the fault's words only while task 100 still runs |
| A core waits longer than about 2 s for a kernel lock | waits without a sign | goes on waiting; the lamp names the lock and its holder |
| Core 1 has no tick for about 2 s | no sign | the lamp says "core 1 stopped" (KD3a) |
