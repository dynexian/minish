// Pure tokenizer: turns one shell line into tokens without any I/O.
#[derive(Debug, PartialEq, Clone)]
pub enum Token {
    Word(String),
    Pipe,        // |
    RedirectIn,  // <
    RedirectOut, // >
}

// Our private internal states for the machine
#[derive(PartialEq)]
enum State {
    Normal,
    InQuote(char), // Holds the character that started the quote (' or ")
}

pub fn tokenize(input: &str) -> Result<Vec<Token>, String> {
    let mut tokens = Vec::new();
    let mut current_word = String::new();
    let mut state = State::Normal;
    let mut word_active = false;

    // Helper closure to push a finished word into the token list and clear the buffer.
    // We use std::mem::take to swap the filled string out with an empty one safely.
    let push_word = |word: &mut String, active: &mut bool, toks: &mut Vec<Token>| {
        if *active {
            toks.push(Token::Word(std::mem::take(word)));
            *active = false;
        }
    };

    for c in input.chars() {
        match state {
            State::Normal => match c {
                // Whitespace: end the current word, but don't add the space itself
                ' ' | '\t' | '\n' => push_word(&mut current_word, &mut word_active, &mut tokens),
                
                // Operators: end the current word, then add the operator token
                '|' => {
                    push_word(&mut current_word, &mut word_active, &mut tokens);
                    tokens.push(Token::Pipe);
                }
                '<' => {
                    push_word(&mut current_word, &mut word_active, &mut tokens);
                    tokens.push(Token::RedirectIn);
                }
                '>' => {
                    push_word(&mut current_word, &mut word_active, &mut tokens);
                    tokens.push(Token::RedirectOut);
                }
                
                // Quotes: do NOT add them to the word. Just shift the machine state.
                '"' | '\'' => {
                    word_active = true;
                    state = State::InQuote(c);
                }
                
                // Any other character: just build the current word
                _ => {
                    word_active = true;
                    current_word.push(c)
                }
            },
            
            // If we are trapped inside quotes...
            State::InQuote(closing_quote) => {
                if c == closing_quote {
                    // We found the exit! Shift state back to Normal.
                    state = State::Normal;
                } else {
                    // Everything else is just literal text, even pipes and spaces.
                    current_word.push(c);
                }
            }
        }
    }

    // --- End of the loop ---

    // 1. Check if the user forgot to close a quote
    if state != State::Normal {
        return Err("minish: unterminated quote".to_string());
    }

    // 2. If the string ended, there might be one final word sitting in the buffer
    push_word(&mut current_word, &mut word_active, &mut tokens);

    Ok(tokens)
}

#[cfg(test)]
mod tests {
    use super::*; // Import everything from the lexer file

    #[test]
    fn test_simple_command() {
        let input = "ls -l";
        let expected = vec![
            Token::Word("ls".to_string()),
            Token::Word("-l".to_string()),
        ];
        assert_eq!(tokenize(input).unwrap(), expected);
    }

    #[test]
    fn test_whitespace_collapses_between_words() {
        let input = "echo   one\t\t two\nthree";
        let expected = vec![
            Token::Word("echo".to_string()),
            Token::Word("one".to_string()),
            Token::Word("two".to_string()),
            Token::Word("three".to_string()),
        ];
        assert_eq!(tokenize(input).unwrap(), expected);
    }

    #[test]
    fn test_pipes_and_redirects() {
        let input = "cat < in.txt | grep foo > out.txt";
        let expected = vec![
            Token::Word("cat".to_string()),
            Token::RedirectIn,
            Token::Word("in.txt".to_string()),
            Token::Pipe,
            Token::Word("grep".to_string()),
            Token::Word("foo".to_string()),
            Token::RedirectOut,
            Token::Word("out.txt".to_string()),
        ];
        assert_eq!(tokenize(input).unwrap(), expected);
    }

    #[test]
    fn test_quotes() {
        let input = "echo \"hello | world\" 'single > quote'";
        let expected = vec![
            Token::Word("echo".to_string()),
            Token::Word("hello | world".to_string()),
            Token::Word("single > quote".to_string()),
        ];
        assert_eq!(tokenize(input).unwrap(), expected);
    }

    #[test]
    fn test_unterminated_quote() {
        let input = "echo \"forgot to close";
        // We expect an Error, so we check if is_err() is true
        assert!(tokenize(input).is_err());
    }

        #[test]
        fn test_empty_quotes() {
            let input = "echo \"\" ''";
            let expected = vec![
                Token::Word("echo".to_string()),
                Token::Word("".to_string()),
                Token::Word("".to_string()),
            ];
            assert_eq!(tokenize(input).unwrap(), expected);
        }

        #[test]
        fn test_operators_inside_quotes_are_literal() {
            let input = "echo \"a | b < c > d\"";
            let expected = vec![
                Token::Word("echo".to_string()),
                Token::Word("a | b < c > d".to_string()),
            ];
            assert_eq!(tokenize(input).unwrap(), expected);
        }

        #[test]
        fn test_quoted_and_unquoted_text_merge_into_one_word() {
            let input = "echo a\"b c\"d";
            let expected = vec![
                Token::Word("echo".to_string()),
                Token::Word("ab cd".to_string()),
            ];
            assert_eq!(tokenize(input).unwrap(), expected);
        }
}