# Lycoris Tales on macOS and iOS

Apple Silicon (M1 and later) only. The game renders through Metal. Code is
edited and type-checked on Windows (`cargo check --target aarch64-apple-darwin`
and `--target aarch64-apple-ios`); linking and running need a Mac.

## One-time Mac setup

1. **Xcode** from the App Store (the full app: iOS builds need its iPhoneOS
   SDK, which the Command Line Tools alone don't have). Open it once so it
   finishes installing, then point the build tools at it:

   ```sh
   sudo xcode-select --switch /Applications/Xcode.app/Contents/Developer
   sudo xcodebuild -license accept
   ```

   `xcrun --sdk iphoneos --show-sdk-path` should then print a path.

2. **Rust** (the checkout's `rust-toolchain.toml` picks the exact version on
   first use):

   ```sh
   curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
   ```

   Then close and reopen Terminal.

3. **The source**, either way:
   - *The Windows PC's checkout over the network* (no commit or push needed
     for each change): in Finder, Go › Connect to Server, enter
     `smb://<PC name>/C` and sign in with the Windows account. The checkout
     is then `/Volumes/C/Users/ht/Desktop/Radiata Rust`. Builds still go to
     the Mac's own disk (`~/lycoris-target`).
   - *A clone*: `git clone https://github.com/LycorisTales/Lycoris-Tales.git`
     (sees only pushed commits).

4. **The game ISO** copied onto the Mac, for example `~/Games/game.iso`.
   Reading it over the network works but is slower.

## Run the game

From the checkout folder:

```sh
bash platform/apple/macos/run-macos.sh --game-path ~/Games/game.iso
```

The first build takes a while. Everything the game prints is also saved to
`~/Library/Logs/Lycoris Tales/run-<date_time>.log`, with a header naming the
Mac, its GPU and the commit. Settings and saves live in
`~/Library/Application Support/Lycoris Tales/`.

Controllers go through Apple's GameController framework (Xbox, DualSense,
DualShock 4, MFi), rumble included (each handle's motor on pads that have
two). Load Game and the settings' file choices open macOS's own Open/Save
dialogs, so `--game-path` is optional. Other game options work as on
Windows, for example `--playtest`. Full screen is macOS's own: the window's
green button, or Ctrl+Cmd+F. Cmd+, opens Settings. (The F-key hotkeys need
fn, and macOS keeps fn+F11 for Show Desktop.)

On a MacBook Pro with a Touch Bar, a running game shows the party there:
each member's camp portrait (with the Leader label, an ailment icon or the
KO face), then the camp clock, Volty and money. Tap a portrait for that
member's level, HP gauge and HP/max, Str/Eva/Def/Lck, skill with its rank
stars and EXP left; the × on the left goes back. Everything on it is the
camp menu's own art and font, light on the bar's black, and it updates as
the numbers change, in battle too. Holding fn shows the F-keys as usual.

## Build the app

```sh
bash platform/apple/macos/bundle-macos.sh --install
```

Builds `Lycoris Tales.app` with its icon into `~/lycoris-target/bundle/` and,
with `--install`, copies it to `~/Applications` (open it from Finder,
Launchpad or Spotlight). Started that way it shows no terminal: everything
it prints goes to `~/Library/Logs/Lycoris Tales/lycoris-<date_time>.log`
(the newest 10 are kept), and an error that stops the game shows an alert
naming that log. Run the script again after each update.

## Trace lag

```sh
bash platform/apple/macos/trace-macos.sh --game-path ~/Games/game.iso
```

Same as a run, plus scene, scene-build and preparation timings in the log, a
`cadence-<date_time>.csv` beside it, a `memory-<date_time>.log` with the
Mac's memory statistics, and the Metal HUD (top right) showing GPU time per
frame. When the game closes, the log, CSV and memory log are copied to the
checkout's `artifacts/apple/` (on the network share that's the PC's folder).

The memory log gets a sample every 5 seconds while the game runs: the time,
`vm_stat` (counts in 16 KB pages, totals since the Mac started) and three
`sysctl` values. `vm.swapusage` is the swap file in use,
`kern.memorystatus_vm_pressure_level` is the memory pressure (1 normal,
2 warning, 4 critical) and `kern.memorystatus_level` is the free percentage
that `memory_pressure` reports. If Swapouts, Pageouts or Compressions climb
between samples while the game lags, the Mac is short of memory rather than
GPU time. For the game's own memory as well, add `LYCORIS_GPU_PASS_TIMING=1`
(see [Logs and options](#logs-and-options)):

```sh
LYCORIS_GPU_PASS_TIMING=1 bash platform/apple/macos/trace-macos.sh --game-path ~/Games/game.iso
```

The cadence CSV also says why a single frame repeated. A `redraw_late` row
marks a present 20 ms or more after the previous one, with what held it: the
last reason the pacer waited (`sim_lock`, `audio_lock` and `slot_lock` are busy
locks; `not_due` gives the waiting tick and the newest tick the audio clock
allows), how many redraws were skipped (`redraw_skip` rows: `not_ready`,
`acquire`, or `repeat` for a UI paint that showed the old picture), how late
redraw events arrived (`wake_ms`) and the longest main-thread gap
(`poll_gap_ms`). `gpu_done` gives each frame's GPU finish and `drawable_shown`
when macOS showed it (-1 when it was dropped unseen); both are matched to
`surface_submit_present` by serial. `window_hidden` rows mark spans when the
window was hidden (another Space, minimised), during which pictures are drawn
but not shown. For timing runs, leave the HUD off:

```sh
HUD=0 bash platform/apple/macos/trace-macos.sh --game-path ~/Games/game.iso
```

Then a second trace with audio pacing off:

```sh
PACER=0 bash platform/apple/macos/trace-macos.sh --game-path ~/Games/game.iso
```

Translucent PS2 blending uses the GPU's framebuffer fetch on Apple GPUs.
The log says `GS Alpha: framebuffer fetch qualified at 1x` when the startup
self-test passed, or why it is off. `LYCORIS_FRAMEBUFFER_FETCH=0` turns it
off, for comparison:

```sh
LYCORIS_FRAMEBUFFER_FETCH=0 bash platform/apple/macos/trace-macos.sh --game-path ~/Games/game.iso
```

## iPhone and iPad (iOS 16 or later)

### Build the IPA (on the Mac)

```sh
bash platform/apple/ios/build-ipa.sh
```

Builds an unsigned `Lycoris Tales.ipa` into `~/lycoris-target/ipa/` (and the
checkout's `artifacts/apple/`). The first run downloads the iOS standard
library for Rust. Send the IPA to the device (AirDrop, or Files over iCloud
Drive), open it in Feather, and sign and install it there with your
certificate. Reinstalling an update keeps your games and saves, as long as
the bundle ID (`com.lycoristales.LycorisTales`) stays the same.

### Try it in the iOS Simulator (on the Mac)

The Simulator stands in for devices you don't have: any iPad, any iPhone, and
new models as soon as Xcode ships a simulator for them. Boot one in
Simulator.app (Xcode › Open Developer Tool › Simulator, then File › Open
Simulator), then:

```sh
bash platform/apple/ios/build-sim.sh ~/path/to/game.iso
```

This builds for the Simulator, installs the app on the booted device, copies
the ISO (optional) into its game library and launches it. Rotate with
⌘← / ⌘→; on an iPad, Split View and Stage Manager resize the window, and Fit
to window (the default on iOS) follows every shape. The Simulator draws
through the Mac's GPU, so use it for layouts and flows, and a device for
performance.

### Add a game

The startup screen lists the games copied into the app. **Add Game…** opens
the system file picker: choose the ISO from Files, iCloud Drive, a USB drive
or a server you added in Files. iOS copies it into the app (a 4.3 GB ISO
takes a while) and the game starts. Next time, tap its name in the list;
**✕** then **Sure?** removes the app's copy. You can also drop ISOs into the
app's folder from the Files app (On My iPhone › Lycoris Tales) or from Finder
on a Mac (the device's Files tab); they join the list the next time it opens.
Games are kept out of iCloud backups.

### Smooth text font

Settings › Game › Text Font › Smooth draws the dialogue with Tekton Pro. iOS
apps cannot use fonts other apps install, so the game reads the font files
you copy into its own storage: Files › On My iPhone › Lycoris Tales › Fonts
(or loose beside the games). Until a Tekton Pro file is there, Smooth is
greyed out and says so. The game never ships the font.

### Controls

Without a controller, an on-screen PS2 pad covers the game: D-pad, face
buttons, L1/L2/R1/R2, Select/Start, both sticks and L3/R3. The button at the
top centre opens Settings. Connecting a controller (Xbox, DualSense,
DualShock 4, MFi) hides the pad; disconnecting it brings the pad back. Sound
follows the ring/silent switch.

### Logs and options

Every run writes `lycoris-<date_time>.log` into the app's `logs` folder
(Files › On My iPhone › Lycoris Tales › logs). Playtests go into its
`playtests` folder. An installed app has no command line, so options go into
a text file `lycoris-args.txt` in that same top folder, one per line:

```text
--debug-menu
--playtest
LYCORIS_SCENE_TIMING=1
```

`LYCORIS_GPU_PASS_TIMING=1` writes the GPU time of every render pass to the
log every two seconds (`GPU passes:` lines), to find what makes a scene slow.
On a Mac, put it before the run or trace command. After the GPU time, each
line gives the game's memory at that moment, in MB of a million bytes:

- `Metal allocated`: everything the game's Metal device holds (textures,
  render targets and buffers), which grows with Resolution and
  Anti-Aliasing.
- `footprint`: the whole game process as the system counts it (Activity
  Monitor's Memory column on a Mac, the memory limit on iOS), Metal memory
  included.
- `compressed`: how much of the footprint the system has compressed. If it
  keeps growing, the system is compressing the game's memory to make room.

The line then reads like this (the numbers here are made up):

```text
GPU passes: picture 3456x2160 x4; 38 frames in 2.0 s (18.7 fps); GPU ms per frame 51.73; Metal allocated 900.0 MB; footprint 1600.0 MB, 0.0 MB compressed | scene colour span 35.60 x2.0 | …
```

## Run the tests

```sh
bash platform/apple/macos/test-macos.sh
```

Writes `~/Library/Logs/Lycoris Tales/test-<date_time>.log`. To include the
tests that read the ISO, set `LYCORIS_GAME_PATH` (and `LYCORIS_USA_ISO`,
`LYCORIS_JAPAN_ISO`) first, as on Windows.

## Sending results back

Copy the newest logs (`run-…` from the scripts, `lycoris-…` from the app),
and anything in
`~/Library/Application Support/Lycoris Tales/diagnostics/` or `playtests/`,
to the PC's `Radiata Rust/artifacts/apple/` folder. Over the network share
that's:

```sh
mkdir -p "/Volumes/C/Users/ht/Desktop/Radiata Rust/artifacts/apple"
cp ~/Library/Logs/Lycoris\ Tales/*.log "/Volumes/C/Users/ht/Desktop/Radiata Rust/artifacts/apple/"
```

## Builds on GitHub

`.github/workflows/build.yml` builds Windows, Linux, macOS and iOS from the
pushed commits, only when started by hand: on GitHub, **Actions › Build › Run
workflow**, pick the branch and tick the platforms to build. Nothing is ticked
to begin with. Each platform ticked runs as its own job side by side (macOS
and iOS share one) and leaves its download on the run's page for 7 days:

- `lycoris-tales-windows-<run>`: `LycorisTales.exe`.
- `lycoris-tales-linux-<run>`: `lycoris-tales-linux-x64.tar.gz`.
- `lycoris-tales-macos-<run>`: `Lycoris Tales macOS.zip` holding the app,
  ad-hoc signed like `bundle-macos.sh` makes it. A downloaded app is
  quarantined, so macOS refuses to open it; clear that once after unzipping:
  `xattr -dr com.apple.quarantine "Lycoris Tales.app"`.
- `lycoris-tales-ios-<run>`: `Lycoris Tales.ipa`, unsigned, for Feather as
  usual.

The jobs run the same commands as the Mac scripts here (`bundle-macos.sh`,
`build-ipa.sh`), `platform/linux/build-tarball.sh` on Linux and
`cargo build --profile dist` on Windows. Windows and Linux build with the
`dist` profile (`Cargo.toml`), which makes a smaller program. The macOS and
iOS jobs stay on `--release`: the `dist` profile's last step is never cached,
and a macOS minute is the expensive one.

**Cost.** The repository is private, so Actions time comes out of the
account's monthly included usage: $12 of runner time on GitHub Free, $18 on
Pro (500 MB / 1 GB of artifact storage). Windows runners cost $0.010 a
minute (2 cores), macOS $0.062 a minute (3-core M1), so macOS is where the
money goes: tick it only when a run needs it. Built together, macOS and iOS
share one job and one cache to pay for setup and shared build steps once. Estimates from a timed clean build on the PC
(4.6 min on 12 threads, 388 crates, 26 of 35.5 compile-minutes in
dependencies), scaled to the runners:

| Run | Windows job | macOS and iOS job | Cost |
|---|---|---|---|
| First (nothing cached) | ~25–35 min | ~13–18 min | ~$1.05–1.45 |
| Later (dependencies cached) | ~10–14 min | ~8–11 min | ~$0.60–0.80 |

The Windows times are for `--release`. The `dist` profile's last step took
9.5 min on the PC, runs mostly on one core and is never cached, so the Windows
job takes at least that much longer on every run (about $0.10–0.15).

So about 8–11 first-time runs or 15–20 cached runs a month on Free. The
cache (up to 10 GB a repository) doesn't count toward that, but GitHub drops
it after 7 days unused, and a `Cargo.lock` change rebuilds the dependencies.
Each run's downloads are about 55 MB. A public repository would run on free
minutes. The real job times show on each run's page; check them after the
first two runs.
