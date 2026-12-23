# How fast is it?

These measurements came from one Windows PC. Each row describes its workload. Search-index latencies have different timing boundaries.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="performance-dark.svg">
  <img alt="Bars that show how many times faster vocs-explorer does each task than Windows' own tool. The table below has every number." src="performance-light.svg">
</picture>

<!-- table -->
| What | Tool | Here | Windows | |
| --- | --- | --- | --- | --- |
| List a folder with 5,000 entries | explorer | 3.0 ms (2.9 ms to 3.5 ms) | 10 ms (9.6 ms to 12 ms), Windows shell | **3.3× faster** |
| Find files by name in a source tree | explorer | 77 ms (74 ms to 81 ms) | 852 ms (831 ms to 875 ms), dir /s | **11.1× faster** |
| Find a word inside source files | explorer | 298 ms (265 ms to 373 ms) | 4.5 s (4.3 s to 4.9 s), findstr /s | **15.0× faster** |
| Add up a source tree | explorer | 216 ms (202 ms to 233 ms) | 863 ms (769 ms to 1.0 s), robocopy /l | **4.0× faster** |
| Delete one tree of 6,000 small files | explorer | 267 ms (260 ms to 412 ms) | 4.8 s (4.6 s to 6.3 s), Windows shell | **18.0× faster** |
| Open a folder in a new window | explorer | 343 ms (324 ms to 358 ms) | 635 ms (614 ms to 642 ms), Explorer, already running | **1.9× faster** |
| Find files by part of their name, from an index | spotlight | 3.9 ms (2.3 ms to 6.4 ms) | 104 ms (89 ms to 165 ms), Windows Search | Different scopes and timings |
| Memory of the search box, waiting | spotlight | 257 MB | 145 MB, Windows Search | 1.8× more |
| Memory of the task manager | taskmgr | 100 MB (100 MB to 106 MB) | 208 MB (207 MB to 208 MB), Task Manager | **2.1× less** |
| Processor time of the task manager, of one core | taskmgr | 3.1% (2.9% to 3.9%) | 22.8% (20.7% to 24.9%), Task Manager | **7.4× less** |
<!-- end -->

The first number is the middle one of all runs. The quickest and slowest are in brackets.

## Where Windows is just as good, or better

- **Memory of the search box.** vocs-spotlight keeps the names of all files in memory. That's what makes it quick, and it costs more than Windows Search needs while it waits.
- **Copying and moving** isn't faster in vocs-explorer. It hands that to Windows, together with its questions about files that already exist.
- **Few files.** Most of these gains come from many threads sharing the work. With a handful of files, nobody would notice.

## Why these are faster

| | What Windows does | What these do |
| --- | --- | --- |
| Searching | One folder after the other | Up to 24 threads share the folders |
| Adding up | One folder after the other | Up to 4 threads share the folders, to leave the processor to others |
| Deleting one nested tree | One file after the other | Up to 16 threads, and files are opened from their folder instead of by their whole path |
| Search box | Asks a database that also knows what's inside files | Goes through all names in memory |

That also says when to expect less. On a slow hard disk the disk is the limit, and more threads don't help much.

## How it was measured

- **The PC:** Intel Core i7-14700K with 20 cores, 64 GB of memory, NVMe SSDs, Windows 11 Pro, with Defender switched on.
- **It was busy.** Other programs kept the processor about 70% busy all the time. Both sides had to live with that. On a quiet PC the numbers will be different.
- **Taking turns.** The Explorer comparisons alternate order over five timed trials. Read and launch tests also use an untimed warm-up. The deletion test creates a fresh tree each time.
- **Validation.** The archived run checked only final counts for the read tests. The current harness checks every pair, including warm-up. Search paths and logical byte totals must match. The System32 listing allows a 2% count difference for shell-specific entries.
- **Tree deletion.** The 267 ms and 4.8 s observations cover one synthetic recycled directory containing 6,000 nested files against ordinary Windows shell deletion. They do not measure the Empty Recycle Bin command or 6,000 separate recycled items. The current fixture also removes the matching metadata file on the shell side.
- **The source tree** is a folder with 45,763 files of Rust code. Adding it up was measured again a day later, when it had 52,770.
- **Opening a window.** The archived timing stopped at the first visible window. The current script includes the time to confirm that a new Windows Explorer window displays the exact scratch folder. It rechecks the folder before closing the window and discards ambiguous pairs. Explorer already runs as part of the desktop.
- **The task managers** were both open and visible on their first page, with about 700 processes running, three times for eight seconds.
- **Indexed search.** Spotlight measured 3.9 ms inside its search engine over an index of 2,049,351 files and folders. The 103.5 ms Windows Search measurement includes submitting the query and fetching up to eight rows from 227,932 indexed files. The match rules and result limits differ. The archived result counts were placeholders. The script now records the number of returned paths across timed trials and uses a temporary Spotlight index. These observations cannot establish a speed ratio.
- **How fast the task manager opens** isn't compared. Windows gives its own administrator rights, and a normal program can't close it again. vocs-taskmgr took 311 ms.
- **One PC is one PC.** These aren't promises for yours.

## Measure it yourself

```powershell
cd vocs-explorer
cargo +stable-x86_64-pc-windows-gnu test --release --lib bench -- --ignored --nocapture --test-threads 1
```

It works on your own `.cargo` folder, reads only, and deletes nothing but files it made itself. For the rest, build all three tools, put the `.exe` files in one folder, and run this from the top of the repo:

```powershell
powershell -ExecutionPolicy Bypass -File bench\apps.ps1 -Bin <that folder>
```

Windows open and close by themselves for a few minutes. In a terminal with administrator rights it also compares how fast the task managers open. The raw numbers from above are in [`bench/results`](../bench/results/), and `python bench/report.py <file>` turns such a file into the chart and the table.
