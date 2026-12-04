//! Parsing of the `Exec` key.
//!
//! podium does not spawn processes itself in the happy path: GTK/GIO launches
//! the `GDesktopAppInfo`, which already implements the field code rules. This
//! parser exists for the CLI, for tests, and as a fallback so the core can
//! describe *what* would be executed.

use std::path::Path;

use thiserror::Error;

/// Extra values needed to expand field codes.
#[derive(Debug, Clone, Copy)]
pub struct ExecContext<'a> {
    /// Localized application name, used by `%c`.
    pub name: &'a str,
    /// Icon name, used by `%i`.
    pub icon: Option<&'a str>,
    /// Path of the `.desktop` file, used by `%k`.
    pub desktop_file: Option<&'a Path>,
}

impl<'a> ExecContext<'a> {
    pub fn new(name: &'a str) -> Self {
        Self {
            name,
            icon: None,
            desktop_file: None,
        }
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ExecError {
    #[error("the Exec key is empty")]
    Empty,
}

/// Parse an `Exec` value into an argv style vector.
///
/// Quoting follows the desktop entry specification: double quotes group
/// arguments, and a backslash escapes the next character. Single quotes are
/// not part of the specification but are accepted because writers emit them.
/// Field codes are expanded on a best-effort basis: `%f`, `%F`, `%u` and `%U`
/// are dropped (podium never passes files), `%i`, `%c` and `%k` are expanded.
pub fn parse(exec: &str, context: &ExecContext<'_>) -> Result<Vec<String>, ExecError> {
    let tokens = tokenize(exec);
    if tokens.is_empty() {
        return Err(ExecError::Empty);
    }

    let mut argv = Vec::with_capacity(tokens.len());
    for token in tokens {
        match token.as_str() {
            "%f" | "%F" | "%u" | "%U" => {}
            "%%" => argv.push("%".to_owned()),
            "%i" => {
                if let Some(icon) = context.icon {
                    argv.push("--icon".to_owned());
                    argv.push(icon.to_owned());
                }
            }
            "%c" => argv.push(context.name.to_owned()),
            "%k" => {
                if let Some(path) = context.desktop_file {
                    argv.push(path.to_string_lossy().into_owned());
                }
            }
            _ => {
                // An empty argument (`""`) carries no field codes and must be
                // preserved; expansion only decides whether to drop codes.
                if token.is_empty() {
                    argv.push(token);
                } else if let Some(expanded) = expand_inline(&token, context) {
                    argv.push(expanded);
                }
            }
        }
    }

    Ok(argv)
}

fn tokenize(exec: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut started = false;
    let mut chars = exec.chars().peekable();

    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                started = true;
                while let Some(inner) = chars.next() {
                    match inner {
                        '"' => break,
                        '\\' => match chars.next() {
                            Some(next @ ('"' | '`' | '$' | '\\')) => current.push(next),
                            Some(next) => {
                                current.push('\\');
                                current.push(next);
                            }
                            None => current.push('\\'),
                        },
                        other => current.push(other),
                    }
                }
            }
            '\'' => {
                started = true;
                for inner in chars.by_ref() {
                    if inner == '\'' {
                        break;
                    }
                    current.push(inner);
                }
            }
            '\\' => {
                started = true;
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            ch if ch.is_whitespace() => {
                if started || !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            other => {
                started = true;
                current.push(other);
            }
        }
    }

    if started || !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

/// Expand field codes that are embedded in a larger argument.
///
/// Returns `None` when the whole argument disappears (for example `--file=%f`
/// with no files). `%i` cannot be expanded inline because it produces two
/// arguments; it is dropped with its separator, which matches how file
/// managers treat it in practice.
fn expand_inline(token: &str, context: &ExecContext<'_>) -> Option<String> {
    let mut out = String::with_capacity(token.len());
    let mut chars = token.chars().peekable();
    let mut dropped_separator = false;

    while let Some(ch) = chars.next() {
        if ch != '%' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('%') => out.push('%'),
            Some('f' | 'F' | 'u' | 'U' | 'i') => {
                // Drop the code; if it was the value of an `--opt=` pair, drop
                // the stray `=` as well so the argument stays well formed.
                if out.ends_with('=') {
                    out.pop();
                    dropped_separator = true;
                }
            }
            Some('c') => out.push_str(context.name),
            Some('k') => {
                if let Some(path) = context.desktop_file {
                    out.push_str(&path.to_string_lossy());
                }
            }
            Some(other) => {
                out.push('%');
                out.push(other);
            }
            None => out.push('%'),
        }
    }

    if out.is_empty() || dropped_separator && out.trim().is_empty() {
        None
    } else {
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn ctx() -> ExecContext<'static> {
        ExecContext {
            name: "Files",
            icon: Some("org.gnome.Nautilus"),
            desktop_file: None,
        }
    }

    #[test]
    fn splits_plain_arguments() {
        let argv = parse("nautilus --new-window", &ctx()).unwrap();
        assert_eq!(argv, ["nautilus", "--new-window"]);
    }

    #[test]
    fn handles_quoted_arguments() {
        let argv = parse(r#""/opt/My App/app" --title "Hello World""#, &ctx()).unwrap();
        assert_eq!(argv, ["/opt/My App/app", "--title", "Hello World"]);
    }

    #[test]
    fn handles_quotes_inside_tokens() {
        let argv = parse(r#"foo"bar baz"qux"#, &ctx()).unwrap();
        assert_eq!(argv, ["foobar bazqux"]);
    }

    #[test]
    fn keeps_empty_quoted_argument() {
        let argv = parse(r#"app "" --flag"#, &ctx()).unwrap();
        assert_eq!(argv, ["app", "", "--flag"]);
    }

    #[test]
    fn drops_file_field_codes() {
        let argv = parse("app --open %f %U", &ctx()).unwrap();
        assert_eq!(argv, ["app", "--open"]);
    }

    #[test]
    fn expands_icon_and_name_codes() {
        let argv = parse("app %i %c", &ctx()).unwrap();
        assert_eq!(argv, ["app", "--icon", "org.gnome.Nautilus", "Files"]);
    }

    #[test]
    fn expands_desktop_file_code() {
        let path = PathBuf::from("/usr/share/applications/foo.desktop");
        let context = ExecContext {
            desktop_file: Some(&path),
            ..ctx()
        };
        let argv = parse("app %k", &context).unwrap();
        assert_eq!(argv, ["app", "/usr/share/applications/foo.desktop"]);
    }

    #[test]
    fn handles_percent_escape() {
        let argv = parse("app --format=100%%", &ctx()).unwrap();
        assert_eq!(argv, ["app", "--format=100%"]);
    }

    #[test]
    fn rejects_empty_exec() {
        assert_eq!(parse("   ", &ctx()), Err(ExecError::Empty));
    }

    #[test]
    fn tolerates_unterminated_quote() {
        let argv = parse(r#"app "unterminated"#, &ctx()).unwrap();
        assert_eq!(argv, ["app", "unterminated"]);
    }

    #[test]
    fn handles_backslash_outside_quotes() {
        let argv = parse(r"app a\ b", &ctx()).unwrap();
        assert_eq!(argv, ["app", "a b"]);
    }
}
