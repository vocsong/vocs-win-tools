# vocs-doctor

A check-up for your Windows PC. It looks at everything Windows will tell, then says in plain words what's wrong, how it knows, and what to do. Written in Rust.

## Download and use

1. Download **[vocs-doctor.exe](https://github.com/vocsong/vocs-win-tools/releases/latest/download/vocs-doctor.exe)**.
2. Double-click it. A few seconds later you see what it found, the worst first.
3. Open a finding to see what it rests on and what to do about it.

No installer needed. If Windows says it "protected your PC", choose **More info**, then **Run anyway**. The program isn't code-signed.

[vocs-win-tools](../vocs-win-tools/) can install it too, and keeps it up to date.

![Four blue screens, the driver behind them, and when it was installed](docs/check-up.png)

## What it checks

77 checks in seven areas. The page **All checks** lists every one with what it saw, also when all is well.

| Area | For example |
| --- | --- |
| **Stability** | Blue screens and what's behind them, sudden switching off, errors of the hardware, programs and services that crash |
| **Drivers** | Devices without a driver or with a fault, drivers nobody signed, an old BIOS |
| **Security** | Antivirus and firewall, odd things that start by themselves, programs that pretend to be Windows, remote control, encryption |
| **Performance** | Memory, a processor that's held back, the power plan, a graphics card in the wrong slot, what slows down the start |
| **Storage** | Drives that wear out or fail, known faults of their firmware, damaged file systems, free space |
| **Network** | A bad cable, a network card that loses data, running out of connections, two devices with one address |
| **Windows** | Updates that are off, old or failing, the end of support, restore points |

### Clues become one answer

Four blue screens, a driver in all four crash dumps, and that driver was new the day before the first one: that's one finding with one culprit. For blue screens it weighs the crash dumps, the kinds of errors, what else crashed, what was new, the drives, and memory that runs faster than the processor is made for.

What it can't read, it calls unknown. It never calls it fine.

### See what happened when

![A timeline with blue screens, crashes, trouble, installations and restarts](docs/timeline.png)

The last 30 or 60 days: crashes, errors, updates, new programs and drivers, and restarts. Click a day or a kind to see just that.

## Tests you can start

| Test | What it does |
| --- | --- |
| **Connection** | Finds out where it breaks: on the way to your router, behind it, at the name server, or at the website |
| **Memory** | Fills the free memory with patterns, and looks whether they stay the same |
| **Processor** | Lets every core do sums whose results are known, all together and one by one |
| **Drive** | Writes a file of up to 1 GB, reads it back, compares it, and shows the speed |

It can also start what Windows has itself: scans of the antivirus, checking and repairing the files of Windows, checking a file system, and Windows Memory Diagnostic.

![The way from this PC to a website, with data getting lost behind the router](docs/tests.png)

## Clean up

![What can go, with a tick in front of it, and how much room that gives](docs/clean-up.png)

The page **Clean up** finds what takes up room. Tick what can go, and the bar at the top shows at once how much room that gives. Before anything is removed, you see once more which folders it is about, and which of your files.

| Group | What's in it | Ticked at first |
| --- | --- | --- |
| **Safe to remove** | Temporary files, downloaded updates, the caches of browsers and of the graphics driver | Yes |
| **Has to be downloaded again** | Packages of npm, Yarn, pip, NuGet, Gradle, Cargo, Go and Playwright | No |
| **Only you know** | The recycle bin, crash dumps, error reports, models of Hugging Face | No |
| **Your largest files** | Files of 500 MB and more in Downloads, Desktop, Documents, Pictures, Music and Videos | No |
| **Also large** | New temporary files, the previous version of Windows, hibernation, the disks of Docker. It says how they go, but doesn't remove them | |

- **Temporary files stay for a week.** If anything in a folder changed since then, or a program runs from it, all of that folder stays.
- **Your own files only go to the recycle bin.** If one doesn't fit in there, it stays where it is.
- **Everything else is deleted for good.** There's no undo for that.
- **A browser has to be closed first.** You stay signed in, and bookmarks, passwords and the history stay.

## It changes nothing without asking

Looking changes nothing. Where it can fix something, it first shows exactly what it will run or change. What can be undone is listed in **Settings** with an **Undo** button. Cleaning up is the one thing that can't be.

There's no registry cleaning, no "booster" and no score.

## What it can't do

- **It's no antivirus.** It checks that yours works, and points at things that look wrong. If it finds nothing, that doesn't prove your PC is clean.
- **It doesn't install drivers.** It says which ones are missing and where to look.
- **The memory test only reaches memory that's free.** Windows Memory Diagnostic reaches nearly all of it, but has to restart the PC.
- **It's a second opinion.** A finding can be wrong. That's why each one shows what it rests on.

## In the terminal: `vdr`

The same checks, for terminals and scripts. Download **[vdr.exe](https://github.com/vocsong/vocs-win-tools/releases/latest/download/vdr.exe)** and put it in a folder on your `PATH`.

```powershell
vdr                      # what's wrong with this PC
vdr security             # only one area
vdr all                  # every check, also the good ones
vdr timeline 14          # the last two weeks
vdr test connection      # where does it break?
vdr test memory -t 10m   # for ten minutes
vdr report check-up.md   # to show to somebody, without names
vdr --json               # for scripts
```

The exit code is 0 if nothing needs attention, 1 if something does, and 2 if it couldn't run. `vdr help` lists everything.

## Good to know

- **Everything stays on your PC.** It only sends something for the connection test, when you start it. That one asks your router, your name servers, Cloudflare, Google, Quad9 and Microsoft.
- **Asking for help?** The share button copies the result as text for a forum or an AI, or saves it as a web page. Names of people, PCs and networks are taken out first. Have a look at it before you post it.
- **Administrator rights are optional.** With them it can also read the crash dumps, which name the driver, and see what the antivirus leaves out. Choose **Check as administrator**.
- **Its files** live in `%APPDATA%\vocs-doctor`: the last check-up, your tests, your changes and the settings. Set `VOCS_DOCTOR_HOME` to keep them somewhere else.
- **Themes:** seven dark and five light. The first time, it takes over the look of vocs-taskmgr if you have it.
- **To remove it,** delete the file and that folder.

## How it knows

It reads the event logs, the crash dumps, what drives report about themselves, the devices and their drivers, signatures of what starts by itself, and the settings of Windows. What it knows about products, such as firmware with faults, processors that wear out and the dates when support ends, comes from their makers. The sources are in the code.

Tests compare what it reads with what PowerShell says about the same PC. It was made on one desktop PC with an Intel processor. Laptops, AMD processors and SATA drives are only tested with made-up data so far, so if something looks wrong there, [please say so](https://github.com/vocsong/vocs-win-tools/issues).

## Build from source

You need [Rust](https://rustup.rs) 1.99 or newer with its GNU toolchain, and the WinLibs compiler:

```powershell
winget install BrechtSanders.WinLibs.POSIX.UCRT
rustup toolchain install stable-x86_64-pc-windows-gnu
```

Then, in a new terminal:

```powershell
git clone https://github.com/vocsong/vocs-win-tools
cd vocs-win-tools\vocs-doctor
cargo +stable-x86_64-pc-windows-gnu build --release
```

You'll find `vocs-doctor.exe` and `vdr.exe` in `target\release`.

| Folder | Holds |
| --- | --- |
| `src/sys` | Everything that reads from Windows, or changes something |
| `src/model/checks` | The checks. Each one looks at the facts and says what it makes of them |
| `src/model/diagnose.rs` | What the blue screens have in common |
| `src/model/trial` | The tests of the memory, the processor, a drive and the connection |
| `src/ui` | The window, built with [egui](https://github.com/emilk/egui) |
| `src/bin/vdr.rs` | The command line |

## License

[MIT](../LICENSE)
