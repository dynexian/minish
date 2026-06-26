// Pure syntax layer: validates shell grammar and preserves redirections.
use crate::lexer::Token; // Import the tokens we just built!

#[derive(Debug, PartialEq)]
pub struct Pipeline {
    pub commands: Vec<Cmd>,
}

// derive(Default) lets us create an empty command easily using Cmd::default()
#[derive(Debug, PartialEq, Default)]
pub struct Cmd {
    pub argv: Vec<String>,
    pub stdin_from: Option<String>,
    pub stdout_to: Option<String>,
}

pub fn parse(tokens: Vec<Token>) -> Result<Pipeline, String> {
    let mut commands = Vec::new();
    let mut current_cmd = Cmd::default();
    let mut saw_word = false;
    let mut in_redirection_phase = false;
    
    // We turn the Vec into an Iterator so we can cleanly pull tokens out one by one
    let mut iter = tokens.into_iter();

    // while let grabs the next token until the iterator is empty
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
                // Grammar Check: Did they type a pipe without a command before it? (e.g., `| ls` or `ls | | wc`)
                if !saw_word {
                    return Err("minish: syntax error near unexpected token `|`".to_string());
                }
                // The current command is finished. Push it to the pipeline and start a fresh one.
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
                // Grammar Check: The very next token MUST be a Word (the file name)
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
                // Same check for output redirection
                match iter.next() {
                    Some(Token::Word(filename)) => current_cmd.stdout_to = Some(filename),
                    _ => return Err("minish: expected file name after `>`".to_string()),
                }
            }
        }
    }

    // --- End of the loop ---

    // Push the final command into the pipeline, as long as it has actual words in it
    if saw_word {
        commands.push(current_cmd);
    } else if !commands.is_empty() {
        // Grammar Check: If the argv is empty but we already have commands, 
        // it means they left a dangling pipe at the end: `ls |`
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
            commands: vec![
                Cmd {
                    argv: vec!["grep".to_string(), "foo".to_string()],
                    stdin_from: Some("in.txt".to_string()),
                    stdout_to: Some("out.txt".to_string()),
                },
            ],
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
}