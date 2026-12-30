<img src="docs/icon.png" width="96" alt="Shipdeck icon">

# Shipdeck

**Your game is done. Shipdeck gets it onto Steam.**

A free, open source productivity tool for game developers. Make every Steam store image from one set of layers, then upload your build with one click. No image templates to juggle and no SteamCMD commands to remember.

![Artwork Studio](docs/screenshot.png)

## Download

**[Download Shipdeck.exe for Windows](https://github.com/Sklpp3r/Shipdeck/releases/latest/download/Shipdeck.exe)**

No installer: download it and run it. Other files are on the [Releases](https://github.com/Sklpp3r/Shipdeck/releases) page.

The app is not code-signed, so Windows may show a SmartScreen warning the first time. Choose *More info*, then *Run anyway*.

## What it does

**Artwork Studio** makes every Steam image from one set of layers.

- Drop in your art and a transparent title, and all store, library and bundle images are laid out for you.
- Drag, resize and rotate layers in any image.
- See your capsule next to real games in search, tag pages, the home page, wishlist and library.
- Export exact PNG sizes, one by one or as a ZIP.

**Build Uploader** sends your builds to Steam through SteamCMD.

- Pick a folder, press upload. SteamCMD is downloaded and set up for you.
- Test a build first without uploading anything.
- Import your existing `app_<id>.vdf`, or use `shipdeck-cli.exe` from the command line.

The app looks for new versions on this repository's Releases page and updates itself with one click.

The interface is in English and Turkish.

## Privacy

No account and no telemetry. Your images stay on your computer and your Steam password is never saved. The app only talks to Steam, and to GitHub when it checks for updates. You can turn that check off.

## Build it yourself

```
cargo build --release
```

Linux also needs `libfontconfig1-dev` and `libxkbcommon-dev`.

## License

MIT. Made by [Sklpp3r](https://github.com/Sklpp3r). Not affiliated with Valve.

The interface is made with [Slint](https://slint.dev) under its royalty-free license. The fonts, Archivo and IBM Plex Mono, are under the SIL Open Font License.
