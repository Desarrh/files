# Files for AI agents

`Files.exe --api '<json>'` talks to the Files window that is already open. It prints one line of JSON on standard
output and exits. It never opens a window.

It can read what is on screen, search file names, open a folder and show a file. It cannot write, rename, move or
delete anything. Vault files (`.coffre`) are treated as if they did not exist.

## Commands

| Request | What it does |
|---|---|
| `{"cmd":"state"}` | Windows, tabs, current folder, filter, selected files, state of the search index |
| `{"cmd":"search","query":"invoice","limit":20}` | File and folder names on all fixed drives, best match first. `query`: 2 characters or more. `limit`: 1 to 200, 20 by default |
| `{"cmd":"open","path":"C:\\Projects"}` | Opens a folder: the tab that already shows it, or a new one (a new window if tabs are turned off) |
| `{"cmd":"reveal","path":"C:\\Projects\\a.txt"}` | Shows a file or folder inside its parent folder, selected and highlighted |

`open` and `reveal` leave the user's current window in front. Add `"focus":true` only if the user asked to see Files
now. Relative paths are resolved from the folder the command runs in. Unknown commands and unknown fields are refused.

## Answers

```json
{"ok":true,"schema":1,"app":"Files","version":"0.19.0",
 "index":{"files":1970000,"built_at":1797600000,"scanning":false},
 "windows":[{"id":1,"active":true,"mode":"desktop","view":"list","active_tab":0,
   "tabs":[{"path":"C:\\Projects","kind":"folder","loading":false,"filter":"",
            "selection":["C:\\Projects\\a.txt"],"selection_count":1}]}]}
```

```json
{"ok":true,"schema":1,"query":"invoice",
 "results":[{"path":"C:\\Docs\\Invoice.pdf","name":"Invoice.pdf","is_dir":false,"size":48213,"modified":1797600000}]}
```

```json
{"ok":true,"schema":1,"window":1,"tab":2,"folder":"C:\\Projects","revealed":"C:\\Projects\\a.txt"}
```

```json
{"ok":false,"schema":1,"error":{"code":"not_found","message":"not found: C:\\nope"}}
```

- The output is plain ASCII: accented letters come as `\u00e9`, so it survives any console code page.
- `windows` lists every open window; `active` is the last one used, and the one that gets new tabs. A window keeps its
  `id` until it is closed.
- Dates are Unix seconds. `size` is `null` for a folder.
- `kind` is `folder`, or `recent` for the Recent tab (its `path` is `null`).
- `mode` is `desktop` or `dev`; `view` is `list`, `grid` or `map`.
- `selection` holds at most 200 paths; `selection_count` is the real number.
- `index` is `null` when global search is turned off. The index is rebuilt every 6 hours: a file created since then
  may be missing.
- Fields may be added. `schema` goes up only if an existing field changes or disappears.

## Exit codes

| Code | Meaning | `error.code` |
|---|---|---|
| 0 | Done | |
| 1 | Understood, but not possible | `not_found`, `not_a_folder`, `index_off`, `index_not_ready` |
| 2 | Bad request | `bad_request` |
| 3 | Files is not open | `not_running` |
| 4 | No answer within 10 s (a menu is open, or Files is busy) | `no_answer` |

## Quoting

Files is a window application, so capture or pipe its output; typed alone in a console, it prints nothing.

```powershell
# PowerShell 7
$r = Files.exe --api '{"cmd":"state"}' | ConvertFrom-Json
# Windows PowerShell 5.1 mangles inner quotes: send the request on standard input (write accents as \u00e9)
$r = '{"cmd":"search","query":"size:>1gb"}' | Files.exe --api - | ConvertFrom-Json
```

```bash
Files.exe --api '{"cmd":"reveal","path":"C:\\Projects\\a.txt"}'
echo '{"cmd":"search","query":"invoice"}' | Files.exe --api -   # request on standard input
```

## To paste in your agent's instructions

> Files (file explorer) can be driven with `Files.exe --api '<json>'`. Use `{"cmd":"state"}` to know which folder and
> files the user is looking at ("this file", "this folder"), `{"cmd":"search","query":"…"}` to find a file anywhere on
> the PC, `{"cmd":"reveal","path":"…"}` to show the user a file you just made. It is read-only: use your own tools to
> change files. Exit code 3 means Files is not open.
