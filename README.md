# MahzenTerm

*A terminal with depth.*

Fast, modular, native terminal and workspace for **Linux, macOS and Windows**, written in Rust: a GPU-ready terminal, a real code
editor with language servers, a file explorer, a browser, Git, Docker and Kubernetes panels, and viewers for documents, images and video
in one window. Idle it uses about 20 MB of RAM and no CPU.

![MahzenTerm: file explorer, htop and a code view side by side, with the token card and live status-bar widgets](images/screenshot.png)

## What it does

- **Terminal:** tabs, splits, pane zoom, detach a pane to its own window, search (regex, whole word), clickable links, OSC 8/52/133/7,
  mouse reporting for vim/tmux/htop, 11 themes, live config reload, session restore.
- **Editor:** built-in, VS Code keys. Auto pairs, smart indent, `.editorconfig`, bracket matching, colours for ~60 languages, language
  servers found automatically (completion, signatures, go to definition, all uses, outline, rename, format, problems), several files side by
  side like terminal splits.
- **Projects:** open a folder as the project (`mahzenterm .`), recent projects, one key to Run what the project offers (`cargo run`,
  `npm run dev`, `go test` ...).
- **Browser:** a real one (`Ctrl+Alt+B`): Chrome renders the page (HTML, CSS, JavaScript, video and sound) inside a pane, with tabs,
  bookmarks, downloads that ask first. Plus a light text browser.
- **Workspace:** file explorer with git badges, go to file, find in files, Git panel (stage, commit, branches, diff, push), Docker
  panel, Kubernetes (context, pods, logs, shells; production asks first), profiles, an app store for terminal tools.
- **Viewers (`tf`):** Markdown and code, Word/Excel/PowerPoint/OpenDocument, PDF (zoom), images (Kitty, Sixel, iTerm2), video and audio,
  archives (zip, tar, 7z, rar), SQLite, Parquet, notebooks, EPUB, logs, hex.
- **AI:** floating cards for Claude Code / Codex token use and live sessions (click to jump to the pane).
- **Your own widgets:** scrolling text, command output, clocks and more in the status bar, from `config.toml`.

## Install

Download the archive for your system from the releases page (Linux x86_64, macOS arm64 (Apple Silicon), Windows x86_64): it holds
`mahzenterm` and the helper `tf`; keep them in the same folder. Or build from source:

```sh
cargo build --release -p mahzenterm-app -p mahzenterm-tf     # target/release/mahzenterm-app and tf
```

Open a project from a shell: `mahzenterm .` · `mahzenterm ~/code/app` · `mahzenterm src/main.rs`.

**Optional tools** (each feature says what it needs when it is missing):

| Feature | Needs | Linux | macOS |
|---|---|---|---|
| Browser (`Ctrl+Alt+B`) | Chrome, Chromium, Edge or Brave | your package manager | `brew install --cask google-chrome` |
| Video and audio (`tf play`) | ffmpeg | `apt install ffmpeg` | `brew install ffmpeg` |
| PDF (`tf pdf`) | poppler | `apt install poppler-utils` | `brew install poppler` |
| RAR archives | 7-Zip or unrar | `apt install 7zip` | `brew install sevenzip` |
| Language servers | the server of your language | `rustup component add rust-analyzer`, `npm i -g typescript-language-server pyright`, `gopls`, `clangd` ... | the same; the editor tells you what to install |
| Downloads in the text browser | curl | preinstalled | preinstalled |

Programs started from Finder have a short `PATH`: MahzenTerm adds Homebrew (`/opt/homebrew/bin`, `/usr/local/bin`), MacPorts and `~/.cargo/bin`
for itself and everything it starts, so tools installed with Homebrew are found.

## Keyboard shortcuts

Every action is in the command palette (`Ctrl+Shift+P`) and every shortcut can be rebound. **`Ctrl+K Ctrl+S` opens the shortcut window**: it lists every command with its keys, type to filter, `Enter` then press the new keys (it warns when another command has them or when a desktop such as Cinnamon, GNOME, KDE or macOS takes them first), `Backspace` removes, `Delete` restores the default. Changes go to `[[keys]]` in `config.toml` and apply at once.

**Key names.** `Ctrl` = Control (⌃ on a Mac), `Alt` = Alt (⌥ **Option** on a Mac), `Shift` = ⇧, `Cmd` = ⌘ (the Windows key on Windows, Super on Linux).
`Ctrl+Alt+K` means hold Control and Option, press K. Shortcuts that act on the whole app use `Ctrl`/`Alt` combinations so ordinary typing and
terminal programs keep every `Cmd`, letter and arrow key.

### Tabs and panes

| Keys | Action |
|---|---|
| `Ctrl+Shift+T` | New tab (in the current folder, or the project's) |
| `Ctrl+Shift+Q` | Close tab (only when there are several) |
| `Ctrl+PageDown` / `Ctrl+PageUp` | Next / previous tab |
| `Alt+1` … `Alt+9` | Go to tab 1 … 9 |
| `Ctrl+Shift+D` / `Ctrl+Shift+E` (or `Ctrl+Alt+Shift+E`) | Split right / split down (IBus takes `Ctrl+Shift+E` where it is active) |
| `Ctrl+Shift+W` | Close pane |
| `Ctrl+Shift+Enter` | Zoom the pane (toggle) |
| `Ctrl+Alt+Arrows` or `Alt+Shift+Arrows` | Focus the pane left / right / up / down (the second form works where the desktop takes `Ctrl+Alt+Arrows`: Linux Mint, GNOME) |
| `Ctrl+Alt+PageDown` / `Ctrl+Alt+PageUp` | Next / previous pane |
| `Ctrl+Alt+1` … `Ctrl+Alt+9` | Go to pane 1 … 9 |
| `Ctrl+Alt+Shift+Arrows` or `Ctrl+Alt+Shift+H/J/K/L` | Move the border of the pane (left / down / up / right) |
| `Ctrl+Alt+Shift+S` | Swap the pane with the next one |
| `Ctrl+Alt+D` or `Ctrl+Alt+Shift+D` | Move the pane to its own window (KDE takes the first) |
| `F11` or `Ctrl+Alt+Shift+F` | Full screen (toggle; macOS takes `F11`) |

Mouse: click a pane to focus it, drag a divider to resize, click a tab to switch. The pane header has zoom and close buttons.

### Workspaces

A workspace is a named group of tabs, like a virtual desktop inside the app. The others keep running in the background (shells, builds,
editors). With more than one, a chip at the left of the tab bar names the shown one (click: next). Rule of thumb: **`Alt` = tabs,
`Ctrl+Alt` = panes, `Ctrl+Shift` = workspaces**; adding `Alt` to a workspace key sends the active tab along.

| Keys | Action |
|---|---|
| `Ctrl+Shift+N` | New workspace |
| `Ctrl+Shift+0` | Pick from a list (workspaces with their tabs; `Enter` goes there, `Ctrl+Enter` sends the active tab there) |
| `Ctrl+Shift+1` … `Ctrl+Shift+9` | Go to workspace 1 … 9 |
| `Ctrl+Shift+PageDown` / `Ctrl+Shift+PageUp` | Next / previous workspace |
| `Ctrl+Alt+Shift+1` … `Ctrl+Alt+Shift+9` | Move the active tab to workspace N (stay here) |
| `Ctrl+Alt+Shift+PageDown` / `Ctrl+Alt+Shift+PageUp` | Move the active tab to the next / previous workspace and go there |
| `Ctrl+Alt+Shift+W` | Move the shown workspace into a window of its own, for another screen (the window you pressed it in shows another workspace; a workspace is never in two windows; closing the new window keeps the workspace) |
| palette: *Workspace: Close* | Close the shown workspace (asks about unsaved files) |
| palette: *Workspace: Name After the Open Project* | A workspace called by its number takes the project's name by itself when a project opens |

Saved with the layout (the window placement of a workspace is not saved: after a restart every workspace is in the main window). Next/previous skip a workspace that another window shows, and going to one that another window shows brings that window forward. `Ctrl+Alt+Shift+N` moves the active tab to workspace N; when it is the only tab of its workspace it stays and you go there instead. A single pane can also get a window of its own, a terminal or an editor (`Ctrl+Alt+D`, or `Ctrl+Alt+Shift+D`). Close that window and the pane comes back as a tab, unsaved text included.

### Terminal

| Keys | Action |
|---|---|
| `Ctrl+Shift+C` / `Ctrl+Shift+V` | Copy the selection / paste (a plain `Ctrl+C` goes to the program) |
| `Ctrl+Shift+F` | Find in the scrollback. `Enter`/`F3` next, `Shift+Enter`/`Shift+F3` previous, `Alt+R` regex, `Alt+W` whole word, `Esc` closes |
| `Ctrl+Shift+Up` / `Ctrl+Shift+Down` | Jump to the previous / next prompt (needs [shell integration](docs/shell-integration.md)) |
| `Ctrl+=` / `Ctrl+-` / `Ctrl+0` | Font larger / smaller / reset |
| `Ctrl+click` (**`Cmd+click` on a Mac**) | Open the link or `file:line` under the pointer |
| Mouse wheel, drag, double / triple click | Scroll, select, select word / line. `Shift`+drag selects even when a program (vim, tmux) has taken the mouse |

### Workspace

| Keys | Action |
|---|---|
| `Ctrl+Shift+P` | Command palette: type to filter, arrows, Enter runs, Esc closes; highlighting a theme previews it |
| `Ctrl+K Ctrl+S` | Keyboard shortcuts: change any key |
| `Ctrl+B` | Show / hide the file explorer |
| `Ctrl+Alt+E` | Move keyboard focus to / from the explorer |
| `Ctrl+Alt+P` | Go to file (in the project). `Ctrl+Enter` opens it beside the current pane |
| `Ctrl+Alt+F` | Find in files. `Alt+R` regex, `Alt+C` case |
| `Ctrl+Alt+O` | Open a project (recent ones first) |
| `Ctrl+Alt+R` | Run: what the project, or the file you are editing, can run, in a pane below |
| `Ctrl+Alt+G` | Git panel |
| `Ctrl+Alt+Y` | Docker containers |
| `Ctrl+Alt+K` | Kubernetes pods |
| `Ctrl+Alt+S` | App store for terminal tools |
| `Ctrl+Alt+W` | Choose a widget card (Git, Docker, Kubernetes, AI) |
| `Ctrl+Alt+U` / `Ctrl+Alt+=` / `Ctrl+Alt+-` | Token card: show / enlarge / shrink |
| `Ctrl+Alt+A` / `Ctrl+Alt+J` | AI sessions card / go to the session that needs me |
| `Ctrl+Alt+B` | Browser (Chrome rendering) |
| `Ctrl+Alt+Shift+B` | Text browser |

Inside the panels: **explorer** (focused) arrows move, Right/Left open/close, `Enter` open (a file opens in the editor; `Ctrl+Enter` beside), `Backspace`
parent folder, `.` hidden files, `r` refresh, `/` search, `n`/`N` new file/folder, `F2` rename, `Delete` trash, `t`/`s` terminal in a new tab / split, `y`/`Y` copy the full / relative path,
`q` close; `Esc` or `Tab` goes back to the editor or terminal you were in. The explorer follows the file of the focused editor by itself. **Git:** `Space` stage, `a` all, `u` unstage all, `c` commit, `b` branches, `d` diff, `g` log, `x` discard, `p` push, `l` pull, `r` refresh.
**Docker:** `s` start, `x` stop, `t` restart, `l`/`Enter` logs, `e` shell, `d` remove, `r` refresh. **Pickers** (go to file, projects, run, outline,
uses): type to narrow, arrows, `Enter` opens, `Esc` closes.

### Editor (VS Code keys)

Active while an editor pane has the keyboard; everything else falls through to the app.

| Keys | Action |
|---|---|
| `Ctrl+S` / `Ctrl+Shift+S` | Save / save as |
| `Ctrl+Z`, `Ctrl+Shift+Z` or `Ctrl+Y` | Undo / redo |
| `Ctrl+X` / `Ctrl+C` / `Ctrl+V`, `Ctrl+A` | Cut / copy / paste, select all |
| `Ctrl+F` / `Ctrl+H` | Find / replace (`Enter` next, `Shift+Enter` previous, `Tab` switches fields, `Ctrl+Alt+Enter` replace all) |
| `Ctrl+D` | Select the next occurrence (several cursors) |
| `Ctrl+G` | Go to line |
| `Ctrl+P` | Go to file |
| `Ctrl+/` | Comment / uncomment |
| `Ctrl+Shift+K` | Delete line |
| `Alt+Up` / `Alt+Down` | Move line |
| `Shift+Alt+Up` / `Shift+Alt+Down` | Duplicate line |
| `Tab` / `Shift+Tab` | Indent / outdent (the file's own indentation) |
| `Ctrl+Left` / `Ctrl+Right` | By word (add `Shift` to select) |
| `Home` / `End`, `Ctrl+Home` / `Ctrl+End` | Line start / end, document start / end (add `Shift` to select) |
| `Ctrl+\` | Split the editor: a second view of the file to the right |
| `Ctrl+Space` | Suggestions (they also appear while you type) |
| `Ctrl+Shift+Space` | Signature of the call (also after `(` and `,`) |
| `Ctrl+Alt+I` | What the language server knows about the symbol |
| `F12` | Go to definition |
| `Shift+F12` | All uses of the symbol |
| `Ctrl+Shift+O` | Outline of the file |
| `F2` | Rename the symbol (everywhere) |
| `Shift+Alt+F` | Format the file |
| `F8` / `Shift+F8` | Next / previous problem |

Typing `(`, `[`, `{`, `"`, `'` writes the pair; `Enter` between `{ }` opens a block. Language servers need no configuration (see
[docs/modules/lsp.md](docs/modules/lsp.md)); several editors can be open side by side exactly like terminal splits.

### Browser (`Ctrl+Alt+B`)

| Keys | Action |
|---|---|
| mouse | Click, double click, drag to select, wheel, hover, right and middle button, as in a browser |
| typing, `Enter`, arrows, `Tab`, `PageUp/Down`, `Home/End` | Go to the page; a paste is inserted as text |
| `Ctrl+L` | Address bar: type an address or words to search; `Down`/`Tab` walk through suggestions from bookmarks and history |
| `Ctrl+T` / `Ctrl+W` | New tab / close tab |
| `Ctrl+PageUp` / `Ctrl+PageDown` | Previous / next tab (links that open a new window become tabs) |
| `Ctrl+D` | Bookmark the page |
| `Ctrl+C` | Copy the selected text of the page |
| `Alt+Left` / `Alt+Right` | Back / forward |
| `F5`, `Ctrl+R` | Reload |
| `Ctrl+Q` | Quit the browser |

Downloads ask first (`y` to accept). Cookies and logins are kept in the config folder (`tf web --private` for a throw-away profile).

### `tf`, the helper (also usable from any shell)

| Command | Keys while it runs |
|---|---|
| `tf cat FILE`, `tf view FILE` | Markdown, code, documents, archives, SQLite, Parquet, notebooks, EPUB, logs; `view` pages with `less` |
| `tf img FILE` | `Enter` closes |
| `tf pdf FILE` | `Enter` next page, `p` previous, a number goes to that page, `f` first, `l` last, `+` / `-` zoom, `<` `>` `^` `v` move, `0` whole page, `q` quits |
| `tf play FILE-OR-LINK` | `Space` pause, `←` / `→` seek 10 s, `f` full screen, `q` quit |
| `tf browse [ADDRESS]` | text browser: `Enter` next screen, `12` follow link 12, `g ADDRESS`, `s WORDS`, `b`/`f` back/forward, `/text` find, `l` links, `i N` image, `bm` bookmark, `q` quit |
| `tf web [ADDRESS]` | the real browser (same as `Ctrl+Alt+B`) |
| `tf hex`, `tf log`, `tf lint`, `tf sql`, `tf parquet` | inspect binary files, logs, TOML/JSON/YAML syntax, SQLite databases, Parquet |

### Using a Mac

- Shortcuts use **Control** and **Option**, not Command, so the defaults never collide with macOS or with programs running in the terminal.
  Option is `Alt` in every table above. (Option also types symbols on a Mac keyboard, `⌥L` is `¬`; the shortcuts read the key, not the symbol, but this
  has not been verified on real hardware yet: if an Option shortcut does nothing, tell us.)
- **Copy and paste are `Ctrl+Shift+C` / `Ctrl+Shift+V`.** To use `Cmd+C` / `Cmd+V` instead, add to `config.toml`:

  ```toml
  [[keys]]
  keys = "Cmd+C"
  command = "edit.copy"

  [[keys]]
  keys = "Cmd+V"
  command = "edit.paste"
  ```

  (`Cmd`, `Command`, `Super`, `Win` and `Meta` all name the ⌘ key. The pair is easy to add in the in-app editor, `Ctrl+K Ctrl+S`. This is not
  verified on real hardware yet; if a key does not react, tell us.)
- Links open with **`Cmd+click`**.
- macOS uses a few of the same keys: `Ctrl+Space` (switch input source) takes the editor's suggestions key, `Ctrl+Arrows` and `Ctrl+Up/Down` (Mission
  Control), `F11` (Show Desktop) and tiling tools such as Rectangle use `Ctrl+Option+Arrows`. Turn those system shortcuts off in
  *System Settings → Keyboard → Keyboard Shortcuts*, or rebind ours in `Ctrl+K Ctrl+S`. Function keys need `Fn` unless *"Use F1, F2, etc. keys as standard
  function keys"* is on.
- Files go to the Trash (`~/.Trash`), settings live in `~/Library/Application Support/mahzenterm`.
- Video, PDF and the browser need `ffmpeg`, `poppler` and Chrome (see *Install*); if one is missing the pane says which and waits for `Enter`.

### Using Windows

The same shortcuts apply. The real browser needs a terminal that can switch to key-by-key input (`stty`), which Windows lacks, so `Ctrl+Alt+B` opens the
text browser there (the real browser works on Linux and macOS). Video and PDF need `ffmpeg` and poppler on the `PATH` (for example `winget install ffmpeg`).

All keys and commands in one table: [docs/keybindings.md](docs/keybindings.md) · changing them: [docs/shortcuts.md](docs/shortcuts.md).

## Motion

Short, purposeful effects, 180 ms or less: a soft fade-in with one light sweeping across the top edge at start, a quick fade when you switch tab or workspace, the accent line of the chosen tab growing from its middle, and lists (command palette, file finder) rising a few pixels as they open. Frames are requested only while an effect runs, so an idle window draws nothing. `appearance.reduced_motion = true` turns every effect off.

## Configure

Your settings live in `~/.config/mahzenterm/config.toml` (`%APPDATA%\mahzenterm` on Windows, `~/Library/Application Support/mahzenterm` on macOS).
Changes apply as you save; a broken edit keeps the last good settings and shows `file:line:col` in the status line. A project can add
`<project>/.mahzenterm/config.toml`.

```toml
[statusbar]
right = ["kube", "profile", "cpu", "memory", "app", "clock", "theme"]   # "app": MahzenTerm and everything it started (Chrome, servers, shells): memory and CPU

[widgets.news]
kind = "text"
text = "Deploy window opens at 18:00  ·  "
marquee = true

[appearance]
reduced_motion = false           # true: no animation at all

[modules.lsp]
auto = true                      # use the usual language server of a language when it is installed
[modules.lsp.servers.python]     # or name your own
command = "pylsp"
```

**Add a language** with one file in `<config>/languages/` (extensions, language server, install line): see [language packs](docs/modules/lsp.md).

Docs: [projects and Run](docs/modules/projects.md) · [editor](docs/modules/editor.md) · [language servers](docs/modules/lsp.md) ·
[browser](docs/modules/browser.md) · [explorer and `tf`](docs/modules/explorer.md) · [widgets](docs/widgets.md) · [graphics](docs/graphics.md) ·
[shell integration](docs/shell-integration.md) · all modules in [docs/modules](docs/modules) · status in [docs/STATUS.md](docs/STATUS.md).

## How it works

One core, many modules. `core` holds the command bus, config and workspace model (no UI). Each feature is a crate under `modules/` that talks to
the rest only through commands and events; `app` wires them into an [Iced](https://iced.rs) shell. Terminal emulation uses `alacritty_terminal`; the
default renderer is CPU-based. Features, themes, keymaps and the store catalog are declarative files (TOML), not code.

## Project

- Product and architecture: [PLAN.md](PLAN.md)
- Contributor rules: [CLAUDE.md](CLAUDE.md)

Quality gate:

```sh
cargo fmt --all --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --workspace
cargo xtask check-deps
```

Licensed under MIT or Apache-2.0, at your option.
