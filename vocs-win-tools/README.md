# vocs-win-tools

One small window for all the tools in this repo. Install them, see what's new, and update with one click. Written in Rust.

![The dashboard: one tool has an update, one is being installed](docs/tools.png)

## Download and use

1. Download **[vocs-win-tools.exe](https://github.com/vocsong/vocs-win-tools/releases/latest/download/vocs-win-tools.exe)** and double-click it.
2. Choose **Install** at the top to keep it, then **Install** next to the tools you want.

If Windows says it "protected your PC", choose **More info**, then **Run anyway**. The programs aren't code-signed.

## What it does

- **Updates.** It shows which version you have, which one there is, and what changed. **Update all** does them in one go.
- **Without getting in the way.** Tools in the background restart by themselves. An open vocs-explorer stays open until you say so, as you may be in the middle of something.
- **Start with Windows**, for the tools that work in the background.
- **Tell me about updates**, in Settings: looks a few times a day and shows a note. Nothing is installed by itself.
- **Uninstall** keeps your settings. Close running command-line companions first. If vocs Task Manager handles the Windows shortcut, restore the Windows default in its settings before uninstalling.
- **Recovery.** The installer records all executables in a pending change together. Reopening it restores the previous set after an interruption. A partial installation offers **Repair**. During a self-update, new requests pause until the new window is ready.

Tools also get an entry in the Start menu, so Windows and vocs-spotlight find them.

## Good to know

- Everything is in `%LOCALAPPDATA%\Programs\vocs-win-tools`. It needs no administrator rights.
- Every download is checked against the SHA-256 of its release before anything is replaced. If something goes wrong halfway, the old version stays. The check protects against damaged downloads. It can't protect you if somebody takes over the GitHub account.
- It only talks to GitHub: when it opens, once an hour while it's open, and a few times a day if you want to be told about updates.
- **To remove it,** uninstall the tools, turn off **Tell me about updates**, close it, and delete that folder, `%APPDATA%\vocs-win-tools` and the **vocs** folder in the Start menu.

## For developers

**Merging is publishing.** When a change to a tool is merged into `main`, GitHub tests all four tools and publishes the changed builds only after the checks pass. A few minutes later it shows up here as an update.

- The version is the first two numbers in the tool's `Cargo.toml`, then how many commits changed it, including the icons it embeds. You never have to raise it.
- What it says under "What's new" is the first line of those commits, so write it for people.
- Tools that didn't change are carried over as the very same files.
- Changes to only a README, `docs` or UI tests don't publish anything.

**Installed tools and the ones you build don't mix.** If the copy you just built is the one that starts with Windows, installing the tool replaces it there. Other copies are left alone, and are named in the window.

**A new tool** needs its own folder with a `Cargo.toml` and an entry in [`publish/catalog.json`](../publish/catalog.json). It then appears in everybody's window, without an update of vocs-win-tools.

| In the catalog | Means |
| --- | --- |
| `files` | The program first, then others that belong to it |
| `quiet` | The argument that starts it without a window. Only these can start with Windows |
| `stop` | `end`: can be ended and started again at any time. `ask`: only when somebody says so |

To try out a release without touching what's installed:

```powershell
python publish/publish.py build --out dist
python -m http.server 8123 --bind 127.0.0.1 --directory dist
# In another terminal:
$env:VOCS_WIN_TOOLS_HOME = "$env:TEMP\vocs-trial"
$env:VOCS_WIN_TOOLS_SOURCE = "http://127.0.0.1:8123/tools.json"
.\vocs-win-tools\target\release\vocs-win-tools.exe
```

`build` writes the versions into `Cargo.toml` and `Cargo.lock`. Don't commit that.

| Folder | Holds |
| --- | --- |
| `src/sys` | Everything that talks to Windows |
| `src/model` | The list of tools, replacing programs, and what to do next |
| `src/ui` | The window, built with [egui](https://github.com/emilk/egui) |
| `../publish` | What makes a release |

It's built like the [other tools](../README.md#build-from-source).

## License

[MIT](../LICENSE)
