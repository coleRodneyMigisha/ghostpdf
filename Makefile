# ghostpdf: build and install under ~/.local (no sudo). Override PREFIX to install elsewhere.
PREFIX  ?= $(HOME)/.local
DESTDIR ?=
CARGO   ?= cargo
BINARY  ?= target/release/ghostpdf

BINDIR  = $(DESTDIR)$(PREFIX)/bin
APPDIR  = $(DESTDIR)$(PREFIX)/share/applications
ICONDIR = $(DESTDIR)$(PREFIX)/share/icons/hicolor/scalable/apps

.PHONY: build install uninstall set-default unset-default test

build:
	$(CARGO) build --release

test:
	$(CARGO) test

# The desktop entry gets the absolute path of the installed binary because the
# GNOME session may not have ~/.local/bin on its PATH.
install: build
	install -Dm755 "$(BINARY)" "$(BINDIR)/ghostpdf"
	install -d "$(APPDIR)"
	exec='$(PREFIX)/bin/ghostpdf'; case "$$exec" in *" "*) exec="\"$$exec\"";; esac; \
	  sed "s|^Exec=.*|Exec=$$exec %F|" dev.ghostpdf.app.desktop > "$(APPDIR)/dev.ghostpdf.app.desktop"
	chmod 644 "$(APPDIR)/dev.ghostpdf.app.desktop"
	install -Dm644 assets/ghostpdf.svg "$(ICONDIR)/ghostpdf.svg"
	-update-desktop-database "$(APPDIR)"
	-gtk-update-icon-cache -f -t "$(DESTDIR)$(PREFIX)/share/icons/hicolor"
	@echo "installed to $(DESTDIR)$(PREFIX); run 'make set-default' to open PDF files with ghostpdf"

uninstall:
	rm -f "$(BINDIR)/ghostpdf" "$(APPDIR)/dev.ghostpdf.app.desktop" "$(ICONDIR)/ghostpdf.svg"
	-update-desktop-database "$(APPDIR)"
	-gtk-update-icon-cache -f -t "$(DESTDIR)$(PREFIX)/share/icons/hicolor"

# Default application for PDF, user level only. Previous values are recorded.
set-default:
	sh scripts/mime-default.sh set

unset-default:
	sh scripts/mime-default.sh unset
