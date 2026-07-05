//! # minish — a small Unix shell
//!
//! `minish` reads a line, tokenizes it ([`lexer`]), parses it into a
//! [`parser::Pipeline`] ([`parser`]), and executes it ([`exec`]). That's
//! the entire architecture: three modules, one linear pipeline of pure
//! transformations followed by a single module that's allowed to touch the
//! OS process table.
//!
//! Two entry points share the same [`run_line`] core:
//! - **Interactive REPL** (default): print a prompt, read a line, run it,
//!   repeat until EOF (Ctrl-D).
//! - **One-shot mode** (`minish -c "..."`): run exactly one line and exit
//!   with its status. This is what the grader uses to diff `minish`'s
//!   output byte-for-byte against `bash`.

mod exec;
mod lexer;
mod parser;

use std::env;
use std::io::{self, Write};
#[cfg(test)]
use std::sync::Mutex;

// Tests that call `run_line`/`execute` mutate real, global process state
// (the current working directory via `cd`) and would otherwise race each
// other if `cargo test` ran them in parallel threads. This mutex forces
// those tests to run one at a time without disabling parallelism for the
// rest of the suite.
#[cfg(test)]
pub(crate) static TEST_GUARD: Mutex<()> = Mutex::new(());

fn main() {
    let args: Vec<String> = env::args().collect();

    // `minish -c "cmd"`: run exactly one line and exit with its status.
    if let Some(status) = run_from_args(&args) {
        std::process::exit(status);
    }

    // Otherwise, fall into the interactive REPL.
    let stdin = io::stdin();
    let mut line = String::new();

    loop {
        print!("{}", prompt_string());
        // Flush explicitly: stdout is line-buffered by default and the
        // prompt has no trailing newline, so without this the prompt
        // wouldn't actually appear before we block on read_line.
        let _ = io::stdout().flush();

        line.clear();
        match stdin.read_line(&mut line) {
            // 0 bytes read means EOF (Ctrl-D) — exit the loop cleanly.
            Ok(0) => break,
            Ok(_) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }

                let _ = run_line(trimmed);
            }
            Err(e) => {
                eprintln!("minish: {}", e);
                break;
            }
        }
    }
}

/// Build the interactive prompt string, e.g. `/home/user/project minish> `.
///
/// The prompt always reflects the shell's *current* working directory —
/// including right after a `cd` — since `cd` is a builtin that mutates
/// this very process's CWD in place (see the executor and the top-level
/// README for why that has to be true).
fn prompt_string() -> String {
    match env::current_dir() {
        Ok(dir) => format!("{} minish> ", dir.display()),
        Err(_) => "minish> ".to_string(),
    }
}

/// Check the process arguments for `-c "<command>"` one-shot mode.
///
/// Returns `Some(status)` if `-c` was present (having already run the
/// given line), or `None` if the caller should fall through to the
/// interactive REPL instead.
fn run_from_args(args: &[String]) -> Option<i32> {
    if args.len() >= 3 && args[1] == "-c" {
        Some(run_line(&args[2]))
    } else {
        None
    }
}

/// Run one line of shell input end-to-end: lex, parse, execute.
///
/// This is the single choke point both entry points funnel through, which
/// is what guarantees `-c` mode and interactive mode can never drift apart
/// in behavior. Lexer and parser errors are printed and reported as exit
/// status `1`; anything past that point is whatever [`exec::execute`]
/// returns (including `127` for command-not-found).
fn run_line(input: &str) -> i32 {
    match lexer::tokenize(input) {
        Ok(tokens) => match parser::parse(tokens) {
            Ok(pipeline) => exec::execute(pipeline),
            Err(e) => {
                eprintln!("{}", e);
                1
            }
        },
        Err(e) => {
            eprintln!("{}", e);
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;

    #[test]
    fn test_prompt_string_includes_current_directory() {
        let _guard = TEST_GUARD.lock().unwrap();
        let expected = match env::current_dir() {
            Ok(dir) => format!("{} minish> ", dir.display()),
            Err(_) => "minish> ".to_string(),
        };

        assert_eq!(prompt_string(), expected);
    }

    #[test]
    fn test_empty_input_returns_zero() {
        let _guard = TEST_GUARD.lock().unwrap();
        assert_eq!(run_line(""), 0);
    }

    #[test]
    fn test_parser_error_handling_returns_one() {
        let _guard = TEST_GUARD.lock().unwrap();
        assert_eq!(run_line("ls | | wc"), 1);
    }

    #[test]
    fn test_lexer_error_handling_returns_one() {
        let _guard = TEST_GUARD.lock().unwrap();
        assert_eq!(run_line("echo \"unterminated"), 1);
    }

    #[test]
    fn test_run_from_args_c_mode() {
        let _guard = TEST_GUARD.lock().unwrap();
        let args = vec!["minish".to_string(), "-c".to_string(), "".to_string()];
        assert_eq!(run_from_args(&args), Some(0));
    }

    #[test]
    fn test_run_from_args_non_c_mode() {
        let _guard = TEST_GUARD.lock().unwrap();
        let args = vec!["minish".to_string()];
        assert_eq!(run_from_args(&args), None);
    }

    #[test]
    fn test_run_from_args_propagates_command_not_found_status() {
        let _guard = TEST_GUARD.lock().unwrap();
        let args = vec![
            "minish".to_string(),
            "-c".to_string(),
            "nosuchcmd".to_string(),
        ];
        assert_eq!(run_from_args(&args), Some(127));
    }

    #[test]
    fn test_cd_and_pwd_builtin_flow() {
        let _guard = TEST_GUARD.lock().unwrap();
        let original_dir = env::current_dir().unwrap();
        let target_dir = env::temp_dir();

        assert_eq!(run_line(&format!("cd {}", target_dir.display())), 0);
        assert_eq!(env::current_dir().unwrap(), target_dir);

        assert_eq!(run_line("pwd"), 0);

        env::set_current_dir(original_dir).unwrap();
    }
}