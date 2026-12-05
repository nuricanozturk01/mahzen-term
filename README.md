<p align="center">
  <img src="images/icon.png" width="112" alt="MahzenTerm icon">
</p>

<h1 align="center">MahzenTerm</h1>
<p align="center"><em>A terminal with depth.</em></p>

<p align="center">
A fast native terminal with an editor, file explorer, browser, developer widgets and DevOps panels in one window.<br>
Linux · macOS · Windows · written in Rust
</p>

<p align="center">
  <img src="images/main.png" width="100%" alt="MahzenTerm with the file explorer, terminals, a web page, a PDF and the Kubernetes and token cards in one window">
</p>

## Why MahzenTerm

- **One window.** Edit code, browse files, manage Git, Docker and Kubernetes without leaving the terminal.
- **It sees what you see.** Errors from every pane, who holds port 3000, what is still running and what just failed,
  without copying output into another tool ([widgets](#widgets)).
- **Fast.** First frame in about 20 ms, a key on screen in about 3 ms.
- **Light.** About 25 MB of memory and no CPU when idle; ten full tabs stay near 50 MB.
- **Yours.** Every action is in the command palette and every key can be changed.

<sub>Measured on Linux (Ryzen 7 9700X, 1920×1080, virtual X server). Your machine will differ.</sub>

## Features

| | |
|---|---|
| **Terminal** | Tabs, splits, workspaces, search, clickable links, images, 11 themes, session restore |
| **Editor** | VS Code keys, syntax colours, language servers (completion, go to definition, rename, format) |
| **Files** | Explorer with Git marks; opens documents, PDF, images, video and archives |
| **Browser** | Chrome inside a pane, plus a light text browser |
| **Panels** | Git, Docker, Kubernetes, app store for terminal tools |
| **[Widgets](#widgets)** | Errors, Ports, Jobs, Tasks, History, CI, Health, Clipboard, Git, Docker, Kubernetes, AI cards |

### Files, code and terminal side by side

![File explorer, code editor and terminal side by side](images/hero.png)

### Code with language servers

![Java in the editor](images/editor-java.png)

### Browse the web in a pane

![A page rendered by Chrome inside a pane](images/browser.png)

### Spread workspaces across screens

![A workspace in a window of its own](images/workspaces.png)

### Do anything from the palette

![The command palette](images/palette.png)

## Widgets

Small live panels for what you keep checking. Place one as a floating card from the palette (*Widgets: ...*), or open
it as a tab or window. Most also have a keyboard panel. A widget that is not shown asks nothing.

### Find and fix

<table>
<tr>
<td width="50%" valign="top"><b>Errors</b> <br><code>Ctrl+Alt+I</code><br>Compiler errors, stack traces and failed tests from every pane. Jump to the line, open the file, or copy the block.<br><br><img src="images/widgets/errors.png" width="315" alt="Errors card"></td>
<td width="50%" valign="top"><b>Ports</b> <br><code>Ctrl+Alt+N</code><br>Which program holds which port, from which folder, and whether the network can reach it. Open it or free it.<br><br><img src="images/widgets/ports.png" width="315" alt="Ports card"></td>
</tr>
<tr>
<td width="50%" valign="top"><b>Jobs</b> <br><code>Ctrl+Alt+M</code><br>What runs in every tab and workspace and what just ended. Long commands you are not watching notify you.<br><br><img src="images/widgets/jobs.png" width="315" alt="Jobs card"></td>
<td width="50%" valign="top"><b>History</b> <br><code>Ctrl+Alt+H</code><br>Past commands with exit status and time, this folder first. Enter puts one on the command line.<br><br><img src="images/widgets/history.png" width="315" alt="History card"></td>
</tr>
</table>

![Errors panel](images/widgets/panel-errors.png)

![Ports panel](images/widgets/panel-ports.png)

![History panel](images/widgets/panel-history.png)

### Build and ship

<table>
<tr>
<td width="50%" valign="top"><b>Tasks</b> <br><code>Ctrl+Alt+Z</code><br>Package scripts, make targets, cargo and more, one key to run, with the last result.<br><br><img src="images/widgets/tasks.png" width="315" alt="Tasks card"></td>
<td width="50%" valign="top"><b>CI</b> <br><code>Ctrl+Alt+C</code><br>GitHub Actions runs of your branch, a notification when one ends, the failed log one key away.<br><br><img src="images/widgets/ci.png" width="315" alt="CI card"></td>
</tr>
<tr>
<td width="50%" valign="top"><b>Health</b> <br><code>Ctrl+Alt+Shift+H</code><br>Status code and latency of the URLs you list; a notification when one goes down.<br><br><img src="images/widgets/health.png" width="315" alt="Health card"></td>
<td width="50%" valign="top"><b>Clipboard</b> <br><code>Ctrl+Alt+V</code><br>Decodes a JWT, JSON, base64 or timestamp on your machine. Nothing is sent anywhere.<br><br><img src="images/widgets/clipboard.png" width="315" alt="Clipboard card"></td>
</tr>
</table>

### Your environment

<table>
<tr>
<td width="50%" valign="top"><b>Git</b> <br><code>Ctrl+Alt+G for the panel</code><br>Branch, changes and last commit of the focused folder.<br><br><img src="images/widgets/git.png" width="315" alt="Git card"></td>
<td width="50%" valign="top"><b>Docker</b> <br><code>Ctrl+Alt+Y for the panel</code><br>Containers with their health.<br><br><img src="images/widgets/docker.png" width="315" alt="Docker card"></td>
</tr>
<tr>
<td width="50%" valign="top"><b>Kubernetes</b> <br><code>Ctrl+Alt+K for the panel</code><br>Context, namespace and pods that need attention.<br><br><img src="images/widgets/kubernetes.png" width="315" alt="Kubernetes card"></td>
<td width="50%" valign="top"><b>AI sessions</b> <br><code>Ctrl+Alt+A</code><br>Claude Code and Codex sessions; jump to the one that waits for you.<br><br><img src="images/widgets/ai-sessions.png" width="315" alt="AI sessions card"></td>
</tr>
<tr>
<td width="50%" valign="top"><b>Token usage</b> <br><code>Ctrl+Alt+U</code><br>Tokens used today and in the last hour.<br><br><img src="images/widgets/ai-usage.png" width="315" alt="Token usage card"></td>
</tr>
</table>

The status line takes widgets too (context, CPU, memory, clock, your own commands):

![Status line](images/widgets/statusbar.png)

<sub>Screenshots use made-up demo data. How to set them up: [GUIDE.md](GUIDE.md#widgets).</sub>

## Install

Ready-made packages are on the [releases page](https://github.com/nuricanozturk01/mahzen-term/releases): `.deb` (Linux),
`.dmg` (macOS, Apple silicon) and `-setup.exe` (Windows, installs for the current user and can
add `tf` to your PATH).

Or build with cargo, from [crates.io](https://crates.io/users/nuricanozturk01):

```sh
cargo install mahzenterm mahzenterm-tf
mahzenterm
```

Or from the Repsy registry. Tell cargo about it once, in `~/.cargo/config.toml`:

```toml
[registries]
repsy = { index = "sparse+https://repo.repsy.io/nuricanozturk/mahzenterm/" }
```

Then:

```sh
cargo install mahzenterm mahzenterm-tf --registry repsy
```

Needs Rust 1.99 or newer. On Linux install the build libraries first:

```sh
sudo apt install libxkbcommon-dev libwayland-dev libx11-dev libxcursor-dev libxi-dev libxrandr-dev pkg-config
```

## First steps

| Keys | Action |
|---|---|
| `Ctrl+Shift+P` | Command palette |
| `Ctrl+Shift+T` | New tab |
| `Ctrl+Shift+D` / `Ctrl+Shift+E` | Split right / down |
| `Ctrl+B` | File explorer |
| `Ctrl+Alt+I` / `Ctrl+Alt+N` / `Ctrl+Alt+M` | Errors / ports / running jobs |
| `Ctrl+Alt+Z` / `Ctrl+Alt+H` | Project tasks / command history |
| `Ctrl+K Ctrl+S` | Change shortcuts |

**[All keyboard shortcuts →](SHORTCUTS.md)**

## Learn more

[Guide](GUIDE.md): updating, default terminal, widgets and shell integration, language servers, the `tf` helper, configuration.

## Build from source

```sh
cargo run --release -p mahzenterm
cargo test --workspace
```

Licensed under MIT or Apache-2.0, at your option.
