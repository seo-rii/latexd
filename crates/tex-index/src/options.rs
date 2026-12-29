//! The command line, which documents and packages know as a text with options.

pub const USAGE: &str =
    "Usage: makeindex [-ilqrcgLT] [-s sty] [-o ind] [-t log] [-p num] [idx0 idx1 ...]";

/// The number of the first page of the index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartPage {
    /// The page after the last one of the document, which is in its transcript.
    Any,
    Odd,
    Even,
    /// A number, copied as it is.
    Text(String),
}

/// What the options of the program say about the contents of the index.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    /// `-c`: several blanks are one, and those at the ends do not count.
    pub compress: bool,
    /// `-g`: German order.
    pub german: bool,
    /// `-l`: letter order. Blanks do not count.
    pub letters: bool,
    /// `-r`: only explicit ranges of pages.
    pub no_ranges: bool,
    /// `-L` and `-T`: the order of a locale. Here it is always the order of the bytes.
    pub locale: bool,
    /// `-T`: upper and lower case initials start separate groups.
    pub case_sensitive_groups: bool,
    /// `-p`
    pub start_page: Option<StartPage>,
    /// `-s`
    pub style: Option<String>,
}

/// A whole command line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Command {
    pub options: Options,
    /// `-o`
    pub output: Option<String>,
    /// `-t`
    pub transcript: Option<String>,
    /// `-i`: the entries come from the standard input too.
    pub stdin: bool,
    /// `-q`
    pub quiet: bool,
    pub inputs: Vec<String>,
}

impl Command {
    /// Reads the arguments after the name of the program.
    pub fn parse<'a>(arguments: impl IntoIterator<Item = &'a str>) -> Result<Self, String> {
        let mut command = Self::default();
        let mut arguments = arguments.into_iter();
        while let Some(argument) = arguments.next() {
            let Some(letters) = argument.strip_prefix('-') else {
                command.inputs.push(argument.to_owned());
                continue;
            };
            if letters.is_empty() {
                // The rest is not looked at.
                break;
            }
            for letter in letters.chars() {
                let options = &mut command.options;
                match letter {
                    'c' => options.compress = true,
                    'g' => options.german = true,
                    'i' => command.stdin = true,
                    'l' => options.letters = true,
                    'q' => command.quiet = true,
                    'r' => options.no_ranges = true,
                    'L' | 'T' => {
                        options.locale = true;
                        options.case_sensitive_groups |= letter == 'T';
                    }
                    's' | 'o' | 't' | 'p' => {
                        let what = match letter {
                            's' => "-s <stylefile>",
                            'o' => "-o <ind>",
                            't' => "-t <logfile>",
                            _ => "-p <num>",
                        };
                        let value = arguments.next().ok_or(format!("Expected {what}"))?;
                        let value = value.to_owned();
                        match letter {
                            's' => options.style = Some(value),
                            'o' => command.output = Some(value),
                            't' => command.transcript = Some(value),
                            _ => {
                                options.start_page = Some(match value.as_str() {
                                    "any" => StartPage::Any,
                                    "odd" => StartPage::Odd,
                                    "even" => StartPage::Even,
                                    _ => StartPage::Text(value),
                                });
                            }
                        }
                        break;
                    }
                    _ => return Err(format!("Unknown option -{letter}.")),
                }
            }
        }
        Ok(command)
    }
}
