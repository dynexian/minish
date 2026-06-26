mod lexer;
mod parser;
mod exec;

use std::env;
use std::io::{self, Write};
#[cfg(test)]
use std::sync::Mutex;

#[cfg(test)]
pub(crate) static TEST_GUARD: Mutex<()> = Mutex::new(());

fn main() {
    let args: Vec<String> = env::args().collect();

    if let Some(status) = run_from_args(&args) {
        std::process::exit(status);
    }

    let stdin = io::stdin();
    let mut line = String::new();

    loop {
        print!("{}", prompt_string());
        let _ = io::stdout().flush();

        line.clear();
        match stdin.read_line(&mut line) {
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

// Prompt reflects the shell's current working directory.
fn prompt_string() -> String {
    match env::current_dir() {
        Ok(dir) => format!("{} minish> ", dir.display()),
        Err(_) => "minish> ".to_string(),
    }
}

fn run_from_args(args: &[String]) -> Option<i32> {
    if args.len() >= 3 && args[1] == "-c" {
        Some(run_line(&args[2]))
    } else {
        None
    }
}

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
        let args = vec!["minish".to_string(), "-c".to_string(), "nosuchcmd".to_string()];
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
