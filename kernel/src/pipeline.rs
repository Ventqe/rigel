//! Tiny shell plumbing parser for pipes and redirection (milestone 14).
//!
//! Pure logic, so it can be tested on the host. The shell keeps its old
//! single-command parser in `shell.rs`; this module only handles lines with
//! `|`, `<`, `>` or `>>` (except the old `echo ... >> path` form).

use alloc::string::String;
use alloc::vec::Vec;

/// Largest number of stages in one pipeline.
pub const MAX_PIPELINE_STAGES: usize = 4;

/// Redirection operator kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RedirectKind {
    In,
    Out,
    Append,
}

/// One redirection and its target path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Redirection {
    pub kind: RedirectKind,
    pub path: String,
}

/// One pipeline stage: command words and optional input/output redirections.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stage {
    pub words: Vec<String>,
    pub input: Option<Redirection>,
    pub output: Option<Redirection>,
}

/// A complete pipeline, optionally run in the background with `&`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pipeline {
    pub stages: Vec<Stage>,
    pub background: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    Word(String),
    Pipe,
    In,
    Out,
    Append,
    Amp,
}

fn first_word(line: &str) -> &str {
    let trimmed = line.trim_start_matches(|c: char| c == ' ' || c == '\t');
    match trimmed.find(|c: char| c == ' ' || c == '\t') {
        Some(index) => &trimmed[..index],
        None => trimmed,
    }
}

#[derive(Default)]
struct Scan {
    pipe: bool,
    input: bool,
    output: bool,
    append: bool,
}

/// Scans unquoted characters for redirection and pipe operators.
fn scan_operators(line: &str) -> Result<Scan, &'static str> {
    let bytes = line.as_bytes();
    let mut scan = Scan::default();
    let mut index = 0usize;
    let mut quote: u8 = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if quote != 0 {
            if byte == quote {
                quote = 0;
            }
            index += 1;
            continue;
        }
        match byte {
            b'\'' | b'"' => quote = byte,
            b'|' => {
                if index + 1 < bytes.len() && bytes[index + 1] == b'|' {
                    return Err("unsupported operator '||'");
                }
                scan.pipe = true;
            }
            b'<' => scan.input = true,
            b'>' => {
                if index + 1 < bytes.len() && bytes[index + 1] == b'>' {
                    scan.append = true;
                    index += 1;
                } else {
                    scan.output = true;
                }
            }
            _ => {}
        }
        index += 1;
    }
    Ok(scan)
}

/// True when a line needs the pipeline/redirection parser.
///
/// The old `echo text >> path` form is left to the single-command parser so
/// its existing `Appended N bytes` output stays the same.
pub fn needs_pipeline(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return false;
    }
    let Ok(scan) = scan_operators(trimmed) else {
        return true;
    };
    if !(scan.pipe || scan.input || scan.output || scan.append) {
        return false;
    }
    if first_word(trimmed).eq_ignore_ascii_case("echo")
        && scan.append
        && !scan.pipe
        && !scan.input
        && !scan.output
    {
        return false;
    }
    true
}

fn tokenize(line: &str) -> Result<Vec<Token>, &'static str> {
    let mut tokens: Vec<Token> = Vec::new();
    let mut word = String::new();
    let mut word_started = false;
    let chars: Vec<char> = line.chars().collect();
    let mut index = 0usize;
    while index < chars.len() {
        let c = chars[index];
        match c {
            ' ' | '\t' | '\r' | '\n' => {
                if word_started {
                    tokens.push(Token::Word(core::mem::take(&mut word)));
                    word_started = false;
                }
            }
            '\'' | '"' => {
                let quote = c;
                word_started = true;
                index += 1;
                let mut closed = false;
                while index < chars.len() {
                    if chars[index] == quote {
                        closed = true;
                        break;
                    }
                    word.push(chars[index]);
                    index += 1;
                }
                if !closed {
                    return Err("unclosed quote");
                }
            }
            '|' => {
                if index + 1 < chars.len() && chars[index + 1] == '|' {
                    return Err("unsupported operator '||'");
                }
                if word_started {
                    tokens.push(Token::Word(core::mem::take(&mut word)));
                    word_started = false;
                }
                tokens.push(Token::Pipe);
            }
            '&' => {
                if index + 1 < chars.len() && chars[index + 1] == '&' {
                    return Err("unsupported operator '&&'");
                }
                if word_started {
                    tokens.push(Token::Word(core::mem::take(&mut word)));
                    word_started = false;
                }
                tokens.push(Token::Amp);
            }
            '<' => {
                if word_started {
                    tokens.push(Token::Word(core::mem::take(&mut word)));
                    word_started = false;
                }
                tokens.push(Token::In);
            }
            '>' => {
                if word_started {
                    tokens.push(Token::Word(core::mem::take(&mut word)));
                    word_started = false;
                }
                if index + 1 < chars.len() && chars[index + 1] == '>' {
                    tokens.push(Token::Append);
                    index += 1;
                } else {
                    tokens.push(Token::Out);
                }
            }
            _ => {
                word.push(c);
                word_started = true;
            }
        }
        index += 1;
    }
    if word_started {
        tokens.push(Token::Word(word));
    }
    Ok(tokens)
}

/// Parses a line with pipes, redirection and an optional trailing `&`.
pub fn parse_pipeline(line: &str) -> Result<Pipeline, &'static str> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Err("empty pipeline");
    }
    let tokens = tokenize(trimmed)?;
    let mut stages: Vec<Stage> = Vec::new();
    let mut current = Stage {
        words: Vec::new(),
        input: None,
        output: None,
    };
    let mut background = false;
    let mut index = 0usize;
    while index < tokens.len() {
        match &tokens[index] {
            Token::Word(word) => {
                if background {
                    return Err("'&' must be the last token");
                }
                current.words.push(word.clone());
            }
            Token::Pipe => {
                if background {
                    return Err("'&' must be the last token");
                }
                if current.words.is_empty() {
                    return Err("empty stage");
                }
                if current.words[0].is_empty() {
                    return Err("empty command");
                }
                if stages.len() + 1 >= MAX_PIPELINE_STAGES {
                    return Err("too many pipeline stages");
                }
                stages.push(core::mem::replace(
                    &mut current,
                    Stage {
                        words: Vec::new(),
                        input: None,
                        output: None,
                    },
                ));
            }
            Token::In => {
                if background {
                    return Err("'&' must be the last token");
                }
                if current.input.is_some() {
                    return Err("multiple input redirections");
                }
                index += 1;
                let Some(Token::Word(path)) = tokens.get(index) else {
                    return Err("missing redirection path");
                };
                if path.is_empty() {
                    return Err("missing redirection path");
                }
                current.input = Some(Redirection {
                    kind: RedirectKind::In,
                    path: path.clone(),
                });
            }
            Token::Out | Token::Append => {
                if background {
                    return Err("'&' must be the last token");
                }
                if current.output.is_some() {
                    return Err("multiple output redirections");
                }
                let kind = if matches!(tokens[index], Token::Append) {
                    RedirectKind::Append
                } else {
                    RedirectKind::Out
                };
                index += 1;
                let Some(Token::Word(path)) = tokens.get(index) else {
                    return Err("missing redirection path");
                };
                if path.is_empty() {
                    return Err("missing redirection path");
                }
                current.output = Some(Redirection {
                    kind,
                    path: path.clone(),
                });
            }
            Token::Amp => {
                if background {
                    return Err("unsupported '&'");
                }
                if index + 1 != tokens.len() {
                    return Err("'&' must be the last token");
                }
                background = true;
            }
        }
        index += 1;
    }
    if current.words.is_empty() {
        return Err("empty stage");
    }
    if current.words[0].is_empty() {
        return Err("empty command");
    }
    stages.push(current);
    if stages.len() > MAX_PIPELINE_STAGES {
        return Err("too many pipeline stages");
    }
    Ok(Pipeline {
        stages,
        background,
    })
}

#[cfg(test)]
fn word(text: &str) -> String {
    text.into()
}

#[cfg(test)]
fn stage(words: &[&str]) -> Stage {
    Stage {
        words: words.iter().map(|text| word(text)).collect(),
        input: None,
        output: None,
    }
}

/// Decodes the NUL-separated argv buffer passed to `exec`.
pub fn parse_exec_argv(packed: &[u8], fallback: &str) -> Result<Vec<String>, ()> {
    let mut argv: Vec<String> = Vec::new();
    let mut total = 0usize;
    for part in packed.split(|byte| *byte == 0) {
        if part.is_empty() {
            continue;
        }
        total += part.len() + 1;
        if total > 2048 || argv.len() >= 64 {
            return Err(());
        }
        let Ok(text) = core::str::from_utf8(part) else {
            return Err(());
        };
        argv.push(text.into());
    }
    if argv.is_empty() {
        argv.push(fallback.into());
    }
    Ok(argv)
}

/// Input redirection path of a stage, if any.
pub fn stage_input_path(stage: &Stage) -> Option<&str> {
    stage.input.as_ref().map(|redirection| redirection.path.as_str())
}

/// Output redirection `(path, append)` of a stage, if any.
pub fn stage_output(stage: &Stage) -> Option<(&str, bool)> {
    stage
        .output
        .as_ref()
        .map(|redirection| (redirection.path.as_str(), redirection.kind == RedirectKind::Append))
}



#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn needs_pipeline_detects_operators_and_keeps_old_echo_append() {
        assert!(!needs_pipeline(""));
        assert!(!needs_pipeline("ls /home"));
        assert!(!needs_pipeline("run /bin/hello"));
        assert!(!needs_pipeline("echo hello >> /notes.txt"));
        assert!(!needs_pipeline("echo >> /empty.txt"));
        assert!(!needs_pipeline("echo \"a > b\""));
        assert!(needs_pipeline("ls | wc"));
        assert!(needs_pipeline("ls|wc"));
        assert!(needs_pipeline("cat < /file"));
        assert!(needs_pipeline("echo hello > /home/alice/f"));
        assert!(needs_pipeline("run /bin/cat < /in > /out"));
        assert!(!needs_pipeline("echo hello >> /home/alice/f"));
        assert!(!needs_pipeline("run /bin/spin &"));
    }

    #[test]
    fn parses_simple_pipes() {
        let pipeline = parse_pipeline("ls | wc").unwrap();
        assert!(!pipeline.background);
        assert_eq!(pipeline.stages.len(), 2);
        assert_eq!(pipeline.stages[0], stage(&["ls"]));
        assert_eq!(pipeline.stages[1], stage(&["wc"]));

        let three = parse_pipeline("cat /a | wc | cat").unwrap();
        assert_eq!(three.stages.len(), 3);
        assert_eq!(three.stages[0], stage(&["cat", "/a"]));
        assert_eq!(three.stages[1], stage(&["wc"]));
        assert_eq!(three.stages[2], stage(&["cat"]));
    }

    #[test]
    fn parses_redirection_on_both_sides() {
        let pipeline = parse_pipeline("run /bin/cat < /in > /out").unwrap();
        assert_eq!(pipeline.stages.len(), 1);
        let only = &pipeline.stages[0];
        assert_eq!(only.words, alloc::vec![word("run"), word("/bin/cat")]);
        assert_eq!(stage_input_path(only), Some("/in"));
        assert_eq!(stage_output(only), Some(("/out", false)));
        assert_eq!(
            only.input,
            Some(Redirection {
                kind: RedirectKind::In,
                path: word("/in")
            })
        );
        assert_eq!(
            only.output,
            Some(Redirection {
                kind: RedirectKind::Out,
                path: word("/out")
            })
        );

        let append = parse_pipeline("run /bin/echo hi >> /log.txt").unwrap();
        assert_eq!(stage_output(&append.stages[0]), Some(("/log.txt", true)));
    }

    #[test]
    fn parses_operators_without_spaces() {
        let pipeline = parse_pipeline("ls|wc").unwrap();
        assert_eq!(pipeline.stages.len(), 2);
        let redir = parse_pipeline("cat</in>/out").unwrap();
        assert_eq!(stage_input_path(&redir.stages[0]), Some("/in"));
        assert_eq!(stage_output(&redir.stages[0]), Some(("/out", false)));
        let append = parse_pipeline("echo hi>>/log").unwrap();
        assert_eq!(stage_output(&append.stages[0]), Some(("/log", true)));
    }

    #[test]
    fn parses_background_marker() {
        let pipeline = parse_pipeline("run /bin/spin &").unwrap();
        assert!(pipeline.background);
        assert_eq!(pipeline.stages.len(), 1);
        assert_eq!(pipeline.stages[0], stage(&["run", "/bin/spin"]));

        let chained = parse_pipeline("a | b &").unwrap();
        assert!(chained.background);
        assert_eq!(chained.stages.len(), 2);
    }

    #[test]
    fn parses_quoted_words() {
        let pipeline = parse_pipeline("echo \"hello world\" 'two words'").unwrap();
        assert_eq!(
            pipeline.stages[0].words,
            alloc::vec![word("echo"), word("hello world"), word("two words")]
        );
        assert_eq!(
            parse_pipeline("echo ''").unwrap().stages[0].words,
            alloc::vec![word("echo"), word("")]
        );
        assert_eq!(parse_pipeline("'' | wc"), Err("empty command"));
        assert_eq!(parse_pipeline("echo \"open"), Err("unclosed quote"));
    }

    #[test]
    fn rejects_bad_pipelines() {
        assert_eq!(parse_pipeline("a |"), Err("empty stage"));
        assert_eq!(parse_pipeline("| a"), Err("empty stage"));
        assert_eq!(parse_pipeline("a | | b"), Err("empty stage"));
        assert_eq!(parse_pipeline("a | b | c | d | e"), Err("too many pipeline stages"));
        assert_eq!(parse_pipeline("cat < /a < /b"), Err("multiple input redirections"));
        assert_eq!(parse_pipeline("echo hi > /a > /b"), Err("multiple output redirections"));
        assert_eq!(parse_pipeline("cat <"), Err("missing redirection path"));
        assert_eq!(parse_pipeline("echo hi >"), Err("missing redirection path"));
        assert_eq!(parse_pipeline("echo hi > | wc"), Err("missing redirection path"));
        assert_eq!(parse_pipeline("a || b"), Err("unsupported operator '||'"));
        assert_eq!(parse_pipeline("a && b"), Err("unsupported operator '&&'"));
        assert_eq!(parse_pipeline("&"), Err("empty stage"));
        assert_eq!(parse_pipeline("a & b"), Err("'&' must be the last token"));
        assert_eq!(parse_pipeline("   "), Err("empty pipeline"));
    }

    #[test]
    fn exec_argv_decodes_nul_separated_strings_and_fallback() {
        assert_eq!(
            parse_exec_argv(b"/bin/cat\0/home/alice/f\0\0", "/bin/cat").unwrap(),
            alloc::vec![word("/bin/cat"), word("/home/alice/f")]
        );
        assert_eq!(
            parse_exec_argv(b"", "/bin/hello").unwrap(),
            alloc::vec![word("/bin/hello")]
        );
        assert!(parse_exec_argv(&[0xff, 0x00], "/x").is_err());
        let many = alloc::vec![b'a'; 3000];
        assert!(parse_exec_argv(&many, "/x").is_err());
    }

    #[test]
    fn parses_single_stage_input_redirection() {
        let pipeline = parse_pipeline("cat < /f").unwrap();
        assert_eq!(pipeline.stages.len(), 1);
        assert_eq!(pipeline.stages[0], Stage {
            words: alloc::vec![word("cat")],
            input: Some(Redirection {
                kind: RedirectKind::In,
                path: word("/f")
            }),
            output: None,
        });
    }
}
