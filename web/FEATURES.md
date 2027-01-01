<!-- SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR) -->
<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# RustyFT8 web UI: features and the tests that cover them

This file lists everything the browser UI does, with links to the browser tests that exercise
each feature. The tests (in [`tests/`](tests/)) run the built UI in headless Chromium against a
fake server ([`mock/station.js`](mock/station.js)) that speaks the real websocket protocol, so
each test drives the UI the way a person would and checks both what the page shows and what it
sent to the server. See [README.md](README.md#tests) for how to run them.

`npm run features` checks that every test is linked here and that every link points at the
right line. CI runs that check, so this file cannot fall behind the tests. After tests move,
`npm run features -- --fix` updates the line numbers.

The server owns all state: the UI sends a command and shows what the next `state` message
says. Most tests therefore check both halves: the command that went out, and the screen after
the fake server answered.

## Logging in

The station asks for its password before showing anything: the server refuses the websocket
without a session. On a new server the first browser to open the page chooses the password
(twice, at least 8 characters); after that every browser logs in with it, and stays logged in
for 30 days. Five wrong passwords from one address and it must wait half a minute. **Log out**
is in the settings menu (☰). If the session ends while the page is open (the password was changed
from another browser), the page goes back to the password screen instead of retrying. A server
without a login (older ones) opens straight away.

- [asks the first browser to choose a password, twice, and then connects](tests/login.spec.js#L13)
- [asks for it, says when it is wrong, and connects with the right one](tests/login.spec.js#L37)
- [after too many wrong passwords it says to wait](tests/login.spec.js#L49)
- [Log out, in the settings menu, goes back to the password screen](tests/login.spec.js#L62)
- [when the session ends elsewhere, the page asks for the password again](tests/login.spec.js#L72)
- [a server without a login opens straight away, with no Log out](tests/login.spec.js#L86)

## Settings menu

**☰** in the header opens the station's settings: everything in the server's `server.toml`, by
section (Station, Radio, Transmit, Decoding and clock, PSKReporter, Web access), and this
device's display settings. Change anything and **Save**: the server checks it all, saves it, and
puts it into effect: a new radio or transmitter connects without a restart, and the status at
the top of the Radio and Transmit sections shows it connecting, working, or the problem (the
server keeps trying). What the server refuses is shown next to the setting, and nothing is
changed; **Discard** puts the form back. Each audio source asks only for what it needs (for a
WebSDR, its address, or just paste the URL of its page, and the dial), and
sound cards are chosen from the ones the server has. The radio's network password is never
shown: only whether it is set, and a new one is sent only when changed. A change that needs a
restart (where the web UI is served) says so. With a login, the web password is changed here,
and Log out is here.

- [the menu shows the server's settings and how the radio is doing](tests/settings.spec.js#L13)
- [a new radio is saved and connected without a restart, its status shown as it goes](tests/settings.spec.js#L28)
- [what the server refuses is shown next to the setting, and nothing changes](tests/settings.spec.js#L50)
- [a radio that cannot be reached shows why, and the server keeps trying](tests/settings.spec.js#L64)
- [each source asks for what it needs](tests/settings.spec.js#L71)
- [the radio's password is never shown, and is sent only when changed](tests/settings.spec.js#L84)
- [a WebSDR is chosen by pasting its page's address](tests/settings.spec.js#L100)
- [a change that needs a restart says so](tests/settings.spec.js#L113)
- [the password can be changed, and Log out is here](tests/settings.spec.js#L123)

## Connection

The header's dot is green when connected and red when not. The status text next to it reads
"connecting…", then "connected, waiting for audio", then the waterfall row rate. After a
dropped connection the UI reconnects with backoff (1 s, doubling, at most 10 s). The server
replays recent decodes when the UI reconnects, and the UI doesn't show them twice. A command
sent while disconnected shows an error notice instead of being lost silently.

- [shows connecting, then connected and waiting for audio](tests/connection.spec.js#L7)
- [shows the waterfall row rate once rows arrive](tests/connection.spec.js#L12)
- [reconnects after the server goes away, without duplicating decodes](tests/connection.spec.js#L21)
- [a command sent while disconnected says so](tests/connection.spec.js#L36)

## Header: own station, dial, clock

**Own station.** The callsign button shows your call and grid, or "set call" on a fresh server.
Tapping it opens the *My station* dialog (callsign and grid). Saving sends `set_identity`. The
server checks the values and saves them, and refuses changes mid-QSO; a refusal shows as an
error notice. Cancel, or tapping outside the dialog, changes nothing.

- [shows own callsign and grid](tests/station.spec.js#L10)
- [the identity dialog sets callsign and grid on the server](tests/station.spec.js#L14)
- [Cancel and tapping outside leave the identity unchanged](tests/station.spec.js#L26)
- [the server refuses an identity change mid-QSO, with a notice](tests/station.spec.js#L37)
- [asks for a callsign](tests/station.spec.js#L48) (a fresh server)

**Dial.** The radio's dial frequency, in MHz with the band name. It's hidden when the dial is
unknown. With rig control, tapping it asks for a new frequency in kHz and sends `set_dial`.
Without rig control it's read-only, shown with a dashed border.

- [shows the dial frequency and band](tests/station.spec.js#L53)
- [tapping the dial tunes the radio](tests/station.spec.js#L63)
- [the dial is read-only without rig control](tests/station.spec.js#L70)

**TX pill and clock.** A red **TX** pill shows while transmitting; see the transmit controls
below. The clock is the UTC time of the newest waterfall row: the server's time, not the
phone's.

- [the clock follows the waterfall's UTC time](tests/station.spec.js#L76)
- [the message going out is shown while transmitting](tests/qso.spec.js#L131) (TX pill)

## Waterfall

Three parts, IC-705 style: a frequency scale, the spectrum of the latest row, and the
waterfall. All three are drawn on canvases from the server's binary rows, about six a
second.

Every receive period (15 s for FT8, 7.5 s for FT4) is 26 px tall on any screen, slightly
taller than a line of text. A taller pane shows more periods rather than taller ones. The
server sends about 3.6 rows for each screen pixel; they are combined, keeping the strongest
value, so a weak signal isn't averaged away. The live spectrum above the waterfall is one and
a half periods (39 px) tall.

- [a receive period is 26 px tall and the spectrum one and a half periods](tests/layout.spec.js#L93)
- [receive periods and the spectrum are the same height as on a big screen](tests/layout.spec.js#L61) (phone)

It always shows 0–3000 Hz, an SSB passband, so 1500 Hz is in the middle at any screen width.
Rows from the server are cropped to that range; the server sends 0–3500 Hz.

- [shows 0-3000 Hz with 1500 in the middle, at any width, whatever span the rows cover](tests/waterfall.spec.js#L25)
- [rows are drawn into the waterfall and spectrum](tests/waterfall.spec.js#L18)

**RX and TX flags.** A green RX band and a red TX band show the width of the signal at each
frequency. Tabs hang from the scale to grab them by. The lower frequency's tab points left and
the higher one's points right, so the two never cover each other. Tapping the waterfall moves
TX there, with the signal centred on the tap. Dragging a tab moves that flag: the tab shows the
frequency in Hz while dragging, and the UI sends updates as you drag (about eight a second), so
the decoder and other phones follow along.

- [RX and TX flags appear once the first row gives the frequency span](tests/waterfall.spec.js#L45)
- [tapping the waterfall moves TX, centring the signal on the tap](tests/waterfall.spec.js#L58)
- [dragging a flag moves it, following along while dragging](tests/waterfall.spec.js#L66)

**Display settings** (the ⚙ button, while the waterfall is showing). Range and zero in dB, palette (Classic, Fire, Gray),
smoothing, callsign labels (all, CQ only, none; all by default), and slot lines for FT8
(15 s) or FT4 (7.5 s). A callsign label sits just right of its signal, halfway down the
transmission. A label that would overlap another in the same period is left out. They're remembered per device. Version 2 of the saved settings turned
callsign labels back on for browsers that had saved the old "off" default.

- [the settings panel opens and closes](tests/waterfall.spec.js#L86)
- [display settings apply and are remembered on this device](tests/waterfall.spec.js#L96)
- [callsign labels are on by default](tests/waterfall.spec.js#L113)
- [labels saved as off before version 2 are turned back on](tests/waterfall.spec.js#L120)

Not covered by an automated test yet: that the palette, range, smoothing and label settings
change what's drawn, and where callsign labels are placed. The tests check that the settings are stored and applied, not the pixels
they produce.

## Decodes

Two panes, as in WSJT-X.

**Band Activity** shows every decode. Each slot gets a separator with its UTC time and mode,
and the decodes under it are in frequency order. Later decoder passes for the same slot
(`final`, `rescue`) add to that slot's group. Each row shows SNR, DT, audio frequency, the
message, and what the server knows about the sender: distance and country prefix, with the
country name as a tooltip. The DT and info columns appear from 992 px wide.

**Rx Frequency** shows the decodes within 10 Hz of the RX frequency, which is shown in its
header, plus any message addressed to you at any frequency (a reply to your CQ, say), as in
WSJT-X.

Highlighting:

- CQs are green.
- Messages to you (your call is the first word) are red.
- A-priori decodes get a trailing "a"; rescue decodes get an "r".
- New decodes flash briefly.

Replayed decodes are skipped. The list follows new decodes unless you've scrolled up.

Tapping a row moves RX to that decode. Double-tapping or double-clicking a row answers that
station, as double-clicking does in WSJT-X, and so does the ↩ button on the row. Either way
the UI sends `answer` with the decode exactly as received, and the QSO engine takes over. A
double tap is detected as two taps on the same row within 400 ms, because phones don't
reliably send `dblclick`. The rows don't zoom on a double tap.

- [Band Activity lists every decode under a slot separator, in frequency order](tests/decodes.spec.js#L11)
- [a new slot gets its own separator; later passes for the same slot do not](tests/decodes.spec.js#L22)
- [decodes already shown are not repeated when the server replays them](tests/decodes.spec.js#L30)
- [CQs, messages to me, a-priori and rescue decodes are marked](tests/decodes.spec.js#L36)
- [shows distance and country prefix from the server's info](tests/decodes.spec.js#L49)
- [the info column is hidden on narrower screens](tests/decodes.spec.js#L89)
- [Rx Frequency shows only decodes within 10 Hz of RX](tests/decodes.spec.js#L57)
- [messages to me are in Rx Frequency wherever they are](tests/decodes.spec.js#L68)
- [double-clicking a decode answers it](tests/decodes.spec.js#L121)
- [two taps on different decodes are not a double-tap](tests/decodes.spec.js#L129)
- [double-tapping a decode answers it](tests/layout.spec.js#L52) (phone, touch)
- [tapping a decode moves RX to it](tests/decodes.spec.js#L73)
- [the reply button answers the decode as received](tests/decodes.spec.js#L80)

**What we transmit** is listed in Rx Frequency too, as in WSJT-X: one yellow line per
transmission, in the slot it went out, with "Tx" in place of the SNR, plus the TX frequency
and the message. The UI adds the line when `state` says a message started going out. The
server keeps no history of transmissions, so a phone that connects later doesn't see earlier
ones. A drive-level tone isn't listed.

- [what we transmit is shown in Rx Frequency, in yellow, once per transmission](tests/decodes.spec.js#L97)
- [a drive-level tone is not listed](tests/decodes.spec.js#L115)

Not covered by an automated test yet: the new-decode flash, and auto-scrolling, which follows
new decodes unless you've scrolled up.

## QSO bar

**Status line.** It shows one of:

- idle;
- calling CQ, with the slot parity;
- working a station, saying what's actually happening with the current step: "my grid goes
  out next" before the first transmission, "sending my grid" while it goes out, then "sent my
  grid, waiting for a reply" until their answer is decoded and the next step is queued (or
  "is next (Enable TX is off)");
- a queued free-text message.

The server's `progress` value moves as soon as a message is queued, as WSJT-X's does, so the
UI tracks what actually went out itself. A phone that connects mid-QSO says "goes out next"
until it sees the next transmission.

It also shows the message queued next while Enable TX is on (it stays the same, and is sent
again, until the other station's reply is decoded), the message going out while transmitting
("TX tone" for a tone, "ATU tuning…" while the radio tunes), and the TX audio frequency and
slot parity.

- [idle, calling CQ, working a station and free text each have a status line](tests/qso.spec.js#L12)
- [the status says what is being sent, then what was sent, until the reply comes](tests/qso.spec.js#L27)
- [TX frequency and slot parity are shown](tests/qso.spec.js#L40)
- [the message going out is shown while transmitting](tests/qso.spec.js#L131)

**Step chips.** GRID, RPT, R+RPT, RR73, 73 and CQ are Tx1 to Tx6. Each chip's tooltip shows the
full message. The queued one is highlighted, and tapping a chip sends `set_tx_msg` to jump the
QSO ahead or back. Without a partner only CQ is available.

- [step chips show Tx1..Tx6 and jump the QSO to that step](tests/qso.spec.js#L46)
- [without a partner only the CQ chip is available](tests/qso.spec.js#L59)

**Free text.** Up to 13 characters. Send queues it as a raw message and turns Enable TX on.

- [free text queues a raw message and turns on Enable TX](tests/qso.spec.js#L65)

**Transmit controls.**

- **CQ** calls CQ.
- **Enable** is WSJT-X's Enable TX.
- **Halt** cuts the audio and unkeys now; it is always available.
- **Stop QSO** forgets the partner.
- **Hold** keeps the TX frequency when answering a station.
- **Tone** sends a steady tone for setting drive level.
- **ATU** runs the radio's own tuner; it is shown only with rig control.

Each toggle shows the server's state rather than what was tapped.

- [Enable TX toggles and shows the server's state](tests/qso.spec.js#L77)
- [Halt stops everything](tests/qso.spec.js#L87)
- [Stop QSO forgets the partner](tests/qso.spec.js#L96)
- [Hold TX frequency toggles](tests/qso.spec.js#L104)
- [Tone keys a steady tone and shows it](tests/qso.spec.js#L112)
- [ATU starts the radio's tuner, and is only offered with rig control](tests/qso.spec.js#L122)

**When it can't transmit.** Without a callsign, the transmit controls are disabled and the bar
says why, with a link to the *My station* dialog. Without a transmitter, it says how to start
the server with one.

- [transmit controls are disabled and say why](tests/qso.spec.js#L140) (no callsign)
- [says how to attach one](tests/qso.spec.js#L153) (no transmitter)

**Notices.** Errors from the server, including a failed transmission, and logged QSOs show
briefly at the top of the screen.

- [server errors and logged QSOs appear as notices](tests/qso.spec.js#L159)

## Drive and meters

**Drive.** Below the transmit buttons, whenever the station can transmit, a slider sets the
transmit level in dB below full scale (0 to −40 dB, as WSJT-X's Pwr slider). Hold the Tone and
slide: the level changes at once, and the server remembers it for the band the dial is on.

- [a radio without meters: the drive slider, but no meters and no Auto drive](tests/drive.spec.js#L13)
- [moving the drive slider sends the level, and shows the server's](tests/drive.spec.js#L22)

**Meters.** A radio that reports its meters (an Icom on the network) has each one it reports
shown as a bar with its reading: S, Po, SWR, ALC, COMP, Vd and Id. ALC acting and an SWR of 2
or more show in the warning colour. With any other radio there are no meters, so none show.

- [every meter it reports is shown with its reading](tests/drive.spec.js#L33)
- [its meters are shown, but Auto drive is not offered](tests/drive.spec.js#L77)

**Auto drive.** Next to the slider when the radio reports output power or ALC. The server
sends a tone, raises it until the ALC acts or the power stops rising, backs off, and sets the
slider. The button reads "Setting drive…" meanwhile and stops it (a halt) if pressed; the
result is shown under the slider.

- [Auto drive runs, shows that it is running, and reports the level it found](tests/drive.spec.js#L54)
- [Auto drive can be stopped, which halts](tests/drive.spec.js#L66)

## Whole QSOs

End to end through the UI, against the fake server's QSO engine and simulated stations
([`mock/band.js`](mock/band.js)). The engine follows the server's rules: it sequences the QSO
from the decodes, answers the first reply to your CQ, and logs the QSO and turns Enable TX off
once RR73 or 73 has gone out. The test steps through the slots itself, so the result doesn't
depend on timing.

- [answering a CQ: double-tap it, then the QSO runs to the log by itself](tests/full-qso.spec.js#L33)
- [calling CQ: a station answers and the QSO runs to the log](tests/full-qso.spec.js#L67)
- [a message that goes unanswered is sent again](tests/full-qso.spec.js#L90)
- [the station we are working stops calling CQ meanwhile](tests/full-qso.spec.js#L104)

These tests check the UI against the fake's engine, not the server's own engine, which has
its own tests in `crates/rustyft8-server`.

## RX/TX frequency bar

The bar along the bottom has the RX and TX audio frequencies with −/+ buttons (10 Hz steps), a
field to type a value into, and ←Tx / ←Rx buttons to copy one to the other. The server clamps
values to 0–5000 Hz. Anything that isn't a number is put back.

- [shows RX and TX from the server](tests/frequencies.spec.js#L8)
- [− and + step by 10 Hz](tests/frequencies.spec.js#L15)
- [typing a frequency sets it; the server clamps it](tests/frequencies.spec.js#L24)
- [rubbish typed in is put back](tests/frequencies.spec.js#L34)
- [←Tx and ←Rx copy one to the other](tests/frequencies.spec.js#L41)

## Globe

The top pane switches between the waterfall and a globe. The choice is remembered, and the
waterfall keeps drawing while hidden. The globe shows who we hear (decodes that carry a grid)
in blue, who hears us (PSKReporter spots from the server) in pink, and stations in both lists
in teal. Each is drawn as a great-circle arc from your grid.

The HUD shows your call and grid, the time window, and PSKReporter's status: waiting, updated
some minutes ago, or the error from the last query. The legend counts each kind, and tapping a
legend entry hides or shows that kind. Tapping a station shows its call, grid, distance and,
for each direction, the SNR, frequency, mode and age.

**QSOs.** Stations worked this session are gold, with a ring around the dot and a solid arc.
They stay all session rather than fading with the window. A station worked is shown as a QSO
even while it's still heard. A QSO is placed by the grid it carried, or else by a decode
heard from that station. Tapping one shows the reports exchanged. The server replays the
session's QSOs (those logged since it started) to every client that connects, marked as
replays, so a phone that slept or reloaded still has them and doesn't announce them again.

**What it shows.** With the globe showing, the ⚙ opens the globe's settings; with the
waterfall showing, it opens the waterfall's. The globe settings are checkboxes for QSO, Heard,
Heard me (PSKReporter) and Both, plus whether "Heard" means every decode or only CQs. The
legend's buttons switch the same checkboxes. Everything is remembered per device, so "only
this session's QSOs" is just QSO ticked and everything else unticked.

**Fading.** A new station glows. It stays at full brightness for a minute, then fades, and it
disappears once it's older than the PSKReporter window (`[pskreporter] minutes`, default 10). This
applies to decodes and PSKReporter spots alike.

- [the top pane switches between waterfall and globe](tests/globe.spec.js#L18)
- [the choice of pane is remembered](tests/globe.spec.js#L29)
- [the HUD shows own station, the window and PSKReporter's status](tests/globe.spec.js#L35)
- [asks for one](tests/globe.spec.js#L49) (no grid set)
- [PSKReporter needs one](tests/globe.spec.js#L57) (no callsign set)
- [counts stations we hear, that hear us, and both](tests/globe.spec.js#L63)
- [stations older than the window are left out](tests/globe.spec.js#L75)
- [the legend hides and shows each kind](tests/globe.spec.js#L85)
- [tapping a station shows what we know about it](tests/globe.spec.js#L95)
- [the gear opens the settings for whichever pane is showing](tests/globe.spec.js#L120)
- [completed QSOs are counted and shown all session, past the window](tests/globe.spec.js#L131)
- [a station worked is drawn as a QSO even while we still hear it](tests/globe.spec.js#L139)
- [tapping a QSO shows the reports exchanged](tests/globe.spec.js#L148)
- [a QSO without a grid is placed by a decode from that station](tests/globe.spec.js#L157)
- [are replayed by the server, shown, and not announced again](tests/globe.spec.js#L167) (QSOs logged before the page opened)
- [the settings choose what is shown, and the legend switches the same settings](tests/globe.spec.js#L181)
- [Only CQs leaves out stations heard working someone else](tests/globe.spec.js#L198)
- [the globe is drawn](tests/globe.spec.js#L108)
- [stations hold full brightness for a minute, fade, then vanish at the window](tests/globe-fade.spec.js#L7)

Not covered by an automated test yet:

- dragging to rotate, and pinch or scroll to zoom;
- the detailed map layers that load when you zoom in;
- the ⌖ home button;
- the glow on new stations as drawn.

## Layout

- **Phone** (under 768 px): Decodes, Waterfall and Globe tabs, one view at a time. The
  frequency bar stays on screen and nothing scrolls sideways.
- **Tablet** (768 px and up): the waterfall or globe across the top, with both decode panes and
  the QSO bar below.
- **Wide** (1200 px and up): the QSO bar moves beside the decode panes.

- [tabs switch between Decodes, Waterfall and Globe](tests/layout.spec.js#L33)
- [the desktop pane switch is not shown](tests/layout.spec.js#L66)
- [the frequency bar stays on screen and nothing scrolls sideways](tests/layout.spec.js#L70)
- [waterfall, both decode panes and the QSO are on one screen](tests/layout.spec.js#L80)
- [the QSO sits beside the decode panes](tests/layout.spec.js#L97)
