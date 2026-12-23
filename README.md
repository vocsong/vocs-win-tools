# vocs-win-tools

The Windows tools you use all day, rebuilt to be simple and fast. Written in Rust.

## Download and use

1. Download **[vocs-win-tools.exe](https://github.com/vocsong/vocs-win-tools/releases/latest/download/vocs-win-tools.exe)** and double-click it.
2. Choose **Install** next to the tools you want. From then on, it also shows what's new and updates them.

Only want one? Every tool is a single `.exe` that also works by itself: [vocs-taskmgr](https://github.com/vocsong/vocs-win-tools/releases/latest/download/vocs-taskmgr.exe), [vocs-explorer](https://github.com/vocsong/vocs-win-tools/releases/latest/download/vocs-explorer.exe), [vocs-spotlight](https://github.com/vocsong/vocs-win-tools/releases/latest/download/vocs-spotlight.exe), [vocs-doctor](https://github.com/vocsong/vocs-win-tools/releases/latest/download/vocs-doctor.exe). There's no account and nothing else to set up.

> [!NOTE]
> The programs aren't code-signed, so Windows may show "Windows protected your PC" the first time. Choose **More info**, then **Run anyway**.

![vocs task manager, with five live numbers above a plain list of what's running](vocs-taskmgr/docs/processes.png)

## The tools

| Tool | What it's for | Status |
| --- | --- | --- |
| [**vocs-taskmgr**](vocs-taskmgr/) | A task manager that shows more and tells you what's wrong | Ready |
| [**vocs-explorer**](vocs-explorer/) | A file explorer that previews nearly everything | Ready |
| [**vocs-spotlight**](vocs-spotlight/) | Press Win+Space to find apps, files and settings | Ready |
| [**vocs-doctor**](vocs-doctor/) | A check-up for the whole PC: what's wrong, why, and what to do | Ready |
| [**vocs-win-tools**](vocs-win-tools/) | Installs the others and keeps them up to date | Ready |

Each one stands alone. Take only what you want.

## How fast?

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/performance-dark.svg">
  <img alt="vocs-explorer against Windows' own tools: deletes one 6,000-file tree 18 times faster than shell deletion, finds a word inside files 15 times, finds files by name 11 times, adds up folders 10 times, lists a folder 3.3 times and opens a window 1.9 times faster." src="docs/performance-light.svg">
</picture>

- **vocs-taskmgr** needed half the memory of the Windows Task Manager (100 MB against 208 MB) and a seventh of its processor time.
- **vocs-spotlight** searched the names of 2 million files and folders in about 4 ms. It does need more memory than Windows Search while it waits: 257 MB against 145 MB.

That was one busy PC, so yours will differ. [All numbers, how they were measured, and how to do it yourself](docs/performance.md).

## What they have in common

- **Simple.** One window, few buttons. The details are there when you ask for them.
- **Functional.** Less on screen doesn't mean less you can do. Search, keyboard and right-click go deep.
- **Fast.** Native Rust, with no browser engine inside. Slow work stays off the window's thread, so the window doesn't wait for it.
- **Preview first.** You should see what something is before you open it, end it or delete it.
- **Private.** No telemetry and no account.

## Build from source

You need Windows, [Rust](https://rustup.rs) 1.99 or newer with its GNU toolchain, and the WinLibs compiler:

```powershell
winget install BrechtSanders.WinLibs.POSIX.UCRT
rustup toolchain install stable-x86_64-pc-windows-gnu
```

Then, in a new terminal:

```powershell
git clone https://github.com/vocsong/vocs-win-tools
cd vocs-win-tools\vocs-taskmgr
cargo +stable-x86_64-pc-windows-gnu build --release
.\target\release\vocs-taskmgr.exe
```

Every tool is its own Cargo project in its own folder, so there's nothing to build at the top level.

Merging a change into `main` publishes the tools it changed. [How that works](vocs-win-tools/#for-developers).

## License

[MIT](LICENSE)
