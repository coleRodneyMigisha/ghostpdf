# ghostpdf

A lightweight, keyboard-first PDF viewer for Linux, in the same family as
[ghostmd](https://github.com/coleRodneyMigisha/ghostmd). Editing is not built yet.

## Install (no sudo beyond the one library)

Needs a Rust toolchain, GTK 4.12 or newer and MuPDF's headers.

```sh
sudo apt install libmupdf-dev libgtk-4-dev
make install       # builds and installs under ~/.local
make set-default   # optional: open PDF files with ghostpdf
```

`make unset-default` restores the previous default and `make uninstall` removes
the program.

## Use

```sh
ghostpdf file.pdf          # opens where you left it
ghostpdf a.pdf b.pdf       # side by side
```

Only one ghostpdf runs: opening another file adds a pane to the right.
`--new-window` starts a separate one. HTML and EPUB files open too, for reading
only: there is no JavaScript and only simple styling.

| Key | Action |
|---|---|
| Ctrl+O | open a file |
| Ctrl+B | side panel: page thumbnails and outline (Tab switches) |
| Arrows or h j k l | scroll |
| Space, Shift+Space, Page Up/Down | one screen |
| Home, End | first, last page |
| Ctrl+G | go to a page |
| Ctrl+F | find; Enter or n next, Shift+Enter or N previous |
| Ctrl+C | copy the selected text (drag to select, within one page) |
| Ctrl+plus, Ctrl+minus, Ctrl+0, Ctrl+wheel | zoom; 0 fits the width |
| Ctrl+I | darkened pages |
| Ctrl+Shift+O, Ctrl+Shift+E | split right, split down (up to 9 panes) |
| Ctrl+Shift+W | close the pane |
| Ctrl+Alt+arrows | move between panes |
| Alt+Left | back after following a link or jumping |
| Ctrl+Q | close the window |

A file changed by another program reloads by itself. Links to web and mail
addresses open in your default application; other link types are not opened.

## Settings

`~/.config/ghostpdf/config.toml` is written with comments on first run: font,
theme (colours follow your Ghostty theme), and `cache_mb`, the memory kept for
rendered pages. Restart to apply changes. Reading positions and the view settings
are kept in `~/.local/state/ghostpdf/state.toml`.

## Develop

`cargo test`. `GHOSTPDF_SHOT=out.png ghostpdf file.pdf` saves a picture of the
window after a few seconds, prints the memory used and quits.

## Licence

AGPL-3.0-or-later, because ghostpdf links [MuPDF](https://mupdf.com/).
