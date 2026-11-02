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
`cadence-<date_time>.csv` beside it, and the Metal HUD (top right) showing GPU
time per frame. When the game closes, the log and CSV are copied to the
checkout's `artifacts/apple/` (on the network share that's the PC's folder).
Then the same with audio pacing off:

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

### Add a game

The startup screen lists the games copied into the app. **Add Game…** opens
the system file picker: choose the ISO from Files, iCloud Drive, a USB drive
or a server you added in Files. iOS copies it into the app (a 4.3 GB ISO
takes a while) and the game starts. Next time, tap its name in the list;
**✕** then **Sure?** removes the app's copy. You can also drop ISOs into the
app's folder from the Files app (On My iPhone › Lycoris Tales) or from Finder
on a Mac (the device's Files tab); they join the list the next time it opens.
Games are kept out of iCloud backups.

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
