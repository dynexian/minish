//! # Exec — the process layer
//!
//! This is the **only** module in `minish` allowed to touch `std::process`.
//! Everything upstream (`lexer.rs`, `parser.rs`) is pure data transformation;
//! this module is where a [`Pipeline`] actually becomes running processes.
//!
//! Three responsibilities live here, and they map directly onto the "why
//! does a shell need to be a real program and not just a `for` loop around
//! `system()`" lesson from OSTEP ch. 5:
//!
//! 1. **Builtins run in-process.** `cd` changes *this* process's working
//!    directory; if it were spawned as a child, only the child would move
//!    and the shell itself would stay put the moment that child exited.
//!    See the top-level README for the full answer to "why can't `cd` be
//!    an external program?".
//! 2. **Pipeline stages are spawned concurrently, not sequentially.** All
//!    children in a pipeline are started before we wait on any of them.
//!    This matters for anything that produces unbounded/streaming output —
//!    `yes | head -3` is the canonical proof: `yes` never terminates on its
//!    own, so a shell that spawns `yes`, waits for it to exit, *then*
//!    spawns `head` would hang forever. Concurrent spawning lets `head`
//!    read three lines, close its end of the pipe, and let `yes` receive a
//!    `SIGPIPE`/write-error and exit.
//! 3. **No zombies, ever.** Every `Child` we spawn is eventually `.wait()`ed
//!    on — including on every early-return error path — so the OS can
//!    reclaim its exit status and it never lingers as `<defunct>`.

use crate::parser::Pipeline;
use std::env;
use std::fs::File;
use std::process::{Child, Command, Stdio};

/// Wait on every child in `children`, discarding the status.
///
/// Used on error paths (e.g. a mid-pipeline redirection target that fails
/// to open) where we're about to bail out early but must not abandon any
/// process we've *already* spawned — an unwaited child becomes a zombie.
fn reap_children(children: &mut Vec<Child>) {
    for mut child in children.drain(..) {
        let _ = child.wait();
    }
}

/// Run a parsed [`Pipeline`] to completion and return its exit status.
///
/// - An empty pipeline (blank input line) is a no-op that succeeds with `0`.
/// - A single-command pipeline is first checked against the builtin table
///   (`cd`, `pwd`, `exit`); builtin names always win over anything with the
///   same name on `$PATH`.
/// - Anything else is spawned as one or more real OS processes, wired
///   together with pipes and/or file redirections, run concurrently, and
///   waited on. The pipeline's overall status is the **last** command's
///   exit status, matching the shells this one is meant to resemble.
pub fn execute(pipeline: Pipeline) -> i32 {
    if pipeline.commands.is_empty() {
        return 0;
    }

    // --- 1. Intercept builtins -------------------------------------------
    // Builtins only make sense as a standalone command, not as one stage of
    // a multi-command pipeline (`cd /tmp | ls` isn't meaningful here: `cd`
    // would just be spawned with the wrong semantics if we let it fall
    // through, and this simple shell has no subshell/job model to make
    // sense of piping a state-mutating builtin anyway).
    if pipeline.commands.len() == 1 {
        let cmd = &pipeline.commands[0];

        if cmd.argv.is_empty() {
            return 0;
        }

        let prog = &cmd.argv[0];

        match prog.as_str() {
            "exit" => std::process::exit(0),
            "pwd" => {
                match env::current_dir() {
                    Ok(dir) => println!("{}", dir.display()),
                    Err(e) => eprintln!("minish: pwd error: {}", e),
                }
                return 0;
            }
            "cd" => {
                // No argument -> $HOME (falling back to $USERPROFILE so
                // this also behaves sanely if ever run on Windows).
                let target = if cmd.argv.len() > 1 {
                    cmd.argv[1].clone()
                } else {
                    match env::var("HOME").or_else(|_| env::var("USERPROFILE")) {
                        Ok(home) => home,
                        Err(_) => {
                            eprintln!("minish: cd: HOME not set");
                            return 1;
                        }
                    }
                };

                // This is the in-process state mutation that makes `cd` a
                // builtin in the first place: it changes *this* process's
                // CWD, which every subsequent command (and the prompt)
                // will see.
                if let Err(e) = env::set_current_dir(&target) {
                    eprintln!("minish: cd: {}: {}", target, e);
                    return 1;
                }
                return 0;
            }
            _ => {} // Not a builtin — fall through to the external-command engine.
        }
    }

    // --- 2. The external-command engine -----------------------------------
    let mut children: Vec<Child> = Vec::new();

    // Holds the read-end of the *previous* stage's pipe (as a Stdio),
    // waiting to be handed to the *next* stage's stdin. `None` for the
    // first command in the pipeline.
    let mut prev_pipe_in: Option<Stdio> = None;
    let cmd_count = pipeline.commands.len();

    for (i, cmd) in pipeline.commands.into_iter().enumerate() {
        if cmd.argv.is_empty() {
            return 0;
        }

        let prog = &cmd.argv[0];
        let mut os_cmd = Command::new(prog);

        // argv[0] is the program name; everything after it is arguments.
        os_cmd.args(&cmd.argv[1..]);

        // --- stdin wiring ---
        // Priority: explicit `< file` beats an incoming pipe, which beats
        // "first command in an interactive pipeline reads the terminal".
        if let Some(ref infile) = cmd.stdin_from {
            match File::open(infile) {
                Ok(file) => {
                    os_cmd.stdin(Stdio::from(file));
                }
                Err(e) => {
                    eprintln!("minish: {}: {}", infile, e);
                    // We may already have earlier pipeline stages running
                    // (e.g. `bad_stage2 < missing.txt` after stage 1 was
                    // already spawned) — reap them before bailing so they
                    // don't zombie.
                    reap_children(&mut children);
                    return 1; // Abort the whole pipeline; the file never opened.
                }
            }
        } else if let Some(pipe_in) = prev_pipe_in.take() {
            // Wire in the previous stage's stdout directly as our stdin.
            os_cmd.stdin(pipe_in);
        } else {
            // First stage, no `<` redirection: inherit the shell's own
            // stdin (the user's keyboard, in interactive mode).
            os_cmd.stdin(Stdio::inherit());
        }

        // --- stdout wiring ---
        let is_last = i == cmd_count - 1;

        if let Some(ref outfile) = cmd.stdout_to {
            // `> file` always wins, even mid-pipeline.
            match File::create(outfile) {
                Ok(file) => {
                    os_cmd.stdout(Stdio::from(file));
                }
                Err(e) => {
                    eprintln!("minish: {}: {}", outfile, e);
                    reap_children(&mut children);
                    return 1;
                }
            }
        } else if !is_last {
            // Not the last stage and no file redirect: pipe stdout in
            // memory so the next stage can read it.
            os_cmd.stdout(Stdio::piped());
        } else {
            // Last stage, no redirect: print straight to the terminal.
            os_cmd.stdout(Stdio::inherit());
        }

        // --- spawn ---
        // This is the concurrency-critical step: we spawn *and move on*
        // immediately, rather than spawning-then-waiting one stage at a
        // time. All stages of the pipeline are alive simultaneously,
        // exactly like a real shell, which is what lets something like
        // `yes | head -3` terminate instead of hanging on the infinite
        // producer.
        match os_cmd.spawn() {
            Ok(mut child) => {
                // If this stage's stdout was piped (i.e. it feeds the next
                // stage and wasn't redirected to a file), grab the read
                // end now so the next loop iteration can hand it off.
                if !is_last && cmd.stdout_to.is_none() {
                    if let Some(stdout) = child.stdout.take() {
                        prev_pipe_in = Some(Stdio::from(stdout));
                    }
                }
                children.push(child);
            }
            Err(_) => {
                // std::process::Command::spawn's PATH lookup failed to
                // find this program at all. 127 is the conventional Unix
                // "command not found" exit status.
                eprintln!("minish: command not found: {}", prog);
                reap_children(&mut children);
                return 127;
            }
        }
    }

    // --- 3. The wait loop (zombie prevention) ------------------------------
    // Every process we spawned above must be waited on exactly once, no
    // matter how the pipeline turns out, or it becomes a zombie
    // (<defunct>) until the shell itself eventually exits.
    let mut final_status = 0;
    for mut child in children {
        match child.wait() {
            Ok(status) => {
                if let Some(code) = status.code() {
                    final_status = code;
                }
            }
            Err(e) => eprintln!("minish: wait failed: {}", e),
        }
    }

    // A pipeline's exit status is the status of its *last* stage — earlier
    // stages' failures are visible (e.g. via stderr) but don't change the
    // reported code, matching standard shell behavior (without `pipefail`).
    final_status
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::Cmd;
    use crate::TEST_GUARD;
    use std::env;

    #[test]
    fn test_execute_empty_pipeline_returns_zero() {
        let _guard = TEST_GUARD.lock().unwrap();
        let pipeline = Pipeline { commands: vec![] };
        assert_eq!(execute(pipeline), 0);
    }

    #[test]
    fn test_execute_cd_changes_current_dir() {
        let _guard = TEST_GUARD.lock().unwrap();
        let original_dir = env::current_dir().unwrap();
        let target_dir = env::temp_dir();

        let pipeline = Pipeline {
            commands: vec![Cmd {
                argv: vec!["cd".to_string(), target_dir.display().to_string()],
                stdin_from: None,
                stdout_to: None,
            }],
        };

        assert_eq!(execute(pipeline), 0);
        assert_eq!(env::current_dir().unwrap(), target_dir);

        env::set_current_dir(original_dir).unwrap();
    }

    #[test]
    fn test_execute_pwd_is_builtin_success() {
        let _guard = TEST_GUARD.lock().unwrap();
        let pipeline = Pipeline {
            commands: vec![Cmd {
                argv: vec!["pwd".to_string()],
                stdin_from: None,
                stdout_to: None,
            }],
        };

        assert_eq!(execute(pipeline), 0);
    }

    #[test]
    fn test_execute_unknown_command_returns_127() {
        let _guard = TEST_GUARD.lock().unwrap();
        let pipeline = Pipeline {
            commands: vec![Cmd {
                argv: vec!["nosuchcmd".to_string()],
                stdin_from: None,
                stdout_to: None,
            }],
        };

        assert_eq!(execute(pipeline), 127);
    }

    #[test]
    fn test_execute_redirection_writes_and_reads_file() {
        let _guard = TEST_GUARD.lock().unwrap();
        let original_dir = env::current_dir().unwrap();
        let temp_dir = env::temp_dir().join(format!("minish-redir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();
        env::set_current_dir(&temp_dir).unwrap();

        let output_file = "redir-out.txt";
        let write_pipeline = Pipeline {
            commands: vec![Cmd {
                argv: vec!["echo".to_string(), "data".to_string()],
                stdin_from: None,
                stdout_to: Some(output_file.to_string()),
            }],
        };

        assert_eq!(execute(write_pipeline), 0);
        assert_eq!(std::fs::read_to_string(output_file).unwrap(), "data\n");

        let read_pipeline = Pipeline {
            commands: vec![Cmd {
                argv: vec!["cat".to_string()],
                stdin_from: Some(output_file.to_string()),
                stdout_to: None,
            }],
        };

        assert_eq!(execute(read_pipeline), 0);

        env::set_current_dir(original_dir).unwrap();
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_execute_pipeline_runs_concurrently() {
        let _guard = TEST_GUARD.lock().unwrap();
        // If stages were spawned sequentially (spawn `yes`, wait for it,
        // *then* spawn `head`), this would hang forever since `yes` never
        // exits on its own. Concurrent spawning is what makes it possible
        // for `head -3` to close the pipe after three lines and let `yes`
        // receive a write error.
        let pipeline = Pipeline {
            commands: vec![
                Cmd {
                    argv: vec!["yes".to_string()],
                    stdin_from: None,
                    stdout_to: None,
                },
                Cmd {
                    argv: vec!["head".to_string(), "-3".to_string()],
                    stdin_from: None,
                    stdout_to: None,
                },
            ],
        };

        assert_eq!(execute(pipeline), 0);
    }

    #[test]
    fn test_execute_unopenable_input_file_does_not_run_command() {
        let _guard = TEST_GUARD.lock().unwrap();
        let pipeline = Pipeline {
            commands: vec![Cmd {
                argv: vec!["cat".to_string()],
                stdin_from: Some("/definitely/does/not/exist.txt".to_string()),
                stdout_to: None,
            }],
        };

        assert_eq!(execute(pipeline), 1);
    }

    #[test]
    fn test_execute_three_stage_pipeline_status_is_last_command() {
        let _guard = TEST_GUARD.lock().unwrap();
        // `printf 'b\na\nc\n' | sort | head -2` — status should reflect
        // `head`, the last stage, regardless of the earlier stages.
        let pipeline = Pipeline {
            commands: vec![
                Cmd {
                    argv: vec!["printf".to_string(), "b\na\nc\n".to_string()],
                    stdin_from: None,
                    stdout_to: None,
                },
                Cmd {
                    argv: vec!["sort".to_string()],
                    stdin_from: None,
                    stdout_to: None,
                },
                Cmd {
                    argv: vec!["head".to_string(), "-2".to_string()],
                    stdin_from: None,
                    stdout_to: None,
                },
            ],
        };

        assert_eq!(execute(pipeline), 0);
    }
}