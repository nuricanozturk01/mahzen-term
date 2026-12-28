# Keyboard shortcuts

[← README](README.md)

![The shortcut window](images/shortcuts.png)

`Ctrl` = Control (⌃), `Alt` = Alt (⌥ **Option** on a Mac), `Shift` = ⇧, `Cmd` = ⌘. `Ctrl+Alt+K` means: hold Control and Alt,
press K. The family rule: **`Alt` = tabs, `Ctrl+Alt` = panes, `Ctrl+Shift` = workspaces and app commands.**
Everything below can be changed in the shortcut window (`Ctrl+K Ctrl+S`): type to filter, `Enter`, press the new keys; it warns
when another command has them or when a desktop (Cinnamon, GNOME, KDE, macOS) takes them first.

## Tabs, panes and windows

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

## Workspaces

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

## Terminal

| Keys | Action |
|---|---|
| `Ctrl+Shift+C` / `Ctrl+Shift+V` | Copy / paste (plain `Ctrl+C` goes to the program) |
| `Ctrl+Shift+F` | Search the scrollback: `Enter`/`F3` next, `Shift+F3` previous, `Alt+R` regex, `Alt+W` whole word |
| `Ctrl+Shift+Up` / `Down` | Previous / next prompt |
| `Ctrl+Shift+Y` | Copy the output of the last command (while scrolled back: of the command at the top of the screen) |
| `Ctrl+Shift+Z` | Fold that output into one line or show it again; a click on the folded line shows it too |
| `Ctrl+Shift+R` | Run that command again |
| `Shift+Enter` and other combinations | Reach programs that use the Kitty keyboard protocol (Neovim, Helix, fish 4) |
| Drag past the top or bottom edge | Keep selecting while the history scrolls |
| `Ctrl+=` or `Ctrl++` / `Ctrl+-` / `Ctrl+0` | Font larger / smaller / reset |
| `Ctrl+click` (`Cmd+click` on a Mac) | Open the link or `file:line` under the pointer |
| `Shift`+drag | Select text even while vim or tmux has the mouse |
| Right click | Copy the selection (`Shift`+drag first while a program has the mouse) |
| Drop a file on the window | Type its quoted path into the terminal |
| Mouse wheel | Scrolls the history; in `less`, `man` and other full-screen programs it moves with the arrow keys |
| Scrollbar (right edge) | Drag or click to move through the scrollback; full-screen programs scroll themselves |

## Workspace tools

| Keys | Action |
|---|---|
| `Ctrl+Shift+P` / `Ctrl+K Ctrl+S` | Command palette / shortcut window |
| `Ctrl+B` / `Ctrl+Alt+E` | Show or hide the explorer / move the keyboard to it and back |
| `Ctrl+Alt+P` | Go to file (`Ctrl+Enter` opens it beside the current pane) |
| `Ctrl+Alt+F` | Find in files (`Alt+R` regex, `Alt+C` case) |
| `Ctrl+Alt+O` / `Ctrl+Alt+R` | Open a project / run what the project offers |
| `Ctrl+Alt+G` / `Ctrl+Alt+Y` / `Ctrl+Alt+K` | Git / Docker / Kubernetes |
| `Ctrl+Alt+N` | Ports: listening servers (`Enter` open, `c` copy URL, `t` terminal there, `k` free the port) |
| `Ctrl+Alt+M` | Jobs: what runs in every tab and workspace (`Enter` goes to its pane) |
| `Ctrl+Alt+I` | Errors from all panes (`Enter` go to it, `o` open the file, `c` copy) |
| `Ctrl+Alt+Z` | Project tasks (`Enter` runs in a pane, `c` copy the command) |
| `Ctrl+Alt+H` | Command history (type to search, `Enter` puts it on the command line) |
| `Ctrl+Alt+C` | CI runs of this branch (`Enter` open, `l` failed log) |
| `Ctrl+Alt+Shift+H` | Health of your URLs (`Enter` open, `c` copy URL) |
| `Ctrl+Alt+V` | Decode the clipboard (`Enter` copies the result) |
| `Ctrl+Alt+S` | App store for terminal tools |
| `Ctrl+Alt+B` / `Ctrl+Alt+Shift+B` | Browser (Chrome) / text browser |
| `Ctrl+Alt+W`, `Ctrl+Alt+U`, `Ctrl+Alt+A`, `Ctrl+Alt+J` | Widget cards, token card, AI sessions, go to the session that needs you |
| `Ctrl+Shift+O` | Selected file in the explorer: open it; selected folder: open it as the project |

In the Ports to Clipboard panels above: arrows move, `r` reads again (except in History, where letters search), `Esc`
closes. Their live cards are *Widgets: ...* in the command palette.

**In the explorer** (when it has the keyboard): arrows move, `Enter` opens (`Ctrl+Enter` beside), `Backspace` parent folder,
`.` hidden files, `/` search, `n`/`N` new file/folder, `F2` rename, `Delete` trash, `t`/`s` terminal in a new tab / split,
`y`/`Y` copy the full / relative path, `Esc` or `Tab` back to where you were. It follows the file of the focused editor.
**Git:** `Space` stage, `a` all, `u` unstage, `c` commit, `b` branches, `d` diff, `g` log, `x` discard, `p` push, `l` pull.
**Docker:** `s` start, `x` stop, `t` restart, `l` logs, `e` shell, `d` remove.

## Editor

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

## Browser (`Ctrl+Alt+B`, or `tf web ADDRESS`)

Mouse and typing go to the page. `Ctrl+L` address bar (words search), `Ctrl+T` / `Ctrl+W` tab, `Ctrl+PageUp` / `PageDown`
switch, `Ctrl+D` bookmark, `Ctrl+C` copy, `Alt+Left` / `Right` back / forward, `F5` reload, `Ctrl+Q` quit. Downloads ask first.
Logins stay in the config folder (`tf web --private` for a throw-away profile).

## Using a Mac

- The defaults use **Control** and **Option**; `Cmd` also works for the common ones: `Cmd+C/V` copy and paste, `Cmd+T` tab,
  `Cmd+W` pane, `Cmd+D` / `Cmd+Shift+D` split, `Cmd+1`…`9` tab, `Cmd+F` find, `Cmd+B` explorer, `Cmd+Shift+P` palette,
  `Cmd+=` `Cmd+-` `Cmd+0` font, `Cmd+Shift+N` new workspace, `Cmd+Q` quit. Links open with `Cmd+click`.
- On the command line `Option+Left/Right` moves by word, `Cmd+Left/Right` goes to the start or end and `Cmd+Backspace` deletes
  to the start. `Option` types the symbols of your layout (`@ # { } [ ] \ | ~`) and works as Alt for everything else.
- Terminals start a login shell, like Terminal.app does, so `~/.zprofile` is read.
- macOS takes `Ctrl+Space`, `Ctrl+Arrows`, `Ctrl+1`…`9` and `F11`: turn those off in *System Settings → Keyboard → Keyboard
  Shortcuts*, or use the alternative keys above. Function keys need `Fn` unless *Use F1, F2 etc. as standard function keys* is on.
- Settings live in `~/Library/Application Support/mahzenterm`. Programs started from Finder find Homebrew tools by themselves.

On **Linux Mint / GNOME** the desktop takes `Ctrl+Alt+Arrows`: use `Alt+Shift+Arrows` for pane focus. On **KDE** use
`Ctrl+Alt+Shift+D` to detach a pane. On **Windows** the installer
puts `conpty.dll` and `OpenConsole.exe` next to `mahzenterm.exe` (the browser needs them).
