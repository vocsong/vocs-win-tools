# vocs-explorer

A simple file explorer for Windows that aims to preview nearly everything. Written in Rust.

## Download and use

**It's in development, so there's nothing to download yet.** The plan is the same as for the other tools: download `vocs-explorer.exe`, double-click it, done.

Until then, try [vocs-taskmgr](../vocs-taskmgr/).

> [!NOTE]
> Everything below is the plan, not a list of what works today. It may change.

## The idea

- **See it without opening it.** Select a file and its contents appear beside the list. Press Space to fill the window.
- **Minimal.** Your files, your places and a preview. Little else.
- **Functional.** Tabs, undo, batch rename, drag and drop, and the Windows right-click menu you already know.
- **Fast.** Type to filter the folder you're in, and keep going into the folders below it.

## Planned previews

| Kind | What you'd see |
| --- | --- |
| Pictures | Common formats, SVG and PSD, plus HEIC and RAW if Windows has the codec |
| Video and sound | Playback, for formats Windows has the codec for |
| Documents | PDF pages, and the text of Word, PowerPoint and EPUB files |
| Text and code | Highlighted code, Markdown and notebooks |
| Data | CSV, Excel, Parquet and SQLite |
| Archives | What's inside |
| 3D models | STL, OBJ, 3MF and GLB |
| Fonts and programs | A sample of the font, facts about the program |
| Folders | What takes up the space |
| Anything else | The raw bytes |

## Planned keys

| Key | Does |
| --- | --- |
| `Space` | Quick look |
| `Ctrl+L` | Go to a path |
| `Ctrl+T` / `Ctrl+W` | Open / close a tab |
| `F2` | Rename |
| `Ctrl+Z` | Undo |
| `Alt+Left` / `Alt+Right` / `Alt+Up` | Back / forward / up |

## License

[MIT](../LICENSE)
