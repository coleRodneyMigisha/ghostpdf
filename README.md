# ghostpdf

A lightweight PDF viewer and editor for Linux, in the same family as
[ghostmd](https://github.com/coleRodneyMigisha/ghostmd).

**Status: no window yet.** The rendering core (open, render, scroll layout, page
cache) is in place.

## Build

Needs a Rust toolchain and MuPDF's headers:

```sh
sudo apt install libmupdf-dev
cargo test
```

## Licence

AGPL-3.0-or-later, because ghostpdf links [MuPDF](https://mupdf.com/).
