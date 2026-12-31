<p align="center"><img src="assets/icon.png" alt="" width="112"></p>

<h1 align="center">bigpeek</h1>

<p align="center">Opens text files that are too big for your editor. Instantly.</p>

<img src="docs/demo.gif" alt="bigpeek opens a 5 GB log, jumps to its end, finds every error, shows only those lines and follows the file while it grows" width="100%">

Most editors load a whole file before they show it, so a log of a few gigabytes freezes them or fills the memory. bigpeek reads only the part you are looking at.

## What it does

- **Opens any size at once.** Logs, JSON, CSV or any other text.
- **Finds as you type**, with a mark in the scroll bar for every match.
- **Shows only the matching lines.** Click one and turn the filter off to see what happened around it.
- **Follows a file while it grows**, with or without the filter, so you can watch only the errors arrive.
- **Handles one endless line.** A 2 GB JSON without a single line break scrolls like any other file.
- **Never changes your files.** It only reads them.

## How fast

Measured on a 5 GB log with 65.6 million lines, on a laptop with an Intel i7-12650H:

| What | Time |
| --- | --- |
| Show the first screen | 0.2 ms |
| Count every line | 0.5 s |
| Find all 328,027 errors | 0.1 s |
| Jump anywhere and read a screen | 0.08 ms |

The app itself uses about 105 MB of memory. The file was already in the memory of the system. The first time, counting and searching can only be as fast as your disk. Try it on your own files with `cargo run --release --example speed -- FILE TEXT`.

## Get it

**Windows:** download `bigpeek-setup.msi` from the [latest release](https://github.com/IsmailALLA2/bigpeek/releases/latest) and open it. It installs in a few seconds, only for you, without administrator rights. Open the same file again to repair or remove it. You then have bigpeek on the desktop, in the Start menu, under "Open with", and in new terminals as `bigpeek server.log`. A newer version replaces the old one.

Prefer not to install? `bigpeek.exe` from the same page runs on its own. Windows may warn you about either file, because they are not signed.

**Linux and macOS:** the code compiles for both, but nobody has run it there yet. If you try, please tell me how it went. You need [Rust](https://rustup.rs):

```sh
cargo install --git https://github.com/IsmailALLA2/bigpeek
```

Then drop a file on the window, or start it with one: `bigpeek server.log`

## Keys

| Key | What it does |
| --- | --- |
| `Ctrl+O` | Open a file |
| `Ctrl+F` | Find. Capital letters only matter if you type any |
| `Enter`, `Shift+Enter` | Next and previous match |
| `Ctrl+M` | Show only the matching lines |
| `Ctrl+E` | Follow the end of the file |
| `Ctrl+G` | Go to a line |
| `Ctrl+C` | Copy what you selected, or the line you clicked |

Select with the mouse like anywhere else: drag over text, double-click a word, triple-click a line, or drag over the line numbers for whole lines. A right click offers to copy.

## How it works

1. **The file is mapped, not loaded.** The system hands over just the pages that are read, and takes them back when it needs the memory.
2. **Lines are counted in blocks of 1 MB, on all processor cores at once.** bigpeek remembers two numbers per block instead of the place of every line, so the index of a 5 GB file takes about 80 KB.
3. **To show line 40 million,** it looks up the right block and reads only that one.
4. **When the file grows,** the finished blocks stay valid. Only the new part is counted and searched.

## What it does not do yet

- Wrap long lines
- Show Arabic, Chinese and other letters that its built-in font lacks
- Edit files, on purpose

On Windows, another program cannot empty a log while bigpeek has it open. Adding to it, renaming it and starting a new one all work.

## License

[MIT](LICENSE)
