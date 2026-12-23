# vocs-doctor

Status: signed off ("yes build it as its own app tool, go wild making it as good as you can") · 2026-12-23

A check-up for a Windows PC. It looks at everything Windows will tell, says in plain words what is
wrong, what that rests on and what to do about it. vocs-taskmgr watches what happens now. This one
examines the whole PC and its last 30 days.

## Settled decisions

1. An app of its own, `vocs-doctor.exe`, with `vdr.exe` for terminals. Installed by vocs-win-tools.
2. Seven areas: stability, drivers, security, performance, storage, network, Windows.
3. Clues that belong together become one finding. Five blue screens, crashes in unrelated programs
   and memory above its standard speed are one diagnosis, not seven warnings.
4. Malware: Windows' own antivirus does the scanning. This one checks that it is on, and points at
   things that start by themselves and look wrong. It never says that a PC is clean.
5. Nothing is changed without a click, and what exactly will be changed is shown before that. What
   can be undone can be undone from the app. No registry cleaning, no "boosters", no score.
6. Results stay on the PC. The connection test only runs when it is started.
7. One pull request. Every merge publishes, and half a doctor should not be published.

Defaults: it checks by itself when it opens, because looking changes nothing. Themes, fonts and the
Windows helpers are copied from vocs-taskmgr, as vocs-explorer did.

## Rules for every check

- It only looks. It never waits for the network, and never keeps a drive or a program busy.
- What could not be read is said to be unknown, never fine. If administrator rights would help, it
  says so.
- A finding has evidence that somebody can look up, and a next step. A healthy PC has none.
- Facts about products (processors, drive firmware, support dates) come from their makers and carry
  their source in the code.

## Behaviour

| id | what | proof |
| --- | --- | --- |
| B1 | Opening it checks the PC in seconds, and shows what is wrong, the worst first | interface test, and by hand on this PC |
| B2 | Every finding says what it rests on, what it means and what to do | a test over all findings of a made-up PC |
| B3 | A healthy PC gets no findings, and what could not be read is listed as unknown | unit tests |
| B4 | Blue screens become one diagnosis with ranked suspects. As administrator it names the driver from the crash dump | unit tests, and a real dump with known values from rizin's test files |
| B5 | The timeline shows 30 days of crashes, errors, updates and changes, and what changed before trouble began | interface and unit tests |
| B6 | "All checks" lists every check with what was seen, also the good ones | interface test |
| B7 | Tests for the memory, the processor, a drive and the connection run in the app and find planted faults | unit tests with planted faults |
| B8 | Windows' own repairs and scans run from the app, show their output and can be stopped | interface test, by hand |
| B9 | A change is shown in full before it is made, and can be undone where Windows allows it | unit and interface tests |
| B10 | The next check-up says what is new and what is gone | unit test |
| B11 | A report can be copied or saved, without names of people, PCs, networks and folders of the user | unit test |
| B12 | `vdr` prints the same as text or JSON, and its exit code says whether something is wrong | tests of the program itself |
| B13 | What it reads agrees with what Windows' own tools say | tests against PowerShell |
| B14 | Usable by keyboard and screen reader, in every theme and size | interface tests |

## Test seams

- Checks are pure functions from facts to findings. Made-up facts test every rule and its limits.
- Readers are tested on the PC that runs the tests, and against Windows' own tools. They are not
  proof for other PCs: laptops, SATA drives, AMD processors and Wi-Fi are only covered by made-up
  facts.
- The window runs off-screen with a made-up PC, as in the other tools.

## Prior art

Insights, the window and the test harness of vocs-taskmgr. Installing and publishing of
vocs-win-tools: an entry in the catalog is enough.

## Slices

Commits of one pull request, in this order. Each one builds and passes its tests.

- [ ] S1 The program, its readers for events, WMI, registry and hardware, and the engine that runs checks
- [ ] S2 Stability: what happened, crash dumps, the diagnosis
- [ ] S3 Drivers and storage
- [ ] S4 Security
- [ ] S5 Performance, network and Windows
- [ ] S6 The window: check-up, timeline, all checks, this PC, settings
- [ ] S7 Tests in the app, fixes and undo
- [ ] S8 Report, history, `vdr`, README, icon, catalog

## Out of scope

- A malware engine of its own, removing malware
- Installing drivers or updates by itself
- Watching in the background. vocs-taskmgr does that for what happens now
- Other PCs over the network
