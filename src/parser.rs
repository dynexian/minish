//! # Parser — the pure syntax layer
//!
//! This module consumes the flat [`Token`](crate::lexer::Token) stream
//! produced by the lexer and turns it into a [`Pipeline`]: a small, plain
//! data structure with **no behavior**. Like the lexer, `parse` is a pure
//! function — it validates grammar and records redirections, but it never
//! opens a file or spawns a process. That responsibility belongs entirely
//! to `exec.rs`.
//!
//! ## Grammar
//! ```text
//! pipeline    := command ( "|" command )*
//! command     := word+ redirection*
//! redirection := ("<" | ">") word
//! ```
//!
//! Every command must have at least one word (its program name) before any
//! redirection, and redirections must always be followed by exactly one
//! filename word. Anything else — a leading pipe, two pipes in a row, a
//! dangling redirect at end of input, a bare word appearing *after* a
//! redirection's filename — is a syntax error, reported as `Err`, never a
//! panic.

use crate::lexer::Token; // Import the tokens we just built!

/// A full pipeline: one or more commands connected by `|`.
///
/// `commands.len() == 1` means "just run this one command" (which is also
/// the only shape the executor will treat as eligible to be a builtin).
#[derive(Debug, PartialEq)]
pub struct Pipeline {
    pub commands: Vec<Cmd>,
}

/// A single command within a pipeline, plus any file redirections attached
/// directly to it.
///
/// `derive(Default)` lets us build up a `Cmd` field-by-field while parsing,
/// starting from `Cmd::default()` (empty argv, no redirections).
#[derive(Debug, PartialEq, Default)]
pub struct Cmd {
    /// `argv[0]` is the program name; the rest are its arguments. Never
    /// empty for a `Cmd` that actually makes it into a `Pipeline`.
    pub argv: Vec<String>,
    /// Set by a `< file` token pair; feeds `file`'s contents to stdin.
    pub stdin_from: Option<String>,
    /// Set by a `> file` token pair; truncates `file` and writes stdout
    /// there.
    pub stdout_to: Option<String>,
}

/// Parse a token stream into a [`Pipeline`].
///
/// This function spawns nothing and touches no filesystem state — it only
/// validates shape and records which filenames go with which redirection
/// operator, deferring all actual I/O to the execution layer.
pub fn parse(tokens: Vec<Token>) -> Result<Pipeline, String> {
    let mut commands = Vec::new();
    let mut current_cmd = Cmd::default();
    // Has the *current* command seen at least one word yet? This is what
    // lets us tell `| ls` (pipe before any word: error) apart from
    // `ls |` (word first, then pipe: the start of a valid second stage).
    let mut saw_word = false;
    // True immediately after consuming a redirection's filename, so we can
    // reject a stray word like `cat < in.txt extra` (nothing may follow a
    // redirection target within the same command).
    let mut in_redirection_phase = false;

    // Turn the Vec into an Iterator so we can pull tokens out one by one,
    // and — critically — so a redirection operator can reach forward and
    // consume the *next* token itself (its filename) without the outer
    // loop seeing it separately.
    let mut iter = tokens.into_iter();

    while let Some(token) = iter.next() {
        match token {
            Token::Word(w) => {
                if in_redirection_phase {
                    return Err("minish: syntax error near unexpected token `word`".to_string());
                }
                saw_word = true;
                current_cmd.argv.push(w);
            }

            Token::Pipe => {
                // Grammar check: a pipe needs a command before it
                // (rejects leading `| ls` and doubled `ls | | wc`).
                if !saw_word {
                    return Err("minish: syntax error near unexpected token `|`".to_string());
                }
                // The current command is finished — hand it off and start
                // fresh for the next pipeline stage.
                commands.push(current_cmd);
                current_cmd = Cmd::default();
                saw_word = false;
                in_redirection_phase = false;
            }

            Token::RedirectIn => {
                if !saw_word {
                    return Err("minish: syntax error near unexpected token `<`".to_string());
                }
                if current_cmd.stdin_from.is_some() {
                    return Err("minish: syntax error near unexpected token `<`".to_string());
                }
                in_redirection_phase = true;
                // The very next token MUST be the filename.
                match iter.next() {
                    Some(Token::Word(filename)) => current_cmd.stdin_from = Some(filename),
                    _ => return Err("minish: expected file name after `<`".to_string()),
                }
            }

            Token::RedirectOut => {
                if !saw_word {
                    return Err("minish: syntax error near unexpected token `>`".to_string());
                }
                if current_cmd.stdout_to.is_some() {
                    return Err("minish: syntax error near unexpected token `>`".to_string());
                }
                in_redirection_phase = true;
                match iter.next() {
                    Some(Token::Word(filename)) => current_cmd.stdout_to = Some(filename),
                    _ => return Err("minish: expected file name after `>`".to_string()),
                }
            }
        }
    }

    // --- End of the loop ---

    // Push whatever command we were building, as long as it actually has
    // words in it.
    if saw_word {
        commands.push(current_cmd);
    } else if !commands.is_empty() {
        // We already pushed at least one earlier command via a `|`, but
        // this final one is empty — that means the line ended right after
        // a pipe, e.g. `ls |`.
        return Err("minish: syntax error: unexpected end of file after `|`".to_string());
    }

    Ok(Pipeline { commands })
}

// --- Unit Tests ---
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_simple_pipeline() {
        let tokens = vec![
            Token::Word("ls".to_string()),
            Token::Word("-l".to_string()),
            Token::Pipe,
            Token::Word("wc".to_string()),
            Token::Word("-l".to_string()),
        ];

        let expected = Pipeline {
            commands: vec![
                Cmd {
                    argv: vec!["ls".to_string(), "-l".to_string()],
                    stdin_from: None,
                    stdout_to: None,
                },
                Cmd {
                    argv: vec!["wc".to_string(), "-l".to_string()],
                    stdin_from: None,
                    stdout_to: None,
                },
            ],
        };

        assert_eq!(parse(tokens).unwrap(), expected);
    }

    #[test]
    fn test_parse_redirections() {
        let tokens = vec![
            Token::Word("grep".to_string()),
            Token::Word("foo".to_string()),
            Token::RedirectIn,
            Token::Word("in.txt".to_string()),
            Token::RedirectOut,
            Token::Word("out.txt".to_string()),
        ];

        let expected = Pipeline {
            commands: vec![Cmd {
                argv: vec!["grep".to_string(), "foo".to_string()],
                stdin_from: Some("in.txt".to_string()),
                stdout_to: Some("out.txt".to_string()),
            }],
        };

        assert_eq!(parse(tokens).unwrap(), expected);
    }

    #[test]
    fn test_parse_input_and_output_redirection_in_one_command() {
        let tokens = vec![
            Token::Word("cat".to_string()),
            Token::RedirectIn,
            Token::Word("in.txt".to_string()),
            Token::RedirectOut,
            Token::Word("out.txt".to_string()),
        ];

        let expected = Pipeline {
            commands: vec![Cmd {
                argv: vec!["cat".to_string()],
                stdin_from: Some("in.txt".to_string()),
                stdout_to: Some("out.txt".to_string()),
            }],
        };

        assert_eq!(parse(tokens).unwrap(), expected);
    }

    #[test]
    fn test_parse_syntax_errors() {
        // Test 1: Missing file after <
        let bad_redir = vec![Token::Word("cat".to_string()), Token::RedirectIn];
        assert!(parse(bad_redir).is_err());

        // Test 2: Double pipe `ls | | wc`
        let double_pipe = vec![Token::Word("ls".to_string()), Token::Pipe, Token::Pipe];
        assert!(parse(double_pipe).is_err());

        // Test 3: Redirection before any command word
        let leading_redir = vec![Token::RedirectIn, Token::Word("in.txt".to_string())];
        assert!(parse(leading_redir).is_err());

        // Test 4: Word after a redirection
        let word_after_redir = vec![
            Token::Word("cat".to_string()),
            Token::RedirectIn,
            Token::Word("in.txt".to_string()),
            Token::Word("extra".to_string()),
        ];
        assert!(parse(word_after_redir).is_err());
    }

    #[test]
    fn test_parse_trailing_pipe_is_error() {
        // `ls |` — the pipe promises a second stage that never arrives.
        let tokens = vec![Token::Word("ls".to_string()), Token::Pipe];
        assert!(parse(tokens).is_err());
    }

    #[test]
    fn test_parse_duplicate_redirection_same_direction_is_error() {
        // `cat < a < b` — two input redirections on one command.
        let tokens = vec![
            Token::Word("cat".to_string()),
            Token::RedirectIn,
            Token::Word("a".to_string()),
            Token::RedirectIn,
            Token::Word("b".to_string()),
        ];
        assert!(parse(tokens).is_err());
    }

    #[test]
    fn test_parse_empty_token_stream_is_empty_pipeline() {
        // An empty/whitespace-only line lexes to zero tokens; the parser
        // should treat that as a valid, trivially empty pipeline rather
        // than an error (the executor just no-ops on it).
        let tokens: Vec<Token> = vec![];
        assert_eq!(parse(tokens).unwrap(), Pipeline { commands: vec![] });
    }

    #[test]
    fn test_parse_three_stage_pipeline_with_mixed_redirection() {
        // `sort < in.txt | uniq | wc -l > out.txt`
        let tokens = vec![
            Token::Word("sort".to_string()),
            Token::RedirectIn,
            Token::Word("in.txt".to_string()),
            Token::Pipe,
            Token::Word("uniq".to_string()),
            Token::Pipe,
            Token::Word("wc".to_string()),
            Token::Word("-l".to_string()),
            Token::RedirectOut,
            Token::Word("out.txt".to_string()),
        ];

        let expected = Pipeline {
            commands: vec![
                Cmd {
                    argv: vec!["sort".to_string()],
                    stdin_from: Some("in.txt".to_string()),
                    stdout_to: None,
                },
                Cmd {
                    argv: vec!["uniq".to_string()],
                    stdin_from: None,
                    stdout_to: None,
                },
                Cmd {
                    argv: vec!["wc".to_string(), "-l".to_string()],
                    stdin_from: None,
                    stdout_to: Some("out.txt".to_string()),
                },
            ],
        };

        assert_eq!(parse(tokens).unwrap(), expected);
    }
}