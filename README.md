<p align="center"><img src="docs/icon.png" width="112" alt="Shipdeck icon"></p>
<h1 align="center">Shipdeck</h1>
<p align="center"><b>Your game is done. Shipdeck gets it onto Steam.</b></p>
<p align="center">Make every Steam store image from one set of layers, then upload your build with one click.<br>Free and open source, for Windows, Linux and macOS.</p>
<p align="center"><a href="https://github.com/Sklpp3r/Shipdeck/releases/latest/download/Shipdeck.exe"><b>Download for Windows</b></a> &nbsp;·&nbsp; <a href="https://github.com/Sklpp3r/Shipdeck/releases/latest">All downloads</a></p>

[![Watch the one-minute tour](docs/tour.png)](docs/shipdeck-tour.mp4)

<p align="center"><i>Click to watch the one-minute tour.</i></p>

Shipdeck has two separate modes. **Artwork Studio** makes your images, **Build Uploader** sends your builds.

## Artwork Studio

### 1. Images

![All images](docs/screenshot.png)

Drop in your art and a transparent PNG of your title. Every store and library image is laid out at once.

| Where | What it does |
| --- | --- |
| **Layers** | Add, rename, reorder, hide or group the parts of your art |
| **Position** and **Look** | Resize, rotate, fade or flip a layer in every image at once |
| **All images** | Drag a layer to move it in just one image |
| **Edit** | Open one image to fine-tune it with handles, snapping and a real-size check |
| **Steam overlays** | Show the areas Steam covers or crops |
| **Single game / Bundle** | Switch to images for a bundle of 2 to 6 games |

### 2. Preview

![Preview on a Steam page](docs/preview.png)

See your capsule next to real games: search, tag page, home page, more like this, wishlist and library. **Squint** blurs the page and **Greyscale** removes colour, so you can tell if yours still stands out. (Other games are blurred in this picture.)

### 3. Download

![Download](docs/download.png)

Save one PNG or all of them as a ZIP, at the exact sizes Steam asks for. Images that need a look are marked.

## Build Uploader

![Build Uploader](docs/uploader.png)

| Where | What it does |
| --- | --- |
| **Game** | App ID, a note for the build and an optional beta branch |
| **Depots** | The build folder of each depot and the files to skip |
| **Import script** | Reads your existing `app_<id>.vdf` |
| **Test** | Checks the build without uploading anything |
| **Upload to Steam** | Sends the build through Valve's SteamCMD |
| **Settings** | Installs SteamCMD, sets your Steam account and checks for updates |

You need a Steamworks account that may upload builds. For scripts and build servers there is also `shipdeck-cli.exe`.

## Good to know

- **No installer.** Download the file and run it. The app is not code-signed, so Windows may show a SmartScreen warning the first time: choose *More info*, then *Run anyway*.
- **Updates itself.** Shipdeck looks for new versions on the Releases page. One click installs them.
- **Private.** No account and no telemetry. Your images stay on your computer and your Steam password is never saved. The app only talks to Steam, and to GitHub when it checks for updates.
- **Languages.** English and Turkish.

## Build it yourself

```
cargo build --release
```

Linux also needs `libfontconfig1-dev` and `libxkbcommon-dev`.

## License

MIT. Made by [Sklpp3r](https://github.com/Sklpp3r). Not affiliated with Valve.

The interface is made with [Slint](https://slint.dev) under its royalty-free license. The fonts, Archivo and IBM Plex Mono, are under the SIL Open Font License.
