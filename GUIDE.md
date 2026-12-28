# Guide

[← README](README.md) · [Keyboard shortcuts](SHORTCUTS.md)

## Optional tools

Optional tools, each feature tells you what is missing:

| For | Needs | Linux | macOS |
|---|---|---|---|
| Browser (`Ctrl+Alt+B`) | Chrome, Chromium, Edge or Brave | package manager | `brew install --cask google-chrome` |
| Video and audio (`tf play`) | ffmpeg | `apt install ffmpeg` | `brew install ffmpeg` |
| PDF (`tf pdf`) | poppler | `apt install poppler-utils` | `brew install poppler` |
| RAR archives | 7-Zip or unrar | `apt install 7zip` | `brew install sevenzip` |
| CI widget on private repositories, failed logs | GitHub CLI (`gh auth login`) | package manager | `brew install gh` |
| Health and CI widgets | curl | package manager | built in |
| Finish and CI notifications | notify-send | `apt install libnotify-bin` | built in |
| Language servers | the server of your language | installed from the app (see below) | same |

## Updating when a new version is out

Run the install command again. Cargo sees that crates.io has a newer version, builds it and replaces the old one:

```sh
cargo info mahzenterm                     # the newest published version
cargo install mahzenterm mahzenterm-tf    # update both
mahzenterm --version
```

Close MahzenTerm and start it again to run the new version. Your settings in the config folder are kept.
To go back to an earlier version add `--version 2.0.1`; to rebuild the same version add `--force`.

If you installed from Repsy, add `--registry repsy` to `cargo info` and `cargo install`.

Remove: `cargo uninstall mahzenterm mahzenterm-tf`.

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

**Windows:** Windows Terminal's *default terminal application* list only offers programs registered with Windows. Open the
properties of the MahzenTerm Start menu shortcut (or one to `mahzenterm.exe`), set *Shortcut key* to `Ctrl+Alt+T`.
**macOS:** there is no system-wide default terminal setting. Run `mahzenterm` from any shell, or bind it to a key with Shortcuts or Raycast.

Good to know: the first terminal starts in the folder the program was launched from (Nemo's *Open in Terminal* gives it that folder),
and `mahzenterm FOLDER` opens it as a project. Launchers that run a command through the terminal (`terminal -e command`) are not supported yet.
Add the app to the menu with a `~/.local/share/applications/mahzenterm.desktop` file (`Exec=/usr/local/bin/mahzenterm %F`, `Icon=` the
`images/icon.png` from this repository); the `.deb` package already installs one.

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

## Widgets

Show a card with *Widgets: ...* in the palette (`Ctrl+Shift+P`). Settings go in `config.toml`:

```toml
[modules.health]
urls = ["http://localhost:8080/actuator/health", "https://example.com"]

[modules.jobs]
notify_after = 30   # seconds a command must take to be announced; 0 turns it off
```

- **CI** needs a GitHub `origin`. With the `gh` program (signed in) it also reads private repositories and failed logs;
  without it only public repositories answer (60 requests an hour).
- **Health** uses `curl`. **Clipboard** and **Errors** work entirely on your machine.
- **History** reads your shell's history file. Commands that look like they hold a password or token are skipped, and
  a command that starts with a space is not recorded.
- Finish notifications need `notify-send` (Linux) or `osascript` (macOS); there are none on Windows yet. Without shell
  integration they work on Linux only.

### Shell integration

zsh, bash and fish mark their prompts, commands and output by themselves in terminals MahzenTerm opens: nothing to set up, and
your own startup files are not changed. This is what History and Jobs get folder, exit status and duration from, and what
these work with:

| Keys | Action |
|---|---|
| `Ctrl+Shift+Up` / `Down` | Previous / next prompt |
| `Ctrl+Shift+Y` | Copy the output of the last command |
| `Ctrl+Shift+Z` | Fold that output into one line, or show it again (a click on the line does too) |
| `Ctrl+Shift+R` | Run the last command again |

While you look back into the history they act on the command at the top of the screen instead of the last one.

bash needs version 4.4 for everything but the prompt keys; the `/bin/bash` of macOS is older. `shell_integration = false`
under `[terminal]` turns all of this off.

A shell you start inside another one, or on another machine, is not marked. Add this to `~/.zshrc` there:

```sh
preexec() { print -n '\e]133;C\a' }
precmd() { print -n "\e]133;D;$?\a\e]133;A\a" }
PS1="$PS1%{$(print -n '\e]133;B\a')%}"
```

or this to `~/.bashrc`:

```sh
PS0='\e]133;C\a'
PS1='\[\e]133;D;$?\a\e]133;A\a\]'"$PS1"'\[\e]133;B\a\]'
```

## Configure

Settings: `~/.config/mahzenterm/config.toml` (`%APPDATA%\mahzenterm` on Windows). Changes apply as you save; a broken edit
keeps the last good settings and shows `file:line:col`. A project can add `<project>/.mahzenterm/config.toml`.

```toml
[appearance]
theme = "mahzenterm-dark"
reduced_motion = false           # true: no animation at all

[terminal]
scrollback = 10000               # history lines of terminals opened from now on
shell_integration = true         # mark prompts and commands in zsh, bash and fish
minimum_contrast = 3.0           # lift text that is hard to read on its background; 1 leaves colours alone, at most 21
confirm_paste = true             # ask before pasting lines that the program would run at once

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

Short, purposeful motion (180 ms or less: a light sweep at start, tab and workspace switches, opening lists) runs only while it
happens: an idle window draws nothing.
