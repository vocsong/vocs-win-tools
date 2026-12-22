# vocs-explorer

Status: built without a sign-off gate, as asked ("dont ask just do it") · 2026-12-22

A file explorer for Windows that is quieter and faster than the one that comes with it, and that
previews nearly everything. A sibling of vocs-taskmgr: same language, same toolkit, same themes.

## Settled decisions

1. Rust and egui with OpenGL, like vocs-taskmgr. Windows does what it already does well: PDF pages,
   films, camera formats, thumbnails, SQLite, copying with its own progress and questions.
2. One window with a sidebar, a list or tiles, and a preview. No ribbon, no dual pane.
3. Searching is one box. It filters the folder at once and carries on below it by itself.
4. Everything except erasing for good can be undone. Undo never touches what was there before.
5. Looking at a file never runs it, never changes it, never downloads it and never uses the network.
6. The palettes are copied from vocs-taskmgr for now. Sharing them is a refactor of its own.

## Behaviour

| id | what | proof |
| --- | --- | --- |
| B1 | Typing filters here and finds below. Enter opens, Tab or an arrow key goes to the files, Escape clears | interface test |
| B2 | `ext: kind: size: date: text:`, `*`, quotes and `-` narrow a search | unit test |
| B3 | Copy, move, rename (one or many), delete, new, compress, extract; all but erase can be undone | tests on real files |
| B4 | Files go to and come from other programs by clipboard and by dragging | tests of the data given and taken; the gesture itself by hand |
| B5 | Every kind of file shows something, also when it is broken or lies about what it is | interface and unit tests |
| B6 | Space shows a file in the whole window, arrows go on to the next | interface test |
| B7 | Changes from outside appear by themselves and keep the selection | interface test |
| B8 | 100,000 files stay quick. An idle window is not drawn again; only how full the drives are is looked up once a minute | interface tests |
| B9 | Usable by keyboard and by screen reader, in every theme and size | interface tests |

Previews: pictures (with SVG, PSD, moving ones, and whatever Windows has a codec for), films and
music, PDF, text and code, Markdown, HTML, notebooks, CSV, Excel, Parquet, SQLite, NumPy, Word,
PowerPoint, OpenDocument, EPUB, RTF, mail, archives, fonts, 3D models (STL, OBJ, PLY, 3MF, GLB),
programs, shortcuts, folders by size, and the bytes of everything else. Of documents the text is
shown, not the layout.

## Out of scope

- Replacing Explorer as the default, Win+E, the desktop
- Preview handlers of other programs (old `.doc`, `.ppt`, `.msg`)
- Network places without a drive letter in the sidebar, libraries, tags
