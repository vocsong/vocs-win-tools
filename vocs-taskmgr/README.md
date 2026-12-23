# vocs-taskmgr

A task manager for Windows that shows more and doesn't make you wait. Written in Rust.

## Download and use

1. Download **[vocs-taskmgr.exe](https://github.com/vocsong/vocs-win-tools/releases/latest/download/vocs-taskmgr.exe)**.
2. Double-click it.
3. Start typing to find a process. Press **Delete** to end it.

No installer needed. If Windows says it "protected your PC", choose **More info**, then **Run anyway**. The program isn't code-signed.

[vocs-win-tools](../vocs-win-tools/) can install it too, and keeps it up to date.

**Want it on Ctrl+Shift+Esc?** Put the file somewhere permanent, then turn on **Settings → Open with Ctrl+Shift+Esc**. It asks for administrator rights once. If a different program already owns the shortcut, turn that replacement off first.

![The process list, with live graphs for the selected program on the right](docs/details.png)

## What you can do

| Page | What it answers |
| --- | --- |
| **Processes** | What's running, and what is it costing me? Group by app, tree, folder or user. |
| **Performance** | How busy are the processor, memory, disks, network and graphics card? Point at a chart to see who was busy at that moment, up to an hour back. |
| **Network** | Who's listening on port 3000, and can other computers reach it? |
| **Insights** | What's wrong, and what can I do about it? |
| **Services** | Which Windows services are running? Start or stop them. |
| **Startup** | What starts with Windows? Switch it off. |
| **File locks** | Which program is using this file? Drop the file on the window to find out. |
| **Activity** | What started, ended, crashed or froze while I wasn't looking? |

![The performance page, with a chart for each part of the PC](docs/performance.png)

### See it before you end it

Select a process and everything about it appears beside the list: live graphs, command line, working folder, signature, ports, and what started it. More tabs show its threads, modules, handles, connections and environment.

From there or the right-click menu you can end it, close its window, suspend it, restart it with the same command, change its priority or processors, open a terminal in its folder, or save a memory dump. Priority and processor choices can be applied every time the program starts.

**End tree** always asks. It targets only the listed process identities, even if another child appears before you confirm. Programs opened from the Windows desktop stay outside Explorer’s tree. File lock actions become unavailable if a process exits or its ID is reused. Run the search again to see the new owners.

If Windows cannot provide a process list, the app marks the last reading stale. It keeps the history and waits for a valid reading before processing changes.

**Startup** shows whether a boot or logon trigger is active. For a task with other schedules, the switch edits just the startup triggers. If the entire task is off or the change needs credentials, review that task directly in Windows Task Scheduler.

### Plain at first, more when you want it

The list starts with six columns: name, CPU, memory, disk, network and GPU. The **…** menu has dozens more under **Choose columns**. On the performance page, **Details** opens everything a card knows.

### Insights in plain words

It watches for trouble that lasts, so a short burst of work won't raise an alarm. It looks for:

- memory that's nearly full, and programs that keep growing
- programs that are frozen, crash repeatedly or look stuck in a loop
- dev tools left behind after their terminal closed, still holding ports
- disks that are slow, full or wearing out
- processors and graphics cards that are running hot or held back

## Search

Plain words match names, paths, folders, command lines and window titles. Fields narrow it down:

| Type | To find |
| --- | --- |
| `node vite` | Both words, anywhere |
| `port:3000` | Whoever is listening on that port |
| `cpu>5` `mem>500m` `disk>1m` `gpu>10` | Heavy users |
| `cwd:project` `cmd:--watch` | By working folder or command line |
| `age<5m` | Started in the last five minutes |
| `is:orphan` `is:hung` `is:admin` `is:app` | By state |
| `chrome \| edge -is:app` | Either word, but without a window |

## Keyboard

| Key | Does |
| --- | --- |
| Just type | Search the current page |
| `Enter` | Show or hide details |
| `Delete` / `Shift+Delete` | End the process / its whole tree |
| `Ctrl+1` to `Ctrl+9` | Switch page |
| `Ctrl+N` | Run a new task |
| `Pause` | Freeze the numbers |
| `Ctrl+Plus` / `Ctrl+Minus` | Bigger / smaller |
| `F1` | Every shortcut and search field |

## In the terminal: `vtm`

The same engine, for terminals and scripts. Download **[vtm.exe](https://github.com/vocsong/vocs-win-tools/releases/latest/download/vtm.exe)** and put it in a folder on your `PATH`.

```powershell
vtm                      # busiest processes first
vtm node "cpu>1"         # search, same language as the app
vtm ports 3000           # who's listening on 3000
vtm kill-port 3000       # end them, after asking
vtm locks .\build        # who's using this folder
vtm insights             # watch for 30 seconds, then say what's wrong
vtm ps --json            # for scripts
```

For process termination, blank filters, unfinished predicates, empty alternatives and filters that only leave something out, such as `-chrome`, are rejected even with `--yes`. Preview your filter with `vtm ps` before using it in a script.

Quote anything with `<`, `>` or `|`, or your shell will take it for itself. `vtm help` lists every command.

## How fast is it?

A full refresh of 720 processes typically took **24 ms** on the developer's PC, and searching, sorting and building the tree took **0.4 ms**. Measuring runs on its own thread, so the window doesn't wait for it. Run `vtm bench` to get the numbers for yours.

Open beside the Windows Task Manager, it needed **100 MB** of memory instead of 208 MB, and **3%** of one processor core instead of 23%. [How this was measured](../docs/performance.md).

## Good to know

- **Administrator rights are optional.** Without them, Windows hides some details of services and other users' programs. **Settings → Run as administrator** shows the rest.
- **History stays in memory** and is gone when you quit. Turn on **Keep running when closed** to keep recording in the notification area.
- **Settings** live in `%APPDATA%\vocs-taskmgr\config.json`. Set `VOCS_TASKMGR_CONFIG` to keep them somewhere else.
- **Themes:** seven dark and five light, and it can follow Windows.
- **To remove it,** first turn off **Open with Ctrl+Shift+Esc** and **Start with Windows** in Settings. Then quit and delete the file and the settings folder.

## Build from source

You need [Rust](https://rustup.rs) 1.99 or newer with its GNU toolchain, and the WinLibs compiler:

```powershell
winget install BrechtSanders.WinLibs.POSIX.UCRT
rustup toolchain install stable-x86_64-pc-windows-gnu
```

Then, in a new terminal:

```powershell
git clone https://github.com/vocsong/vocs-win-tools
cd vocs-win-tools\vocs-taskmgr
cargo +stable-x86_64-pc-windows-gnu build --release
```

You'll find `vocs-taskmgr.exe` and `vtm.exe` in `target\release`. Building with Rust's MSVC toolchain may work too, but hasn't been tried.

| Folder | Holds |
| --- | --- |
| `src/sys` | Everything that talks to Windows |
| `src/model` | Sampling, history, search and insights |
| `src/ui` | The window, built with [egui](https://github.com/emilk/egui) |
| `src/bin/vtm.rs` | The command line |

## License

[MIT](../LICENSE)
