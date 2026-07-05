//! # Lexer — the tokenization layer
//!
//! This module turns one raw line of shell input into a flat sequence of
//! [`Token`]s. It is a **pure function**: it performs no I/O, spawns no
//! processes, and touches no shell state. That purity is deliberate — it
//! means the entire quoting/whitespace rulebook can be unit-tested without
//! ever running a real command, which is where most shell bugs actually
//! live.
//!
//! ## Rules implemented here
//! - Runs of whitespace (space, tab, newline) separate words but are
//!   otherwise discarded (no empty tokens from extra spaces).
//! - `|`, `<`, `>` are operators. Outside of quotes they always end the
//!   current word and become their own token, even with no surrounding
//!   whitespace (e.g. `a>b` tokenizes as `Word("a")`, `RedirectOut`,
//!   `Word("b")`).
//! - `"..."` and `'...'` behave **identically**: both simply group
//!   characters literally, including whitespace and operator characters,
//!   until the matching quote character is seen. Neither style expands
//!   variables (out of scope for this project).
//! - Quoted and unquoted text can be glued together into a single word,
//!   e.g. `a"b c"d` → one word `ab cd`.
//! - An unterminated quote is a lexing error, not a panic.

/// A single lexical unit produced from a shell command line.
///
/// Words never include the quote characters that may have delimited them —
/// quoting only affects *how* characters were grouped, not what ends up in
/// the token stream.
#[derive(Debug, PartialEq, Clone)]
pub enum Token {
    /// A word: a command name, an argument, or a filename. Quote
    /// characters have already been stripped by the time this token
    /// exists.
    Word(String),
    /// The `|` operator, separating two pipeline stages.
    Pipe,
    /// The `<` operator, redirecting a command's stdin from a file.
    RedirectIn,
    /// The `>` operator, redirecting a command's stdout to a file
    /// (truncating it).
    RedirectOut,
}

/// Internal state of the character-by-character scanner.
///
/// The lexer is a tiny state machine with exactly two states: either we are
/// reading plain shell syntax (`Normal`), or we are inside a quoted region
/// and everything is literal text until the matching quote character shows
/// up again (`InQuote`).
#[derive(PartialEq)]
enum State {
    Normal,
    /// Holds the character that opened the quote (`'` or `"`) so we know
    /// exactly which character closes it. This is what lets `"it's"` and
    /// `'she said "hi"'` both work correctly.
    InQuote(char),
}

/// Tokenize a single shell command line.
///
/// Returns `Ok(tokens)` on success, or `Err(message)` if the line contains
/// an unterminated quote. This function never panics on any input — malformed
/// input is always reported as an `Err`, never a crash.
pub fn tokenize(input: &str) -> Result<Vec<Token>, String> {
    let mut tokens = Vec::new();
    let mut current_word = String::new();
    let mut state = State::Normal;
    // Tracks whether `current_word` represents a "real" word (even an
    // empty one, e.g. from `""`) as opposed to just being empty because
    // nothing has been typed yet. Without this flag, `""` would vanish
    // instead of producing an empty-string Word token.
    let mut word_active = false;

    // Helper closure: flush whatever is in `current_word` into the token
    // stream, if there's an active word to flush. `std::mem::take` swaps
    // the buffer out for a fresh empty String, so this is a cheap move,
    // not a copy.
    let push_word = |word: &mut String, active: &mut bool, toks: &mut Vec<Token>| {
        if *active {
            toks.push(Token::Word(std::mem::take(word)));
            *active = false;
        }
    };

    for c in input.chars() {
        match state {
            State::Normal => match c {
                // Whitespace ends the current word but is not itself
                // part of any token — this is what gives us "whitespace
                // collapsing" for free (multiple spaces in a row just
                // each try to flush an already-empty word).
                ' ' | '\t' | '\n' => push_word(&mut current_word, &mut word_active, &mut tokens),

                // Operators always end the current word first (so
                // `echo>file` and `echo > file` tokenize the same way),
                // then get pushed as their own token.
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

                // Entering a quoted region. The quote character itself is
                // consumed here and never appended to the word — only the
                // state machine remembers it (to find the matching close).
                '"' | '\'' => {
                    word_active = true;
                    state = State::InQuote(c);
                }

                // Any other character just accumulates into the word.
                _ => {
                    word_active = true;
                    current_word.push(c)
                }
            },

            // Inside a quoted region: everything is literal until the
            // matching quote character reappears. Pipes, redirects, and
            // whitespace are all just ordinary characters here.
            State::InQuote(closing_quote) => {
                if c == closing_quote {
                    state = State::Normal;
                } else {
                    current_word.push(c);
                }
            }
        }
    }

    // If we fell out of the loop still inside a quote, the user never
    // closed it — that's a syntax error, not something we can recover
    // a sensible token stream from.
    if state != State::Normal {
        return Err("minish: unterminated quote".to_string());
    }

    // The line may have ended mid-word (no trailing whitespace), so flush
    // whatever's left in the buffer one last time.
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

    #[test]
    fn test_operator_glued_to_words_without_whitespace() {
        // Operators must end a word even with zero surrounding whitespace.
        let input = "echo>out.txt";
        let expected = vec![
            Token::Word("echo".to_string()),
            Token::RedirectOut,
            Token::Word("out.txt".to_string()),
        ];
        assert_eq!(tokenize(input).unwrap(), expected);
    }

    #[test]
    fn test_double_pipe_produces_two_tokens_not_error() {
        // Whether `||` is a syntax error is the parser's job, not the
        // lexer's — the lexer just reports what it saw.
        let input = "ls | | wc";
        let expected = vec![
            Token::Word("ls".to_string()),
            Token::Pipe,
            Token::Pipe,
            Token::Word("wc".to_string()),
        ];
        assert_eq!(tokenize(input).unwrap(), expected);
    }
}