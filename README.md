<p align="center">
  <img src="assets/icon.png" width="128" alt="NotchSend icon">
</p>

<h1 align="center">NotchSend</h1>

<p align="center">Drag something to your MacBook's notch and send it with AirDrop or Blip.</p>

<p align="center">
  <img src="assets/demo.gif" width="720" alt="A picture is dragged to the notch, which opens into two areas, AirDrop and Blip. It is dropped on Blip and the notch closes.">
</p>

## What it does

- **Two drop areas.** Drag to the notch, drop on AirDrop or [Blip](https://blip.net), then pick who gets it.
- **Takes most things.** Files, folders, photos, mail attachments, images, web links and selected text (sent as a `.txt` file).
- **Feels physical.** The notch grows a little under the pointer, and a Force Touch trackpad taps when the panel opens, when you switch areas and when you drop.
- **Stays small.** Under 1 MB on disk, about 10 MB of memory and practically no CPU while idle. It's written in Rust on top of AppKit, with no web view.
- **Keeps to itself.** No network access, no analytics, no special permissions. AirDrop and Blip do the sending.

## Requirements

- A MacBook with a notch
- macOS 14 or later (developed and tested on macOS 26)
- [Blip](https://blip.net), if you want the Blip area. AirDrop works without it.

## Install

1. Download `NotchSend-0.1.0.zip` from [Releases](https://github.com/justaido/notchsend/releases) and unzip it.
2. Move **NotchSend** to your Applications folder and open it.
3. macOS will say it can't check the app, because it isn't notarized by Apple. Go to **System Settings › Privacy & Security**, scroll down and click **Open Anyway**. You only do this once.

If you'd rather not run a downloaded app, [build it yourself](#build-from-source).

## Use

| Do this | To |
|---|---|
| Drag anything to the notch | Open the two areas |
| Right-click the notch | Turn haptics on or off, open at login, or quit |

NotchSend has no Dock or menu bar icon. The notch is the whole app.

## Good to know

- **Mission Control** can open if you push hard against the top of the screen. NotchSend opens slightly below the notch and holds the pointer just short of the edge, so a gentle drag is enough. A very fast flick may still trigger it.
- **Photos stored in iCloud** have to download first. The area shows "Preparing…" while that happens.
- **Other displays.** The app only appears on the built-in screen and hides when the lid is closed.
- **Temporary copies** of photos, images and text are kept in your private temp folder and cleared after a day.

## Build from source

You need [Rust](https://rustup.rs) and Apple's command line tools (`xcode-select --install`).

```bash
git clone https://github.com/justaido/notchsend.git
cd notchsend
./build.sh
open dist/NotchSend.app
```

| Path | What's there |
|---|---|
| `src/main.rs` | The window, animation, haptics and sending |
| `src/payload.rs` | Turns a drag into files or links |
| `src/selftest.rs` | Developer checks that drive the drop code with a fake drag (`--features selftest`) |
| `tools/icon.swift` | Draws the app icon |

## License

[MIT](LICENSE)

NotchSend is an independent project. It isn't affiliated with or endorsed by Apple or Blip Studio. AirDrop, Mac and MacBook are trademarks of Apple Inc. Blip and its icon belong to their owner.
