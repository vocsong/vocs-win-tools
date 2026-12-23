# vocs-explorer

A simple file explorer for Windows that previews nearly everything. Written in Rust.

![A folder on the left, and the selected notes shown beside it](docs/preview.png)

## Try it

Install it with [vocs-win-tools](../vocs-win-tools/), which also keeps it up to date. Or download **[vocs-explorer.exe](https://github.com/vocsong/vocs-win-tools/releases/latest/download/vocs-explorer.exe)** and double-click it. It changes nothing in Windows. Explorer stays as it is.

If Windows says it "protected your PC", choose **More info**, then **Run anyway**. The program isn't code-signed.

1. Select a file. Its contents appear beside the list.
2. Press **Space** to fill the window with it.
3. Start typing to find something, here and in every folder below.

## What it previews

| Kind | What you see |
| --- | --- |
| Pictures | JPEG, PNG, GIF, WebP, TIFF, BMP, ICO, SVG, PSD, TGA, EXR, HDR, QOI and more. Moving ones move. HEIC, AVIF and camera RAW if Windows has the codec |
| Video and sound | Playback with a position and volume, for formats Windows has the codec for |
| Documents | PDF pages. The text of Word, PowerPoint, OpenDocument, EPUB, RTF and mail files, but not their layout |
| Text and code | Colours for about 40 languages, Markdown, web pages and Jupyter notebooks. Encodings are recognised |
| Data | CSV, Excel, Parquet, SQLite and NumPy as tables. JSON is unfolded |
| Archives | What's inside: zip, 7z, rar, tar, cab, iso and others Windows can read |
| 3D models | STL, OBJ, PLY, 3MF and GLB. Drag to turn them |
| Fonts and programs | A sample of the font. Version, company and processor of a program |
| Folders | What takes up the space on this PC, and how much more is only in the cloud |
| Anything else | The raw bytes |

Looking at a file never runs it, changes it, downloads it or uses the network. Files that are only in the cloud stay there until you open them.

![A folder of photos as tiles, with the selected one shown large](docs/photos.png)

## Search

There's one box, and you don't need to click it. Words match names in any order. Filters narrow it down:

| Type | To find |
| --- | --- |
| `report 2026` | Both words, anywhere in the name |
| `*.log` | Names that end like this |
| `ext:pdf,docx` `kind:picture` | Certain files |
| `size:>10mb` `date:today` `date:2026-03` | By size or by when they changed |
| `text:"high water"` | What's written inside files |
| `-draft` | Leave these out |

## Keys

| Key | Does |
| --- | --- |
| `Tab` or `Down` | From the search to the files that were found |
| `Space` | Look at a file in the whole window. Arrows go on to the next |
| `Backspace`, `Alt+Left`, `Alt+Right` | Up, back, forward |
| `Ctrl+L` | Type a path, or part of the name of a folder you were in |
| `Ctrl+T`, `Ctrl+W`, `Ctrl+Tab` | Open, close and switch tabs. They are in the title bar |
| `Ctrl+Z` | Undo copying, moving, renaming and deleting |
| `F2` | Rename. With several files selected, all at once |
| `Delete`, `Shift+Delete` | To the recycle bin, or gone for good after asking |
| `Ctrl+1`, `Ctrl+2` | List or tiles |

**Recycle bin** in the sidebar shows how much is in it and empties it, after asking. It deletes many files at once, which was 18 times faster than Windows for 6,000 small files.

Press `F1` for the rest. Cut, copy, paste and dragging work with Explorer and other programs, and **More from Windows…** on a right click opens the full Windows menu.

![A 3D model in the light theme](docs/model.png)

## From other programs

```powershell
vocs-explorer C:\work                 # as a tab in the window that is open
vocs-explorer --select C:\work\a.txt  # with this file or folder selected
vocs-explorer --new-window C:\work    # in a window of its own
```

A folder that is open already is not opened twice. [vocs-spotlight](../vocs-spotlight/) opens folders here by itself.

## How fast is it?

On the developer's PC, next to Windows' own tools doing the same work:

| | vocs-explorer | Windows |
| --- | --- | --- |
| Find a word in the code of a folder with 45,763 files | 0.3 s | 4.5 s |
| Find files by name in that folder | 77 ms | 852 ms |
| Add up its size | 54 ms | 555 ms |
| Empty a recycle bin with 6,000 files | 0.3 s | 4.8 s |
| Open a folder in a new window | 343 ms | 635 ms |

Copying and moving take as long as in Explorer, because Windows does them. It starts with about 90 MB of memory and needs more while it shows large photos. [How this was measured](../docs/performance.md).

## Good to know

- Undo leaves files alone that were there before. If you copy into a folder that already exists, only what was new is taken back.
- Old Word and PowerPoint files (`.doc`, `.ppt`) and Outlook mail (`.msg`) show their bytes, or a small picture if Windows has one.
- Settings are in `%APPDATA%\vocs-explorer\config.json`.

## Build from source

You need the same tools as for the [other programs](../README.md#build-from-source). Then:

```powershell
cd vocs-win-tools\vocs-explorer
cargo +stable-x86_64-pc-windows-gnu build --release
.\target\release\vocs-explorer.exe
```

## License

[MIT](../LICENSE)
