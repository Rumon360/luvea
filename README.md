<img src="crates/luvea/assets/luvea.png" width="72" alt="">

# Luvea

A fast, simple download manager for Windows. Free and open source.

Luvea was called Zipline up to version 0.1.0. Installing Luvea replaces Zipline and keeps your downloads and settings.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/dark.png">
  <img src="docs/images/light.png" alt="Luvea's main window, with a list of downloads and the details of one">
</picture>

## What it does

- Downloads a file in several parts at once, which is often faster.
- Pauses, and carries on where it stopped if the website allows it.
- Tells you when a link has expired, so you can paste a new one and keep what you have.
- Lines downloads up in queues, which can start and stop at set times and put your PC to sleep at the end.
- Limits the speed of everything, or of one download.
- Sorts your downloads by type and lets you search them.
- Keeps downloading after you close the window.
- Tells you when there is a new version, and installs it when you say so.
- Has a light and a dark theme, or follows Windows.

## Get it

Download the installer from the [latest release](https://github.com/Rumon360/luvea/releases/latest):

- **x64-setup.exe** for most PCs (64-bit)
- **x86-setup.exe** for older 32-bit PCs

You need Windows 10 or 11. Windows may warn you that it doesn't recognise the app, because Luvea isn't signed yet. Choose **More info**, then **Run anyway**.

To use it, copy a download link, open Luvea and press **Ctrl+V**.

## Coming next

- A browser extension that sends downloads to Luvea

## Build it yourself

Install [Rust](https://rustup.rs), then run:

```
git clone https://github.com/Rumon360/luvea.git
cd luvea
cargo run --release -p luvea
```

## Licence

[MIT](LICENSE). The [Geist](https://github.com/vercel/geist-font) font has its own [licence](crates/luvea/assets/fonts/OFL.txt), and the icons are from [Lucide](https://lucide.dev).
