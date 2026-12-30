# trkrs
Simple terminal tracker for Termux

## ⚠️ Mark, we ran into a problem...

I can't believe I have to say this, but, the project has been coded with AI-assistance, also known as "vibecoding". It is recommended that this program should _NOT_ be trusted for daily use, but rather as a quirk program, since iImade this initially as a personal project.

If you want to contribute to the human rewriting of the codebase, feel free to make pull requests and I'll review them as necessary.

## Install

    sh install.sh

This builds once and adds a `trkrs` command (to `$PREFIX/bin` on Termux,
otherwise `~/.local/bin`, which must be on your PATH). After that, type `trkrs`
in any folder; it edits `song.trk` there. Run the script again after changing
the code. On Windows use `cargo install --path .` instead.

## Run without installing

    cargo run --release               # edits ./song.trk
    cargo run --release -- beat.trk   # edits another song

Needs a recent stable Rust. On Linux, install the ALSA headers first
(`libasound2-dev` on Debian/Ubuntu, `alsa-lib-devel` on Fedora).

## Android (Termux)

    pkg install rust
    sh install.sh
    trkrs

Sound goes through Android's AAudio (Android 8 or newer); no sound server is
needed. Termux does not report key releases, so X, Z and TAB latch. Pinch to
zoom out if the screen is cut off. To load samples from your phone, run
`termux-setup-storage` once, then browse to `storage` in your home folder.

## Hold or latch

Keys are held, as on a Game Boy, on Windows and in terminals that report key
releases (kitty, WezTerm, foot, Ghostty and others with the kitty keyboard
protocol). Some need that protocol switched on in their settings.

In other terminals X, Z and TAB latch: tap to engage, tap again to let go.
The status line shows what is engaged. `--latch` forces this mode.

## Controls

| Keys | Action |
|---|---|
| Arrows | Move the cursor |
| X | Insert the last note / select |
| X + Left/Right | Change value by 1 |
| X + Up/Down | Change by a big step (note: one octave) |
| Z + Up/Down | Jump 4 steps |
| Z + Left/Right | Previous/next channel (sampler: instrument slot) |
| Z + X | Cut the step |
| Backspace | Clear a step; on an empty step, write OFF (note-off) |
| Tab + Left/Right | Sampler / Sequencer |
| Tab + Enter | Save |
| Z + Enter | Mute/unmute the channel |
| Enter | Play/stop (sampler: audition when stopped) |
| Q | Quit (press twice if unsaved) |

## Sequencer

Move up from step 00 to reach TEMPO, LEN (1-64 steps) and INST. Each channel has
a note column and an instrument column. A step is a sixteenth note.

An oscilloscope for each channel sits above the pattern (hidden on very short
screens).

## Sampler

Slots 00-04 hold built-in sounds (names start with `*`), so it works with no
files. To load your own, put the cursor on FILE and press X. The browser starts
in the folder you launched from and lists `.wav` files (8/16/24/32-bit PCM or
32-bit float; stereo is mixed to mono). ROOT, VOLUME, START, END and LOOP are
per instrument. VOLUME, START and END run from 00 to FF (hex): X+Left/Right
changes by 1, X+Up/Down by 10 (16). Looped sounds ring until the next note or an OFF.

Songs store the paths of your samples, not the audio, so keep the files in place.
