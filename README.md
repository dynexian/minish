# minish

A small Unix shell written in Rust using only the standard library.

## What it does

`minish` is a teaching shell that supports real external commands, pipelines, redirection, and a few builtins that must mutate shell state in-process.

Implemented behavior:

- tokenization with whitespace collapsing and quote grouping
- `|`, `<`, and `>` syntax
- concurrent multi-stage pipelines
- builtins: `cd`, `pwd`, and `exit`
- `minish -c "..."` for one-shot execution

## Why `cd` is built in

`cd` cannot be an external program because it must change the current working directory of the shell process itself. If `cd` ran as a separate process, only that child would move directories and the shell would stay where it was.

## Platform requirements

`minish` is a Unix shell and requires a Unix-like environment to run external commands effectively. On Windows, use:

- **WSL 2** (Windows Subsystem for Linux) - recommended
- **Git Bash** or other POSIX-compatible shell environment

The Rust build itself works on any platform; the shell's behavior depends on the availability of Unix utilities like `ls`, `grep`, `sort`, etc.

## Usage

Start the interactive shell with:

```bash
cargo run
```

Run a single command line and exit with:

```bash
cargo run -- -c "echo hello"
```

## Testing

The project is designed to be verified with unit tests and command-line behavior checks. The current suite covers lexer, parser, builtins, redirection, command-not-found handling, and concurrent pipelines.

Run everything with:

```bash
cargo test
```

## Notes for future work

- Keep the lexer and parser pure so they remain easy to unit test.
- Add any new syntax in the parser before teaching the executor how to run it.
- Preserve the rule that builtins which mutate shell state stay in-process.
- If you add new deployment-facing behavior, document the user-visible contract in this README.
