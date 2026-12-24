# 5cMonitor

A small, faint card for Windows 11 that shows how hard your PC is working, without getting in the way.

![The 5cMonitor card at rest, and sharpened under the pointer, with sample readings](assets/screenshot.png)

- **CPU, RAM, GPU and VRAM** against their maximums, plus **GPU temperature** and **network speed**
- A 60-second graph for each, updated every second
- **Stays out of the way:** it sits on your desktop, behind your windows, and clicks pass straight through
- **There when needed:** press **Ctrl+Alt+M** to bring it in front, and again to send it back
- **Light:** measured at about 0.1% CPU and 28 MB of memory on a Ryzen 5 3600X
- **Private:** makes no network connections and needs no admin rights

> **GPU, VRAM and temperature need an NVIDIA card for now.** On other PCs those rows show `–`.
> There's no CPU temperature, because Windows can't read it without a kernel driver.

## Install

1. Download the zip from [Releases](https://github.com/fjoenichols/5cMonitor/releases).
2. Unzip it somewhere permanent, not your Downloads folder. **It starts with Windows from there**, unless you
   turn that off in its tray menu.
3. Run `5cMonitor.exe`.

**It isn't code-signed yet**, so Windows may warn you about an unknown app, and Smart App Control will
probably block it if you have that on. Please don't turn Smart App Control off just for this. You can check
your download against the `.sha256` file on the release page, or build it yourself.

## Use

- **Ctrl+Alt+M**, or a click on the tray icon, brings the card in front of your windows and sends it back.
- On the desktop it's faint, and sharpens when you point at it.
- **Right-click the tray icon** to move or hide the card, edit settings, stop it starting with Windows, or quit.
- A number turns **amber** when it's high: 90% for load and memory, 80° for temperature.

The hotkey, opacity and amber levels are in the settings file. Restart 5cMonitor after changing them.

**To uninstall:** untick **Start with Windows**, choose **Quit**, then delete the app and
`%APPDATA%\5cMonitor`.

## Build

You need [Rust](https://rustup.rs) and the Microsoft C++ build tools.

    cargo test
    cargo build --release

If linking fails with `LNK1104`, the folder's path is too long: move the project somewhere shorter.
`cargo test live -- --ignored --nocapture` prints real readings from your PC.

[CONTEXT.md](CONTEXT.md) defines the project's terms, and [docs/adr](docs/adr) records its design decisions.

To release a version, set it in `Cargo.toml`, commit, and push a matching tag such as `v0.1.0`. GitHub builds a
draft release to check and publish. After changing dependencies, run `python scripts/third_party_notices.py`.

## Why "5c"?

My last name is Nichols. 5cMonitor is the first in a series of small apps meant to make computing more
enjoyable.

[MIT licence](LICENSE) © F. Joe Nichols
