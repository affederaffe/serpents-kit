# serpents-kit – a GTK4/libadwaita UI for messengers

The UI of [Natter](https://github.com/affederaffe/natter), without WhatsApp: an app
brings the service, the kit shows it. What a service does not have (channels,
calls, stickers, …) is not shown.

**Status: alpha.** The interface changes with the apps that use it.

| Crate           | Role |
|-----------------|------|
| `serpents-core` | What messengers have in common: data types, events, errors, themes, the local database, and the interface to the UI (`backend.rs`) |
| `serpents-gtk`  | The UI, GTK4 + libadwaita, for any backend |
| `serpents-demo` | `serpents-gtk` with made-up chats and no account, to try and test it |

## Build and test

```bash
cargo run                         # the UI with made-up chats (--plain: without optional features, --link: from the QR code on)
cargo test --workspace            # library tests
tools/walk.sh [folder]            # tries the whole UI on an invisible screen, with pictures in `folder`
```

Needed: Rust ≥ 1.95, `cmake`, a C++ compiler, the Vulkan and SPIR-V headers and
`glslc` (shaderc), and the development files of `gtk4` ≥ 4.18, `libadwaita` ≥ 1.7 and
`gstreamer` with its base plugins; `mutter` and `dbus` for `tools/walk.sh`. Without
Vulkan, turn off the feature `vulkan` of `serpents-gtk`; without `transcription`, voice notes
cannot be turned into text and `cmake` and the C++ compiler are not needed either.

## Using it in an app

```toml
[dependencies]
serpents-core = { git = "https://github.com/affederaffe/serpents-kit.git" }
serpents-gtk = { git = "https://github.com/affederaffe/serpents-kit.git" }
```

`Cargo.lock` keeps the commit; `cargo update serpents-core serpents-gtk` takes the latest one.

1. Implement `serpents_core::service::Service`: what the app and the service are
   called, and what the service's addresses mean. Set it before anything else
   (`serpents_core::service::set`).
2. Implement `serpents_core::backend::Backend`, and those of the optional traits beside
   it (`Groups`, `Calls`, `Stickers`, …) that the service has something for.
3. Call `serpents_gtk::run` with an `App`: ID, version, links, a few texts, and how the
   backend starts.
4. Copy the lines under `[patch.crates-io]` in `Cargo.toml` and `.cargo/config.toml`
   to the app's own: Cargo ignores those of dependencies.
5. Install the files in `icons/` as
   `<prefix>/share/icons/hicolor/symbolic/apps/<app ID>-<file name>`, beside the app's
   own icon.

`serpents-demo` is a complete example.

## Database

What the UI shows is kept in one SQLite file, accessed with
[Diesel](https://diesel.rs): the tables are declared in
`serpents-core/src/store/schema.rs`, the queries in `serpents-core/src/store.rs`. Keys and the
like are the backend's business, in a database of its own.

Speech models are large, so all apps share them: they are in
`~/.local/share/speech-models`, where each app notes which one it uses, and
none removes one that another needs. Theme files are shared, too, in
`~/.local/share/serpents-kit/themes`; each app has its own choice among them. A Flatpak
needs `--filesystem=xdg-data/speech-models:create` and
`--filesystem=xdg-data/serpents-kit:create` for that. An app without them, or started with
`<APP>_DATA_DIR`, keeps its models and themes in its own data folder.

The kit is in development: nothing is kept compatible with databases or settings
of earlier versions. To change the tables, edit
`serpents-core/migrations/0001_initial/up.sql` and `schema.rs`; the apps then have to be
linked again. With the first release of an app this ends: from then on every
change is a new migration.

## Themes

Themes are TOML files in `~/.local/share/serpents-kit/themes`, for all apps with this UI. "Save as theme file" in the settings
writes one file with the background picture in it, to pass on; "Load theme file"
takes such a file, or one with its picture beside it.

```toml
name = "Ocean"
colored_icons = false        # icons, and each person's name and messages, in different colours
contrast_links = false       # links in the GNOME colour seen best where they are, not in the primary one

[colors]
primary = "#1c71d8"          # buttons, links, ticks and your messages
secondary = "#62a0ea"        # tints windows, other people's messages and the chat background
# Optional, set exactly instead of derived from the two above:
outgoing = "#c4dcf7"         # your messages
outgoing_text = "#000000"
incoming = "#ffffff"         # other people's messages
incoming_text = "#000000"
chat_background = "#e8f0fa"

[dark]                       # the same keys, used instead with the dark style
outgoing = "#1a3a5c"

[background]
image = "ocean.jpg"          # beside the file, or "data:image/jpeg;base64,…"
dim = 0.3                    # fades the picture towards the window colour, 0–1
```

Text on anything coloured is black or white, whichever is easier to read (by APCA's measure of contrast), unless
`outgoing_text` or `incoming_text` says otherwise.

How it works: the rules are in fixed style files, `serpents-gtk/src/theme/*.css`; a theme
switches on those it needs. `themes.rs` only sets the values of variables
(`--theme-primary: #1c71d8;`), as GTK takes these from CSS alone. A style file also
chooses black or white by itself: `color: color(from <background> var(--readable))`.

Colours are `#rgb`, `#rrggbb` or `#rrggbbaa`; every key is optional, and keys
the app does not know are ignored. Pictures may be JPEG, PNG or WebP, up to 20 MB.

## Translations

All text comes from [Fluent](https://projectfluent.org) catalogues, loaded with
`i18n-embed` and built into the binary: `serpents-gtk/i18n/en-US/serpents-gtk.ftl` (the UI) and
`serpents-core/i18n/en-US/serpents-core.ftl` (message previews, privacy settings, errors). `{ $app }`
and `{ $service }` stand for the names the app gives.

To translate, copy these files to `i18n/<language>/` beside them (for example
`serpents-gtk/i18n/de/serpents-gtk.ftl`) and translate the values, never the ids. Without a
translation, English is shown. Plural forms and other variants use Fluent selectors
(`{ $count -> [one] … *[other] … }`); the `format-*` messages are strftime patterns for
times. The dates between messages need no translation: ICU writes them in the app's
current language. In code, `fl!("message-id", name = value)` checks at compile time that
the message exists in English and gets the right values.

## License

MIT, see `LICENSE`. The icons are under CC0: "send" from
[Fractal](https://gitlab.gnome.org/World/fractal), "megaphone", "reaction-add" and "sticker" (there: "paper-sheet") from
[GNOME's icon development kit](https://gitlab.gnome.org/Teams/Design/icon-development-kit).
