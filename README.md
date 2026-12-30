<img src="crates/zipline/assets/zipline.png" width="72" alt="">

# Zipline

A fast, simple download manager for Windows. Free and open source.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/dark.png">
  <img src="docs/images/light.png" alt="Zipline's main window, with a list of downloads and the details of one">
</picture>

## What it does

- Downloads a file in several parts at once, which is often faster.
- Pauses, and carries on where it stopped if the website allows it.
- Tells you when a link has expired, so you can paste a new one and keep what you have.
- Sorts your downloads by type and lets you search them.
- Keeps downloading after you close the window.
- Has a light and a dark theme, or follows Windows.

## Try it

Zipline is still being built, so there is no installer yet. To run it now, install [Rust](https://rustup.rs), then:

```
git clone https://github.com/Rumon360/zipline.git
cd zipline
cargo run --release -p zipline
```

Copy a download link, open Zipline and press **Ctrl+V**.

## Coming next

- Queues, schedules and speed limits
- A browser extension that sends downloads to Zipline
- An installer and updates

## Licence

[MIT](LICENSE). The [Geist](https://github.com/vercel/geist-font) font has its own [licence](crates/zipline/assets/fonts/OFL.txt), and the icons are from [Lucide](https://lucide.dev).
