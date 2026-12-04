<p align="center">
  <img src="images/icon.png" width="112" alt="MahzenTerm icon">
</p>

<h1 align="center">MahzenTerm</h1>
<p align="center"><em>A terminal with depth.</em></p>

<p align="center">
A fast native terminal with an editor, file explorer, browser and DevOps panels in one window.<br>
Linux · macOS · Windows · written in Rust
</p>

<p align="center">
  <img src="images/main.png" width="100%" alt="MahzenTerm with the file explorer, terminals, a web page, a PDF and the Kubernetes and token cards in one window">
</p>

## Why MahzenTerm

- **One window.** Edit code, browse files, manage Git, Docker and Kubernetes without leaving the terminal.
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
| **Panels** | Git, Docker, Kubernetes, AI session and token cards, app store for terminal tools |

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

## Install

Tell cargo about the registry once, in `~/.cargo/config.toml`:

```toml
[registries]
repsy = { index = "sparse+https://repo.repsy.io/nuricanozturk/mahzenterm/" }
```

Then:

```sh
cargo install mahzenterm mahzenterm-tf --registry repsy
mahzenterm
```

Needs Rust 1.99 or newer. On Linux install the build libraries first:

```sh
sudo apt install libxkbcommon-dev libwayland-dev libx11-dev libxcursor-dev libxi-dev libxrandr-dev pkg-config
```

Without Rust: take a release archive, keep `mahzenterm` and `tf` in one folder and run `mahzenterm`.

## First steps

| Keys | Action |
|---|---|
| `Ctrl+Shift+P` | Command palette |
| `Ctrl+Shift+T` | New tab |
| `Ctrl+Shift+D` / `Ctrl+Shift+E` | Split right / down |
| `Ctrl+B` | File explorer |
| `Ctrl+K Ctrl+S` | Change shortcuts |

**[All keyboard shortcuts →](SHORTCUTS.md)**

## Learn more

[Guide](GUIDE.md): updating, default terminal, language servers, the `tf` helper, configuration.

## Build from source

```sh
cargo run --release -p mahzenterm
cargo test --workspace
```

Licensed under MIT or Apache-2.0, at your option.
