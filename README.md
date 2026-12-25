# Lycoris Hearts

Lycoris Hearts is a fork of [Lycoris Tales](https://github.com/LycorisTales/Lycoris-Tales). It adds Keyblade combat, magic, movement abilities, equipment and story rewards.

## Build on Windows

Install Rust through rustup and the Visual Studio C++ build tools. The repository pins the Rust toolchain in `rust-toolchain.toml`. From the repository root, run the following in PowerShell.

```powershell
cargo build --release --locked -p lycoris-app --bin LycorisHearts
.\target\release\LycorisHearts.exe
```

See the [Apple build guide](platform/apple/README.md) for macOS and iOS. The [Build workflow](.github/workflows/build.yml) also supports Windows and Linux.

## Play

You can build the application from this repository alone. To play, you also need your own US game ISO and a matching `Lycoris Hearts.lycohearts` package. Neither is included in this repository.

1. Choose **Load Game** and select the ISO.
2. On the required mod screen, select **Open Mods Folder**.
3. Copy `Lycoris Hearts.lycohearts` into that folder without extracting it. The game starts when it detects the package.

Lycoris Hearts keeps its saves in a separate folder. Its save format is incompatible with Lycoris Tales.

## Keyblade field controls

| Input | Action |
| --- | --- |
| Cross | Jump or Aerial Dodge |
| Square at rest | Kick |
| Square while moving | Dodge Roll or Quick Run |
| Square in the air | Glide |

Movement abilities depend on what Jack has learned and equipped. Other weapons keep Kick on Cross.

## AI Usage

AI tools were used during the development of Lycoris Hearts for reverse engineering, code generation, debugging, testing, and documentation.

Optional texture upscaling is powered by Real-ESRGAN and runs locally.

## License

The application is licensed under [GPL-3.0-only](LICENSE). See [third-party notices](THIRD_PARTY_LICENSES.md) for dependencies.
