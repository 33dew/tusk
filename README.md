<div align="center">

<img src="assets/app/icon.png" width="128" height="128" alt="Tusk icon">

# Tusk

**A fast, native PHP & Laravel IDE for macOS, written in Rust.**

No Electron, no JVM. Tusk starts instantly, indexes large projects in seconds and stays out of your way.

<img src="docs/screenshot.png" alt="Tusk editing a Laravel model" width="900">

</div>

---

## Why Tusk

Most PHP IDEs are either heavy (JVM-based) or generic editors that need a stack of plugins before they understand Laravel. Tusk is built specifically for modern PHP and Laravel projects, on top of [GPUI](https://www.gpui.rs) — the GPU-accelerated UI framework — with a tree-sitter powered PHP index underneath.

## Features

### Editor
- GPU-rendered editor with syntax highlighting for PHP, Blade, JavaScript, TypeScript, Vue, JSON, YAML, CSS, HTML, SQL and Markdown
- Multiple cursors, select next / all occurrences, code folding, line moving and duplication
- Find & replace, Go to Line, back / forward navigation
- Split editor with two side-by-side panes sharing the same buffers
- External file changes are picked up automatically

### PHP intelligence
- Project-wide symbol index (classes, interfaces, traits, enums, functions, constants) including `vendor/`
- Go to Definition (⌘B / ⌘-click), Go to Implementation, Find Usages, Rename Symbol
- When the type is unknown, a chooser lists every matching declaration instead of guessing
- Context-aware completions and parameter hints while typing call arguments
- Optimize Imports removes unused `use` statements and sorts the rest
- Quick fixes (⌥↩): import an unknown class, create a missing method in the right class, optimize imports
- Pasting code copied from another PHP file adds the `use` statements it needs
- The index is cached on disk, so reopening a project only re-parses files that changed
- File structure view with methods, properties and their types

### Laravel
- ⌘-click on strings jumps to the right place: `env('KEY')` → `.env`, `config('mail.from')` → config file, `route('name')`, `view('…')`, `__('…')`, Blade `@include` and `<x-…>` components
- Completions for config keys, translation keys, view names and route names
- Eloquent: static calls on models, scopes, relations and columns from migrations resolve through query chains (`Book::published()->first()->author->name`)
- Blade completes `$variables` passed from controllers (`view('…', compact(…))`, arrays, `->with()`) and `@foreach` loops
- Path completions in `.gitignore` and other ignore files
- Routes, Artisan commands and Eloquent models panels (models include columns read from migrations)
- **Tinker** — a scratchpad that runs PHP inside your app and shows the result of every statement, with timings and exceptions
- **`.env` editor** — table view with hidden secrets and a diff against `.env.example`
- **Database browser** — tables, schema, sortable paginated rows and a SQL console, connecting through your Laravel connection (any driver)
- Docker Compose aware: Tusk detects your app container and runs PHP there or locally, per project

### Tools
- **Xdebug debugger** (DBGp) — breakpoints, call stack, variables, expression evaluation, step over / into / out, automatic path mapping for Docker
- **Tests** — Pest and PHPUnit runner with per-file and per-test runs and watch mode
- **Code quality** — PHPStan (respects your level and baseline) and Laravel Pint
- **Git** — changes, diffs and commits without leaving the editor
- **Terminal** — built-in terminal powered by `alacritty_terminal`
- **Tasks** — run Makefile targets and Composer / npm scripts
- Search Everywhere, Go to File, Go to Symbol, Find in Files and an action palette

### Comfort
- Dark and light themes
- Fully remappable keyboard shortcuts with conflict detection
- Open folders by dropping them on the Dock icon or via **Open With**

## Install

Download `Tusk-<version>.dmg` from [Releases](https://github.com/33dew/tusk/releases) and drag Tusk to Applications. The build is a universal binary for Apple silicon and Intel.

Tusk is not notarized by Apple yet, so macOS blocks the first launch. Allow it once with either:

```sh
xattr -dr com.apple.quarantine /Applications/Tusk.app
```

or open Tusk, then go to **System Settings → Privacy & Security** and click **Open Anyway**.

## Requirements

- macOS 12 or newer
- [Rust](https://rustup.rs) 1.88 or newer
- PHP 8.x for Tinker, the database browser and tests — either locally or in a Docker Compose container
- Optional: Xdebug 3, PHPStan, Laravel Pint

## Building

Run from source:

```sh
git clone https://github.com/33dew/tusk.git
cd tusk
cargo run --release -p tusk-app -- /path/to/your/project
```

Build a proper macOS app bundle (`target/release/Tusk.app`) with icon and file associations:

```sh
./scripts/bundle-macos.sh
cp -R target/release/Tusk.app /Applications/
```

The bundle is ad-hoc signed, so it runs on the machine it was built on. `./scripts/package-dmg.sh` then writes a `.dmg` and `.zip` to `target/dist/`.

Pushing a `v*` tag runs the release workflow, which builds a universal app and publishes it on GitHub Releases.

## Keyboard shortcuts

| Action | Shortcut |
| --- | --- |
| Search everywhere | ⇧⇧ |
| Find action | ⇧⌘P |
| Go to file | ⌘P |
| Go to symbol | ⌥⌘O |
| Find in files | ⇧⌘F |
| Go to definition | ⌘B, F12, ⌘-click |
| Go to implementation | ⌥⌘B |
| Optimize imports | ⌃⌥O |
| Quick fixes | ⌥↩ |
| Find usages | ⌥F7 |
| Rename symbol | ⇧F6 |
| Split editor right | ⌥⌘\ |
| Toggle terminal | ⌃\` |
| Tests | ⇧⌘T |
| Laravel routes | ⇧⌘R |
| Eloquent models | ⇧⌘M |
| Tinker | ⇧⌘K |
| Database | ⇧⌘D |
| Toggle breakpoint | ⌘F8 |
| Debug: resume / step over / step into / step out | F9 / F8 / F7 / ⇧F8 |
| Settings | ⌘, |

Every shortcut can be changed in **Settings → Keyboard shortcuts**.

## Debugging with Xdebug

Tusk listens for Xdebug on port `9003`. A minimal configuration:

```ini
zend_extension=xdebug
xdebug.mode=debug
xdebug.start_with_request=trigger
xdebug.client_port=9003
; inside Docker:
xdebug.client_host=host.docker.internal
```

Paths between the container and your disk are mapped automatically from `compose.yaml`.

## Project layout

```
crates/
  tusk-app    the application: UI, editor, workspace and tool panels
  tusk-php    tree-sitter based PHP indexer, resolver and usages
  tusk-git    git status, diffs and commits
  tusk-text   rope-based text buffer
assets/       fonts, icons and PHP helper scripts
scripts/      macOS bundling and icon generation
```

Run the test suite with:

```sh
cargo test
```

## License

[MIT](LICENSE) © Michał Romanowski
