# vocs-explorer

A simple file explorer for Windows that previews nearly everything. Written in Rust.

![A folder on the left, and the selected notes shown beside it](docs/preview.png)

## Try it

Install it with [vocs-win-tools](../vocs-win-tools/), which also keeps it up to date. Or download **[vocs-explorer.exe](https://github.com/vocsong/vocs-win-tools/releases/latest/download/vocs-explorer.exe)** and double-click it. It changes nothing in Windows. Explorer stays as it is.

If Windows says it "protected your PC", choose **More info**, then **Run anyway**. The program isn't code-signed.

1. Select a file. Its contents appear beside the list.
2. Press **Space** to fill the window with it.
3. Start typing to find something, here and in every folder below.
4. Press **Ctrl+L**, type the name of any folder you remember, and press **Enter**. You're there.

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

Previews skip file contents and subfolders that Windows marks as offline or requiring a download. Folder totals are labelled partial when a location was skipped. Opening a network location or a cloud folder can still contact its provider.

CSV previews keep up to 100,000 rows and read up to 8 MiB. SQLite previews require a stable database with no pending journal. Close any writer and press `F5` to try again. The 3MF preview places each build item in millimetres and reports unsupported assemblies instead of showing raw mesh definitions.

![A folder of photos as tiles, with the selected one shown large](docs/photos.png)

## Search

There's one box, and you don't need to click it. Words match names in any order. Filters narrow it down:

| Type | To find |
| --- | --- |
| `report 2026` | Both words, anywhere in the name |
| `*.log` | Names that end like this |
| `ext:pdf,docx` `kind:picture` | Certain files |
| `size:>10mb` `size:<=1gb` | More than 10 MiB, or at most 1 GiB |
| `date:today` `date:2026-03` | By when files changed |
| `text:"high water"` | What's written inside files |
| `-draft` | Leave these out |

Names in the open folder keep up with every change. What was found in the folders below or with `text:` is as it was when you searched, and `F5` looks again.

## Go to any folder

Click the path at the top or press `Ctrl+L`, and type a name instead of a path. It finds folders on all built-in drives, with words in any order: `game dev` or `dev game` both lead to `G:\Vocs Game Dev`. `Enter` opens the first one, the arrows choose another, and `Tab` goes on from there.

A folder with that name right where you are comes first. Then those you've been to, then the best names.

The very first time it reads the names of all folders, which took 20 seconds for 250,000 of them. It keeps them in `%LOCALAPPDATA%\vocs-explorer\folders.bin` and brings them up to date while you type. What's inside `node_modules`, `.git` and caches is left out, and so are network and USB drives, except for folders you've been to.

## Keys

| Key | Does |
| --- | --- |
| `Tab` or `Down` | From the search to the files that were found |
| `Space` | Look at a file in the whole window. Arrows go on to the next |
| `Backspace`, `Alt+Left`, `Alt+Right` | Up, back, forward |
| `Ctrl+L` | Type the name of any folder, or a path |
| `Ctrl+T`, `Ctrl+W`, `Ctrl+Tab` | Open, close and switch tabs. They are in the title bar |
| `Ctrl+Z` | Undo copying, moving, renaming and deleting |
| `F2` | Rename. With several files selected, all at once |
| `Delete`, `Shift+Delete` | To the recycle bin, or gone for good after asking |
| `Ctrl+1`, `Ctrl+2` | List or tiles |

**Recycle bin** in the sidebar shows how much is in it and empties it, after asking. The deletion benchmark used one synthetic tree of 6,000 files and an ordinary shell delete as the baseline.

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
| Add up its size, now with 52,770 files | 0.2 s | 0.9 s |
| Delete one nested tree of 6,000 files | 0.3 s | 4.8 s |
| Open a folder in a new window | 343 ms | 635 ms |

Copying and moving take as long as in Explorer, because Windows does them. It starts with about 90 MB of memory and needs more while it shows large photos. [How this was measured](../docs/performance.md).

## Good to know

- Undo tracks new files and folders added during a merge. It cannot restore an overwritten file. A stopped operation reports how many top-level items completed.
- ZIP creation uses a temporary file in the destination. An existing archive is never replaced. Closing the window waits for file changes and recycle bin operations to finish.
- What comes out of a downloaded archive keeps the mark of a download, so Windows still warns before such a program starts. Links in archives are left out, as they can lead anywhere, also to a server.
- Looking at a folder runs nothing that it brings along. That's why a Git repository from a downloaded archive shows no marks on changed files, and why a file that Git LFS keeps can look changed when only its time is. The next `git status` puts that right.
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
