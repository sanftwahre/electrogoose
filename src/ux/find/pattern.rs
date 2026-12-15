use regex::{Regex, RegexBuilder};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Default, Clone, Copy, PartialEq)]
pub(super) enum Kind {
    #[default]
    All,
    Files,
    Folders,
}

#[derive(Default, Clone, Copy)]
pub(super) struct Options {
    pub case: bool,
    pub regex: bool,
    pub word: bool,
    pub kind: Kind,
}

#[derive(Clone)]
pub(super) struct Pattern {
    regex: Regex,
    kind: Kind,
}

pub(super) struct Hit {
    pub index: usize,
    pub ranges: Vec<Range<usize>>,
}

impl Pattern {
    pub fn compile(query: &str, options: Options) -> Result<Self, String> {
        let mut source = if options.regex {
            query.to_owned()
        } else {
            regex::escape(query)
        };
        if options.word {
            source = format!(r"\b(?:{source})\b");
        }
        let regex = RegexBuilder::new(&source)
            .case_insensitive(!options.case)
            .size_limit(2 << 20)
            .build()
            .map_err(|error| match error {
                regex::Error::Syntax(message) => message
                    .lines()
                    .last()
                    .unwrap_or("Invalid pattern")
                    .trim_start_matches("error: ")
                    .to_owned(),
                _ => "Pattern too large. Try a shorter expression.".into(),
            })?;
        Ok(Self {
            regex,
            kind: options.kind,
        })
    }

    pub fn hit(&self, index: usize, name: &str, directory: bool) -> Option<Hit> {
        self.ranges(name, directory)
            .map(|ranges| Hit { index, ranges })
    }

    pub fn ranges(&self, name: &str, directory: bool) -> Option<Vec<Range<usize>>> {
        if matches!(
            (self.kind, directory),
            (Kind::Files, true) | (Kind::Folders, false)
        ) {
            return None;
        }
        let mut matches = self.regex.find_iter(name).peekable();
        matches.peek()?;
        // Paint whole graphemes, even for a combining mark or a partial emoji.
        // Zero-width expressions can select a name without painting a character.
        let mut ranges: Vec<Range<usize>> = Vec::new();
        for (start, part) in name.grapheme_indices(true) {
            let end = start + part.len();
            while matches
                .peek()
                .is_some_and(|m| m.end() <= start || m.is_empty())
            {
                matches.next();
            }
            let Some(m) = matches.peek() else { break };
            if m.start() < end {
                if let Some(last) = ranges.last_mut().filter(|r| r.end == start) {
                    last.end = end;
                } else {
                    ranges.push(start..end);
                }
            }
        }
        Some(ranges)
    }
}

/// Lex the expression as it is typed, including unfinished escapes and classes.
/// The regex engine remains the authority on validity and match offsets.
pub(crate) fn regex_runs(
    text: &str,
    base: gpui::TextRun,
    theme: crate::Theme,
) -> Vec<gpui::TextRun> {
    let mut escaped = false;
    let mut class = false;
    let mut runs: Vec<gpui::TextRun> = Vec::new();
    for c in text.chars() {
        let color = if escaped {
            escaped = false;
            theme.accent
        } else if c == '\\' {
            escaped = true;
            theme.accent
        } else if c == '[' || (class && c == ']') {
            class = c == '[';
            theme.accent
        } else if class {
            theme.muted
        } else if ".^$*+?{}()|".contains(c) {
            theme.accent
        } else {
            theme.text
        };
        if let Some(run) = runs.last_mut().filter(|r| r.color == color) {
            run.len += c.len_utf8();
        } else {
            runs.push(gpui::TextRun {
                len: c.len_utf8(),
                color,
                ..base.clone()
            });
        }
    }
    runs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_case_kind_and_word_options_combine() {
        let pattern = Pattern::compile("a.b", Options::default()).unwrap();
        assert_eq!(
            pattern.hit(1, "A.b-a.B", true).unwrap().ranges,
            [0..3, 4..7]
        );
        assert!(pattern.hit(1, "axb", false).is_none());
        let options = Options {
            kind: Kind::Folders,
            word: true,
            case: true,
            regex: false,
        };
        let pattern = Pattern::compile("cat", options).unwrap();
        assert!(pattern.hit(0, "cat", false).is_none());
        assert!(pattern.hit(0, "Cat", true).is_none());
        assert!(pattern.hit(0, "catalog", true).is_none());
        assert!(pattern.hit(0, "my-cat", true).is_some());
    }

    #[test]
    fn regex_handles_errors_anchors_and_full_graphemes() {
        let options = Options {
            regex: true,
            kind: Kind::Files,
            ..Options::default()
        };
        assert!(
            Pattern::compile("[", options)
                .err()
                .unwrap()
                .contains("unclosed")
        );
        let pattern = Pattern::compile(r"^e|\d+|\.txt$", options).unwrap();
        let name = "e\u{301}-17-8.TXT";
        let hits = pattern.hit(1, name, false).unwrap().ranges;
        let parts: Vec<_> = hits.into_iter().map(|range| &name[range]).collect();
        assert_eq!(parts, ["e\u{301}", "17", "8.TXT"]);
        assert!(pattern.hit(1, name, true).is_none());
        assert!(
            Pattern::compile("^", options)
                .unwrap()
                .hit(0, "a", false)
                .unwrap()
                .ranges
                .is_empty()
        );
    }
}
