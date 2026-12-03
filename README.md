<p align="center">
  <img src="images/icon.png" width="112" alt="MahzenTerm icon">
</p>

<h1 align="center">MahzenTerm</h1>
<p align="center"><em>A terminal with depth.</em></p>

<p align="center">
Terminal, code editor with language servers, file explorer, real browser, Git / Docker / Kubernetes panels and
workspaces in one fast native window. Opens text, images, PDF, video and archives too. Linux, macOS and Windows, written in Rust.
Idle: about 28 MB of RAM and no CPU.
</p>

![MahzenTerm: file explorer, code editor and terminal side by side](images/hero.png)

## Install

### From the Repsy registry (`cargo install`)

The crates are published on Repsy. Do this once: tell cargo where the registry is, in `~/.cargo/config.toml`
(`%USERPROFILE%\.cargo\config.toml` on Windows):

```toml
[registries]
repsy = { index = "sparse+https://repo.repsy.io/nuricanozturk/mahzenterm/" }
```

If the repository is private, also log in once (the token is stored in `~/.cargo/credentials.toml`):

```sh
cargo login --registry repsy
```

Then install the app and its helper `tf` (shows documents, PDF, images, video and web pages):

```sh
cargo install mahzenterm mahzenterm-tf --registry repsy
```

Both programs land in `~/.cargo/bin`, which must be on your `PATH`. Check:

```sh
mahzenterm --version        # 2.0.0
tf --version
```

Update to a newer version: run the same command with `--force`. Remove: `cargo uninstall mahzenterm mahzenterm-tf`.

Needs Rust 1.99 or newer. On Linux install the build libraries first:
`sudo apt install libxkbcommon-dev libwayland-dev libx11-dev libxcursor-dev libxi-dev libxrandr-dev pkg-config`.
The first build takes a few minutes.

### Other ways

- **Release archive** (Linux x86_64, macOS arm64, Windows x86_64): unpack, keep `mahzenterm` and `tf` in one folder, run `mahzenterm`.
- **From source:** `git clone`, then `cargo run --release -p mahzenterm` to try it, or
  `cargo install --path crates/app && cargo install --path crates/tf` to install your own build.

Optional tools, each feature tells you what is missing:

| For | Needs | Linux | macOS |
|---|---|---|---|
| Browser (`Ctrl+Alt+B`) | Chrome, Chromium, Edge or Brave | package manager | `brew install --cask google-chrome` |
| Video and audio (`tf play`) | ffmpeg | `apt install ffmpeg` | `brew install ffmpeg` |
| PDF (`tf pdf`) | poppler | `apt install poppler-utils` | `brew install poppler` |
| RAR archives | 7-Zip or unrar | `apt install 7zip` | `brew install sevenzip` |
| Language servers | the server of your language | installed from the app (see below) | same |

## Start

After `cargo install` just type the command (no `cargo run` needed):

```sh
mahzenterm                 # a terminal
mahzenterm .               # open the current folder as the project
mahzenterm src/main.rs     # open a file (its repository becomes the project)
```

`Ctrl+Shift+P` opens the **command palette**: every action is there. `Ctrl+K Ctrl+S` opens the **shortcut window**:
every key, rebindable.

![The command palette](images/palette.png)

## Make it your default terminal

A desktop starts programs with a short `PATH` that usually lacks `~/.cargo/bin`. Give the desktop a full path or a link, once:

```sh
sudo ln -sf ~/.cargo/bin/mahzenterm /usr/local/bin/mahzenterm     # after cargo install
```

(A release archive: put `mahzenterm` and `tf` in one folder, link `mahzenterm` the same way.)

**Linux Mint (Cinnamon):** `Ctrl+Alt+T` and *Open in Terminal* in the file manager use this setting:

```sh
gsettings set org.cinnamon.desktop.default-applications.terminal exec 'mahzenterm'
gsettings set org.cinnamon.desktop.default-applications.terminal exec-arg ''
```

Or in the menu: *Preferred Applications → Terminal → Custom*, command `mahzenterm`. If `Ctrl+Alt+T` still opens the old one:
*Keyboard → Shortcuts → Launchers → Terminal*, make sure it holds `Ctrl+Alt+T`. Undo: set `exec` back to `gnome-terminal`.

**Ubuntu, Debian and other Linux** (what `x-terminal-emulator` and many launchers use):

```sh
sudo update-alternatives --install /usr/bin/x-terminal-emulator x-terminal-emulator /usr/local/bin/mahzenterm 50
sudo update-alternatives --set x-terminal-emulator /usr/local/bin/mahzenterm
```

**GNOME / Ubuntu desktop:** the built-in `Ctrl+Alt+T` starts GNOME Terminal. *Settings → Keyboard → Keyboard Shortcuts →
Custom Shortcuts → +*: name `MahzenTerm`, command `mahzenterm`, shortcut `Ctrl+Alt+T` (clear the old *Launch terminal* shortcut first).
**KDE:** *System Settings → Applications → Default Applications → Terminal emulator → Other…* `mahzenterm`; and a shortcut under *Keyboard → Shortcuts*.
**XFCE:** *Settings → Preferred Applications → Utilities → Terminal Emulator → Other…*.

**Windows:** Windows Terminal's *default terminal application* list only offers programs registered with Windows. Make a shortcut to
`mahzenterm.exe`, open its *Properties*, set *Shortcut key* to `Ctrl+Alt+T`.
**macOS:** there is no system-wide default terminal setting. Run `mahzenterm` from any shell, or bind it to a key with Shortcuts or Raycast.

Good to know: the first terminal starts in the folder the program was launched from (Nemo's *Open in Terminal* gives it that folder),
and `mahzenterm FOLDER` opens it as a project. Launchers that run a command through the terminal (`terminal -e command`) are not supported yet.
Add the app to the menu with a `~/.local/share/applications/mahzenterm.desktop` file (`Exec=/usr/local/bin/mahzenterm %F`, `Icon=` the
`images/icon.png` from this repository); release archives already contain one.

## What it does

- **Terminal:** tabs, splits, zoom, detach a pane into its own window, scrollback search (regex, whole word), clickable
  links and `file:line`, mouse for vim/tmux/htop, 11 themes, live config reload, session restore.
- **Editor:** VS Code keys, auto pairs, smart indent, `.editorconfig`, bracket matching, several files side by side.
  Colours come from real grammars (tree-sitter) for Rust, Java, Python, JavaScript, TypeScript, Go, C, JSON, HTML, CSS,
  TOML and YAML, and from a built-in highlighter for about 50 more languages.
- **Language servers** (completion with auto-import, signature help, go to definition, all uses, outline, rename, format,
  problems): started by themselves when installed, installed from the app when not.
- **Projects:** open a folder, jump between recent ones, run what the project offers (`cargo run`, `npm run dev`,
  `mvn spring-boot:run`, `dotnet run`, `docker compose up` ...) in one key.
- **Workspaces:** named groups of tabs, each in the same window or in a window of its own on another screen.
- **Browser:** real Chrome rendering inside a pane (HTML, CSS, JavaScript, video, sound) with tabs, bookmarks and
  downloads that ask first. A light text browser is included too.
- **Panels:** Git (stage, commit, branches, diff, push), Docker, Kubernetes (production asks first), file explorer with
  git marks, AI token and session cards, an app store for terminal tools, configuration profiles.
- **`tf` viewers:** Markdown and code, Word/Excel/PowerPoint/OpenDocument, PDF, images (Kitty, Sixel, iTerm2), video and
  audio, zip/tar/7z/rar, SQLite, Parquet, notebooks, EPUB, logs, hex.

![Java in the editor: colours from the grammar](images/editor-java.png)

## Keyboard shortcuts

`Ctrl` = Control (⌃), `Alt` = Alt (⌥ **Option** on a Mac), `Shift` = ⇧, `Cmd` = ⌘. `Ctrl+Alt+K` means: hold Control and Alt,
press K. The family rule: **`Alt` = tabs, `Ctrl+Alt` = panes, `Ctrl+Shift` = workspaces and app commands.**
Everything below can be changed in the shortcut window (`Ctrl+K Ctrl+S`): type to filter, `Enter`, press the new keys; it warns
when another command has them or when a desktop (Cinnamon, GNOME, KDE, macOS) takes them first.

### Tabs, panes and windows

| Keys | Action |
|---|---|
| `Ctrl+Shift+T` / `Ctrl+Shift+Q` | New tab / close tab |
| `Ctrl+PageDown` / `Ctrl+PageUp`, `Alt+1`…`Alt+9` | Next / previous tab, tab N |
| `Ctrl+Shift+D` / `Ctrl+Shift+E` (or `Ctrl+Alt+Shift+E`) | Split right / down |
| `Ctrl+Shift+W` | Close pane |
| `Ctrl+Shift+Enter` | Zoom the pane (toggle) |
| `Ctrl+Alt+Arrows` or `Alt+Shift+Arrows` | Focus the pane left / right / up / down |
| `Ctrl+Alt+PageDown` / `PageUp`, `Ctrl+Alt+1`…`9` | Next / previous pane, pane N |
| `Ctrl+Alt+Shift+Arrows` or `Ctrl+Alt+Shift+H/J/K/L` | Move the pane border |
| `Ctrl+Alt+D` or `Ctrl+Alt+Shift+D` | Move the pane (terminal or editor) into a window of its own |
| `F11` or `Ctrl+Alt+Shift+F` | Full screen |

### Workspaces

| Keys | Action |
|---|---|
| `Ctrl+Shift+N` | New workspace |
| `Ctrl+Shift+1`…`9` | Go to workspace N |
| `Ctrl+Shift+PageDown` / `PageUp` | Next / previous workspace |
| `Ctrl+Shift+0` | Pick from a list (`Enter` goes, `Ctrl+Enter` sends the active tab there) |
| `Ctrl+Alt+Shift+1`…`9` | Send the active tab to workspace N (stay here) |
| `Ctrl+Alt+Shift+PageDown` / `PageUp` | Send the active tab to the next / previous workspace and go there |
| `Ctrl+Alt+Shift+W` | Move the workspace into a window of its own (another screen) |
| palette: *Workspace: Close* | Close it (asks about unsaved files) |

A chip at the left of the tab bar names the shown workspace (click: next). Other workspaces keep running. A workspace
is never in two windows; going to one that another window shows brings that window forward. The only tab of a workspace
cannot be sent away: the key goes to that workspace instead and says so. A workspace opened with a project takes its name.

### Terminal

| Keys | Action |
|---|---|
| `Ctrl+Shift+C` / `Ctrl+Shift+V` | Copy / paste (plain `Ctrl+C` goes to the program) |
| `Ctrl+Shift+F` | Search the scrollback: `Enter`/`F3` next, `Shift+F3` previous, `Alt+R` regex, `Alt+W` whole word |
| `Ctrl+Shift+Up` / `Down` | Previous / next prompt (needs shell integration) |
| `Ctrl+=` / `Ctrl+-` / `Ctrl+0` | Font larger / smaller / reset |
| `Ctrl+click` (`Cmd+click` on a Mac) | Open the link or `file:line` under the pointer |
| `Shift`+drag | Select text even while vim or tmux has the mouse |

### Workspace tools

| Keys | Action |
|---|---|
| `Ctrl+Shift+P` / `Ctrl+K Ctrl+S` | Command palette / shortcut window |
| `Ctrl+B` / `Ctrl+Alt+E` | Show or hide the explorer / move the keyboard to it and back |
| `Ctrl+Alt+P` | Go to file (`Ctrl+Enter` opens it beside the current pane) |
| `Ctrl+Alt+F` | Find in files (`Alt+R` regex, `Alt+C` case) |
| `Ctrl+Alt+O` / `Ctrl+Alt+R` | Open a project / run what the project offers |
| `Ctrl+Alt+G` / `Ctrl+Alt+Y` / `Ctrl+Alt+K` | Git / Docker / Kubernetes |
| `Ctrl+Alt+S` | App store for terminal tools |
| `Ctrl+Alt+B` / `Ctrl+Alt+Shift+B` | Browser (Chrome) / text browser |
| `Ctrl+Alt+W`, `Ctrl+Alt+U`, `Ctrl+Alt+A`, `Ctrl+Alt+J` | Widget cards, token card, AI sessions, go to the session that needs you |
| `Ctrl+Shift+O` | Selected file in the explorer: open it; selected folder: open it as the project |

**In the explorer** (when it has the keyboard): arrows move, `Enter` opens (`Ctrl+Enter` beside), `Backspace` parent folder,
`.` hidden files, `/` search, `n`/`N` new file/folder, `F2` rename, `Delete` trash, `t`/`s` terminal in a new tab / split,
`y`/`Y` copy the full / relative path, `Esc` or `Tab` back to where you were. It follows the file of the focused editor.
**Git:** `Space` stage, `a` all, `u` unstage, `c` commit, `b` branches, `d` diff, `g` log, `x` discard, `p` push, `l` pull.
**Docker:** `s` start, `x` stop, `t` restart, `l` logs, `e` shell, `d` remove.

### Editor

| Keys | Action |
|---|---|
| `Ctrl+S` / `Ctrl+Shift+S` | Save / save as |
| `Ctrl+Z` / `Ctrl+Y` | Undo / redo |
| `Ctrl+F` / `Ctrl+H` | Find / replace (`Enter` next, `Tab` switches fields, `Ctrl+Alt+Enter` replace all) |
| `Ctrl+D` | Select the next occurrence (several cursors) |
| `Ctrl+G` / `Ctrl+P` | Go to line / go to file |
| `Ctrl+/` | Comment or uncomment |
| `Ctrl+Shift+K` | Delete line |
| `Alt+Up` / `Alt+Down`, `Shift+Alt+Up` / `Down` | Move line, duplicate line |
| `Ctrl+\` | Second view of the file to the right |
| `Ctrl+Space` | Suggestions (they also appear while typing); `Enter` takes one and adds its `import` |
| `Ctrl+Shift+Space` | Signature of the call |
| `F12` / `Shift+F12` | Go to definition / all uses |
| `Ctrl+Shift+O` | Outline of the file |
| `F2` / `Shift+Alt+F` | Rename everywhere / format |
| `F8` / `Shift+F8` | Next / previous problem |

### Browser (`Ctrl+Alt+B`, or `tf web ADDRESS`)

Mouse and typing go to the page. `Ctrl+L` address bar (words search), `Ctrl+T` / `Ctrl+W` tab, `Ctrl+PageUp` / `PageDown`
switch, `Ctrl+D` bookmark, `Ctrl+C` copy, `Alt+Left` / `Right` back / forward, `F5` reload, `Ctrl+Q` quit. Downloads ask first.
Logins stay in the config folder (`tf web --private` for a throw-away profile).

![A page rendered by Chrome inside a pane](images/browser.png)

### Using a Mac

- The defaults use **Control** and **Option**; `Cmd` also works for the common ones: `Cmd+C/V` copy and paste, `Cmd+T` tab,
  `Cmd+W` pane, `Cmd+D` / `Cmd+Shift+D` split, `Cmd+1`…`9` tab, `Cmd+F` find, `Cmd+B` explorer, `Cmd+Shift+P` palette,
  `Cmd+=` `Cmd+-` `Cmd+0` font, `Cmd+Shift+N` new workspace, `Cmd+Q` quit. Links open with `Cmd+click`.
- macOS takes `Ctrl+Space`, `Ctrl+Arrows`, `Ctrl+1`…`9` and `F11`: turn those off in *System Settings → Keyboard → Keyboard
  Shortcuts*, or use the alternative keys above. Function keys need `Fn` unless *Use F1, F2 etc. as standard function keys* is on.
- Settings live in `~/Library/Application Support/mahzenterm`. Programs started from Finder find Homebrew tools by themselves.

On **Linux Mint / GNOME** the desktop takes `Ctrl+Alt+Arrows`: use `Alt+Shift+Arrows` for pane focus. On **KDE** use
`Ctrl+Alt+Shift+D` to detach a pane. On **Windows** the browser falls back to the text browser (no raw terminal mode).

## Opening files

Open a file from the explorer or with `mahzenterm FILE`; it shows in a pane, no other program window needed.

| Files | What you get |
|---|---|
| Text, code, Markdown | Editor with highlighting; Markdown also has a rendered preview |
| Images (PNG, JPEG, GIF, WebP, BMP, TIFF ...) | The picture in the pane |
| PDF | Page by page, with zoom (needs poppler) |
| Video and audio (MP4, MKV, WebM, MP3 ...) | Plays in the pane: pause, seek, full screen (needs ffmpeg) |
| Archives (zip, tar, tar.gz, 7z) | Contents listed. RAR: `tf cat FILE.rar` (needs 7-Zip or unrar) |

From any shell the same viewers are in [`tf`](#tf-the-helper-also-usable-from-any-shell).

## Workspaces

![A workspace in a window of its own, next to the main window](images/workspaces.png)

## Language servers

Open a file: if the usual server of its language is installed it starts by itself; the editor footer shows what it is doing
("Importing Maven project 42%"). Otherwise run, from the palette:

- **Language Servers: Install for This File**: shows the install command, asks `[y/N]`, runs it in a terminal tab.
- **Language Servers: Browse and Install...**: every language, installed or not.
- **Language Servers: Status** / **Restart**: what runs, why not, where the log is (`~/.cache/mahzenterm/lsp/<language>.log`).

**Java:** without a package for `jdtls` the install tab downloads it from `download.eclipse.org`, checks its SHA-256 against the
project's checksum and unpacks it into `~/.local/share/mahzenterm/tools/jdtls` (needs `curl`, `tar`, `python3` and a JDK 17+).
Projects that use **Lombok** start the server with the jar Maven or Gradle already downloaded (`~/.m2`, `~/.gradle`); if none is
found, build the project once and run *Restart*. Servers nobody used for 15 minutes stop to free memory and start again on focus
(`[modules.lsp] idle_minutes`).

**Another language:** one file in `~/.config/mahzenterm/languages/` (`%APPDATA%\mahzenterm\languages` on Windows):

```toml
id = "gleam"
name = "Gleam"
extensions = ["gleam"]
line_comment = "//"
[server]
command = "gleam"
args = ["lsp"]
[install]
brew = "brew install gleam"
```

## `tf`, the helper (also usable from any shell)

| Command | What it does |
|---|---|
| `tf cat FILE`, `tf view FILE` | Markdown, code, documents, archives, SQLite, Parquet, notebooks, EPUB, logs |
| `tf img FILE` | Image in the terminal |
| `tf pdf FILE` | `Enter` next page, `p` previous, number goes to a page, `+` `-` zoom, `q` quit |
| `tf play FILE-OR-LINK` | `Space` pause, `←` `→` seek 10 s, `f` full screen, `q` quit |
| `tf web [ADDRESS]` / `tf browse [ADDRESS]` | Chrome browser / text browser |
| `tf hex`, `tf log`, `tf lint`, `tf sql`, `tf parquet` | Binary files, logs, TOML/JSON/YAML syntax, SQLite, Parquet |

## Configure

Settings: `~/.config/mahzenterm/config.toml` (`%APPDATA%\mahzenterm` on Windows). Changes apply as you save; a broken edit
keeps the last good settings and shows `file:line:col`. A project can add `<project>/.mahzenterm/config.toml`.

```toml
[appearance]
theme = "mahzenterm-dark"
reduced_motion = false           # true: no animation at all

[statusbar]
right = ["kube", "profile", "cpu", "memory", "app", "clock", "theme"]   # "app": MahzenTerm with everything it started

[modules.lsp]
auto = true                      # start the usual server of a language when installed
idle_minutes = 15
[modules.lsp.servers.python]     # or name your own
command = "pylsp"

[[keys]]                         # same entries the shortcut window writes
keys = "Ctrl+Alt+Q"
command = "app.quit"
```

Short, purposeful motion (180 ms or less: fade-in at start, tab and workspace switches, opening lists) runs only while it
happens: an idle window draws nothing.

## Build and test

```sh
cargo fmt --all --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --workspace
cargo xtask check-deps
```

Licensed under MIT or Apache-2.0, at your option.
