# vocs-spotlight

Press **Win+Space**, type, go. One search box for your apps, files and settings on Windows. Written in Rust.

## Download and use

**It's in development, so there's nothing to download yet.** The plan is the same as for the other tools: download `vocs-spotlight.exe`, double-click it, then press **Win+Space**.

Until then, try [vocs-taskmgr](../vocs-taskmgr/).

> [!NOTE]
> Everything below is the plan, not a list of what works today. It may change.

## The idea

- **One box.** It appears when you call it and leaves when you're done.
- **Keyboard first.** Find it, preview it and open it without touching the mouse.
- **Learns.** What you pick often moves up the list.
- **Preview before you open.** See a thumbnail, the first lines of a text file, or the basic facts.

## What it's planned to find

| Type | To get |
| --- | --- |
| An app's name | The app, including Store apps |
| A file or folder's name | Anything on your fixed drives, by name (it won't search inside files) |
| A window's title | That window, if it's open |
| A setting | The right page of Windows Settings |
| `lock`, `sleep`, `restart` | The command, done |
| A sum or a unit | The answer |
| A path or web address | That place, opened |
| Anything else | A web search in your browser |

## Planned keys

| Key | Does |
| --- | --- |
| `Win+Space` | Open the box |
| `Enter` | Open what's selected |
| `Ctrl+Enter` | Show it in its folder |
| `Ctrl+Shift+Enter` | Run it as administrator |
| `Tab` | Change what's searched |
| `Right` | Preview |
| `Ctrl+,` | Settings |
| `Esc` | Clear, then close |

Windows normally uses Win+Space to switch keyboard layouts. While vocs-spotlight runs, it's planned to take that shortcut over.

There'll also be a command line version, `vsp.exe`.

## License

[MIT](../LICENSE)
