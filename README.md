# ghostpdf

A lightweight, keyboard-first PDF viewer and editor for Linux, in the same
family as [ghostmd](https://github.com/coleRodneyMigisha/ghostmd).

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
`--new-window` starts a separate one. EPUB files open too, for reading only.
HTML files are handed to [ghostweb](https://github.com/coleRodneyMigisha/ghostweb);
without it they show with simple styling and no JavaScript.

| Key | Action |
|---|---|
| Ctrl+O | open a file |
| Ctrl+B | side panel: thumbnails, outline and marks (Tab switches) |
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

## Editing pages

Open the thumbnails (Ctrl+B) to select pages: click, Ctrl+click to add,
Shift+click or Shift+arrows for a range, Ctrl+A for all. Drag to reorder.

| Key | Action |
|---|---|
| Delete | remove the selected pages (with the thumbnails focused) |
| Ctrl+M | merge other PDFs in after the selected page |
| Ctrl+R | turn the selected page, or the one in view, a quarter right |
| Ctrl+Z, Ctrl+Shift+Z | undo, redo |
| Ctrl+S | save |
| Ctrl+Shift+S | save the selected pages, or a copy of the file, elsewhere |

Nothing is written until you save. Saving replaces the file in one step, refuses
if another program changed it meanwhile, and really deletes removed pages. A
saved file keeps its bookmarks but loses its accessibility structure tags.

## Highlights, notes and drawings

| Key | Action |
|---|---|
| M, U, X | highlight, underline or strike through the selected text |
| A | a note: on the selected text, or where you click next |
| D | draw freehand until Esc |
| 1 2 3 4 | yellow, green, pink, blue |
| Delete, Enter | remove or reword the mark you clicked |

A small bar over a selection offers the same. Ctrl+Enter keeps a note and Esc
drops it. The side panel's "marks" tab lists every mark in the file. Marks are
standard PDF annotations, written when you press Ctrl+S.

## Forms, signing and typing

| Key | Action |
|---|---|
| Tab, Shift+Tab | next, previous form field; Space ticks a box |
| S | place your signature (the first time, draw it or use a PNG) |
| Shift+S | make a new signature |
| T | a text box; Ctrl+Enter keeps it |
| [ and ] | smaller, bigger type |
| 1 2 3 4 | text in black, blue, red, green |

Drag a text box or signature to move it, pull its corner to resize it, or press
Delete. The signature is a picture, kept in `~/.local/share/ghostpdf/` for you
alone; it is not a certificate signature. Forms made only with the old XFA
standard cannot be filled, and scripts inside forms do not run. Merging a file
keeps what its form fields show, but they can no longer be edited.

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
