# vocs-spotlight

Press **Win+Space**, type a few letters, press **Enter**. One search box for your apps, files and settings on Windows. Written in Rust.

![Typing "no" finds Notepad, a setting, folders and files, best match first](docs/search.png)

## Get it

1. Install it with [vocs-win-tools](../vocs-win-tools/), which also keeps it up to date. Or download **[vocs-spotlight.exe](https://github.com/vocsong/vocs-win-tools/releases/latest/download/vocs-spotlight.exe)**, put it somewhere permanent and double-click it.
2. Press **Win+Space**.

If Windows says it "protected your PC", choose **More info**, then **Run anyway**. The program isn't code-signed.

The first time, it reads the names of all files on your drives. You can already search while it does.

**Want it there every day?** Turn on **Settings → Start with Windows**.

## What it finds

| Type | To get |
| --- | --- |
| `vsc` | Visual Studio Code. First letters work, and so do small typos like `chorme` |
| `budget 2026` | Files and folders by name. Words can come from the folder too |
| `inbox` | The open window with that title |
| `bluetooth` `task manager` | Pages of Windows Settings, and Windows' own tools |
| `lock` `sleep` `restart` | The command, done. What can't be undone asks for a second Enter |
| `1200 * 3` `15% of 80` | The answer. Enter copies it |
| `10 km in miles` `72f` | The same for units |
| `C:\Users\` `~\Downloads\` | What's in that folder. Tab completes |
| `github.com` | That site in your browser |
| `> ipconfig` | Runs it in a terminal |

For plain words, a web search is always one of the choices. It learns, too: apps, files and settings you pick move up, most of all for the same letters.

## Keyboard

| Key | Does |
| --- | --- |
| `Win+Space` | Open or close |
| `Enter` | Open what's selected |
| `Ctrl+Enter` | Show it in its folder |
| `Ctrl+Shift+Enter` | Run it as administrator |
| `Ctrl+C`, with no text marked | Copy its path |
| `Ctrl+1` to `Ctrl+8` | Open that row |
| `Tab` / `Shift+Tab` | Only apps, files, folders, windows or settings |
| `Right` / `Left`, at the end of the text | Show or hide the preview |
| `Down`, with nothing typed | What you use most |
| `Ctrl+,` | Settings |
| `Esc` | Clear, then close |

Right-click a row to open it, show it in its folder, copy its path, or make spotlight forget that you picked it.

While a new search runs, clicking an old row or pressing its numbered shortcut has no effect. Enter can wait for the new search to finish.

## In the terminal: `vsp`

```powershell
vsp budget               # what the window would show
vsp --files --paths tax  # only paths, one per line, for scripts
vsp --time report        # also how long it took
```

`vsp --help` lists the rest. For a path such as `~\Downloads\`, `--files` shows only files. The `--folders` option includes the folder itself and its subfolders. App, window and settings filters return no results for paths.

Searches can start from a saved index. The CLI allows up to 150 ms in total to confirm previously picked paths and omits any still unverified at that point. The `--index` option waits for a fresh scan. If the indexer fails to start or the wait reaches 15 minutes, `vsp` prints a diagnostic and exits with status 1.

## How fast is it?

On the developer's PC, with 2.1 million files and folders on four drives:

- It opened within **35 ms** of pressing Win+Space, or 20 ms with **Glass** switched off.
- Searches took **2 to 18 ms**.
- Reading all drives took **20 seconds**. That happens in the background, and a saved list is used until it's done.
- It used no measurable processor time while waiting, and about **250 MB** of memory, a good part of it for the list of files.

The Windows Search measurement included query submission and retrieval of up to eight rows from a different index of 228,000 files. Spotlight measured only internal search time, so these times cannot establish a speed ratio. Windows Search used 145 MB while waiting. [How this was measured](../docs/performance.md).

`vsp --time` gives you the numbers for yours.

## Good to know

- **Win+Space** normally switches keyboard layouts. While this runs, use Alt+Shift for that, or choose Alt+Space or Ctrl+Space in Settings.
- **It may not open while a window that runs as administrator is in front.** Windows hides the keys you press there from normal programs.
- **Folders open in [vocs-explorer](../vocs-explorer/)** if you have it. Open it once and press Win+Space while it's there, or keep both files in the same folder. From then on spotlight knows where it is. You can switch this off in Settings.
- **It searches names, not what's inside files.**
- **Network and USB drives are left out.** So is what's in folders like `node_modules` and `.git`. You can change that list in Settings.
- **Recent files** use a background availability check, including paths on network shares. A disconnected item can remain visible until the check finishes. Local searches continue while it runs.
- **What you type stays on your PC** unless you choose the web search or a web address, or type a network path such as `\\server\share\`, which asks that server what's there.
- **Settings** and what you picked live in `%APPDATA%\vocs-spotlight`, the list of files in `%LOCALAPPDATA%\vocs-spotlight`. Set `VOCS_SPOTLIGHT_CONFIG` to keep them somewhere else.
- **The glass** shows your screen as it was when the window opened, so a video behind it stands still. That picture stays in memory and is gone when the window closes. **Settings → Glass** switches it off.
- **Themes:** the same seven dark and five light as vocs-taskmgr, and it can follow Windows.
- **To remove it,** turn off **Start with Windows**, choose **Exit** on its icon in the notification area, then delete the file and both folders.

## Build from source

You need [Rust](https://rustup.rs) 1.99 or newer with its GNU toolchain, and the WinLibs compiler:

```powershell
winget install BrechtSanders.WinLibs.POSIX.UCRT
rustup toolchain install stable-x86_64-pc-windows-gnu
```

Then, in a new terminal:

```powershell
git clone https://github.com/vocsong/vocs-win-tools
cd vocs-win-tools\vocs-spotlight
cargo +stable-x86_64-pc-windows-gnu build --release
```

You'll find `vocs-spotlight.exe` and `vsp.exe` in `target\release`.

| Folder | Holds |
| --- | --- |
| `src/sys` | Everything that talks to Windows |
| `src/model` | The list of files, matching, ranking, sums and units |
| `src/ui` | The window, built with [egui](https://github.com/emilk/egui) |
| `src/bin/vsp.rs` | The command line |

## License

[MIT](../LICENSE)
