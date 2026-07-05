# minish

A small Unix shell written in Rust, using only the standard library.

`minish` reads a command line, tokenizes it, parses it into a pipeline of
commands, and runs it — real external programs, multi-stage pipelines
running **concurrently**, `<`/`>` file redirection, and three in-process
builtins (`cd`, `pwd`, `exit`). No `unsafe`, no shelling out to `sh -c`, no
external crates.

```
/home/user/project minish> ls -l | grep ".rs" | wc -l
14
/home/user/project minish> sort < names.txt > sorted.txt
/home/user/project minish> cd /tmp
/tmp minish>
```

---

## Table of contents

- [Architecture](#architecture)
- [Why `cd` cannot be an external program](#why-cd-cannot-be-an-external-program)
- [Module reference](#module-reference)
- [Design decisions](#design-decisions)
- [Grammar](#grammar)
- [Build & run](#build--run)
- [Testing](#testing)
- [Platform requirements](#platform-requirements)
- [Scope](#scope)
- [Stretch goals not implemented](#stretch-goals-not-implemented)
- [Notes for future work](#notes-for-future-work)

---

## Architecture

`minish` is organized as one linear pipeline of pure data transformations,
followed by a single module that is allowed to touch the operating system's
process table. That separation is the whole design:

```mermaid
flowchart LR
    subgraph pure["pure functions — no I/O, fully unit-testable"]
        A["raw line\n(String)"] -->|"lexer::tokenize"| B["Vec&lt;Token&gt;"]
        B -->|"parser::parse"| C["Pipeline\n{ commands: Vec&lt;Cmd&gt; }"]
    end
    C -->|"exec::execute"| D{{"process layer\n(the only module\nallowed to touch\nstd::process)"}}
    D --> E["exit status (i32)"]

    style pure fill:#eef6ff,stroke:#4a7fc9,stroke-width:1px
    style D fill:#fff3e0,stroke:#d98324,stroke-width:2px
```

- **`lexer.rs`** and **`parser.rs`** are pure functions: `&str` in,
  a data structure or an `Err` out. They never open a file, never spawn a
  process, and are fully covered by unit tests that run in microseconds.
- **`exec.rs`** is the only module that touches `std::process`. Everything
  it needs — argv, redirections, pipeline order — has already been
  validated by the time it sees a `Pipeline`.
- **`main.rs`** wires the three together behind a single choke point,
  [`run_line`](src/main.rs), that both the interactive REPL and `minish -c`
  one-shot mode call into, so the two modes can never behave differently.

### Execution flow inside `exec::execute`

```mermaid
flowchart TD
    Start(["Pipeline"]) --> Empty{"commands\nempty?"}
    Empty -- yes --> Zero(["return 0"])
    Empty -- no --> Single{"exactly one\ncommand?"}
    Single -- yes --> Builtin{"argv[0] is\ncd / pwd / exit?"}
    Builtin -- yes --> RunBuiltin["run in-process,\nmutate shell state\n(env::set_current_dir, etc.)"]
    RunBuiltin --> Done1(["return status"])
    Builtin -- no --> Spawn
    Single -- no --> Spawn

    Spawn["for each stage, left to right:\nwire stdin/stdout, then spawn()\nimmediately — do NOT wait yet"]
    Spawn --> AllSpawned{"spawn failed?"}
    AllSpawned -- yes --> Reap127["reap already-spawned\nchildren, return 127"]
    AllSpawned -- no --> Continue{"more stages?"}
    Continue -- yes --> Spawn
    Continue -- no --> WaitAll["wait() on every child\n(zombie prevention)"]
    WaitAll --> Last(["return last command's\nexit status"])
```

The critical property this diagram is meant to make obvious: **every stage
is `spawn()`ed before any stage is `wait()`ed on.** That's what makes
`yes | head -3` terminate instead of hanging — `yes` produces output
forever, so if the shell spawned it, waited for it to finish, and only
*then* spawned `head`, the shell itself would hang before `head` ever ran.
Spawning all stages up front lets the OS pipe buffer and `head`'s early
exit apply backpressure to `yes` the same way a real shell does.

### Pipe wiring

```mermaid
flowchart LR
    subgraph s0["yes"]
        direction LR
        stdin0["stdin: inherit\n(no previous stage)"] -.-> yes["yes"] --> stdout0["stdout: piped"]
    end
    subgraph s1["head -3"]
        direction LR
        stdin1["stdin: ← from yes"] --> head["head -3"] --> stdout1["stdout: inherit\n(last stage → terminal)"]
    end
    stdout0 -- "child.stdout.take()" --> stdin1
```

Each stage's `Stdio` is decided by three competing rules, checked in this
order: an explicit `< file` / `> file` always wins; otherwise a pipe to/from
a neighboring stage; otherwise inherit the shell's own stdin/stdout (for the
first and last stage respectively, in interactive use).

---

## Why `cd` cannot be an external program

`cd` has to run **in the shell's own process**, because "current working
directory" is process-local state maintained by the kernel for each
process individually. If `cd` were compiled as a standalone executable and
spawned like `ls` or `grep`, the sequence would be:

1. `minish` forks/spawns a new child process to run the `cd` binary.
2. That child calls `chdir()` — but it only changes **its own** working
   directory.
3. The child exits. Its process (and the directory change with it)
   disappears.
4. `minish` is completely unaffected — it's still sitting in the directory
   it started in.

The only way `cd` can have any lasting effect is if the code that calls
`chdir()` executes as a statement inside the shell's own `main` loop, which
is exactly what [`exec.rs`](src/exec.rs)'s builtin dispatch does via
`env::set_current_dir`. This is also why `pwd` and `exit` are builtins for
similar (if smaller) reasons: `pwd` wants to report *this* process's CWD
without a race against a child that might `cd` after being asked, and
`exit` wants to terminate the shell's own process, not a child's.

---

## Module reference

| Module | Role | Touches `std::process`? | Unit-testable in isolation? |
|---|---|---|---|
| [`lexer.rs`](src/lexer.rs) | Whitespace/quote-aware tokenizer | No | Yes — pure `&str -> Vec<Token>` |
| [`parser.rs`](src/parser.rs) | Grammar validation, builds `Pipeline`/`Cmd` | No | Yes — pure `Vec<Token> -> Pipeline` |
| [`exec.rs`](src/exec.rs) | Builtins + process spawning, piping, waiting | **Yes — only this module** | Yes, via `Pipeline` values built by hand in tests |
| [`main.rs`](src/main.rs) | REPL loop, `-c` mode, prompt, wires the above together | No (delegates to `exec`) | Yes — `run_line` is the shared entry point under test |

---

## Design decisions

**Tokenizer is a two-state machine (`Normal` / `InQuote(char)`).**
Remembering *which* character opened the quote (rather than a plain
boolean) is what lets `'` and `"` nest correctly relative to each other and
lets both styles share one code path while still closing on the right
character.

**Quoting strips delimiters but never merges words incorrectly.**
`a"b c"d` lexes to one word (`ab cd`) because quote-open/close doesn't by
itself end a word — only whitespace and operators do. This mirrors real
shell behavior and is exercised directly in
[`lexer::tests::test_quoted_and_unquoted_text_merge_into_one_word`](src/lexer.rs).

**The parser tracks two flags, not a full state enum.** `saw_word` answers
"has the *current* command seen its first word yet" (rejecting `| ls` and
`ls | | wc`), and `in_redirection_phase` answers "did we just consume a
redirection's filename" (rejecting `cat < in.txt extra`). Two booleans
were enough to enforce the whole grammar without a heavier parser
framework.

**Redirection filenames are consumed by reaching forward in the token
iterator**, rather than being a separate grammar production the outer loop
dispatches on. `Token::RedirectIn`'s match arm calls `iter.next()` itself
and demands the next token be a `Word`; anything else (end of input,
another operator) is immediately an `Err`. This keeps "a redirect without a
filename" impossible to represent in a valid `Pipeline` at all.

**Builtins are recognized only for single-command pipelines.** `cd | ls`
is rejected from being treated as a builtin invocation (it just falls
through to being looked up on `$PATH`, where it will 127) because this
shell has no subshell/job-control model that would give "piping into or
out of a builtin" a sensible meaning.

**All pipeline stages are spawned before any are waited on.** See
[Execution flow](#execution-flow-inside-execexecute) above — this is the
single most important correctness property in `exec.rs`, and it's what the
`yes | head -3` acceptance test and
[`exec::tests::test_execute_pipeline_runs_concurrently`](src/exec.rs) exist
to pin down.

**Every early-return error path reaps already-spawned children.**
`reap_children` is called before returning `1` (bad redirection file) or
`127` (spawn failure) partway through a multi-stage pipeline, so a failure
on stage 3 of 4 doesn't orphan the first two stages as zombies.

**`Command::new` does PATH resolution for us.** The spec explicitly scopes
hand-rolled `$PATH` searching to a stretch goal; `std::process::Command`
already replicates the standard PATH search (plus `execve`-level argument
handling) correctly and safely, so re-implementing it would only add
surface area for bugs without teaching anything `Command` doesn't already
demonstrate.

---

## Grammar

```text
pipeline    := command ( "|" command )*
command     := word+ redirection*
redirection := ("<" | ">") word
```

Operators (`|`, `<`, `>`) are literal text inside `'...'` or `"..."`
quoting — both quote styles behave identically and neither expands
variables. Whitespace outside quotes is insignificant beyond separating
words.

---

## Build & run

```bash
# Build
cargo build --release

# Interactive REPL
cargo run --release

# One-shot mode (what the grader uses)
cargo run --release -- -c "ls | grep .rs | wc -l"
```

## Testing

```bash
cargo test
```

The suite covers, independently:
- **Lexer**: whitespace collapsing, both quote styles, operators glued
  directly to words with no whitespace, empty quoted strings, unterminated
  quotes, quoted+unquoted text merging into one word.
- **Parser**: simple and multi-stage pipelines, both redirection
  directions on one command, every documented syntax-error shape (leading
  pipe, doubled pipe, trailing pipe, word after a redirection target,
  duplicate same-direction redirection, missing filename), and the empty
  pipeline.
- **Exec**: builtins (`cd` mutating state, `pwd`, unknown-command 127),
  file redirection round-tripping through a real temp file, an unopenable
  input file correctly refusing to run the command, and the concurrency
  property via `yes | head -3`.
- **Main**: the shared `run_line` choke point, `-c` argument parsing, and
  an interactive-style `cd` then `pwd` sequence proving builtins mutate
  state that later lines can observe.

All of the spec's `minish -c "..."` acceptance tests were additionally
verified by diffing output directly against `bash -c "..."` for the same
input, including the redirection round-trip, the concurrency test, the
command-not-found exit code, and the "shell survives a syntax error and
reprompts" behavior.

---

## Platform requirements

`minish` is a Unix shell and needs a Unix-like environment to run external
commands (`ls`, `grep`, `sort`, `wc`, ...) meaningfully. On Windows, use:

- **WSL 2** — recommended
- **Git Bash** or another POSIX-compatible environment

The Rust code itself compiles on any platform Rust supports; it's the
shell's *behavior* (and the presence of the Unix utilities it invokes)
that assumes a Unix-like OS.

---

## Scope

**In scope and implemented:** tokenizing with quote grouping, `|`/`<`/`>`,
concurrent multi-stage pipelines, `cd`/`pwd`/`exit` builtins,
command-not-found handling (status 127), zombie-free process management,
`minish -c` one-shot mode.

**Permanently out of scope** (per the assignment): signals, job control,
`&&` / `||` / `;` chaining, `$VAR` expansion, globbing. Ctrl-C killing the
shell itself is accepted behavior, not a bug.

## Stretch goals not implemented

- [ ] `>>` append redirection
- [ ] Exit status tracking + `&&` / `||` chaining
- [ ] `$VAR` and `$?` expansion
- [ ] Hand-rolled `$PATH` resolution (currently delegated to `Command::new`)

## Notes for future work

- Keep the lexer and parser pure — this is what makes them cheap to test
  and is the main reason bugs have historically been quoting bugs, not
  process-management bugs.
- Add any new syntax to the parser (and its `Cmd`/`Pipeline` structs)
  *before* teaching `exec.rs` to act on it — the parser's job is to make
  invalid states unrepresentable, so the executor should never need to
  re-validate what the parser already guaranteed.
- Preserve the rule that state-mutating builtins stay in-process — if a
  future builtin needs to affect the shell itself (e.g. an `export` that
  should be visible to later commands), it belongs in `exec.rs`'s builtin
  dispatch, not as a spawned process.
- If new user-visible behavior is added, update this README's grammar and
  scope sections so they stay the single source of truth for what the
  shell actually does.