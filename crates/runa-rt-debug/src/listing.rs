use crate::protocol::LineTexts;
use runa_bin::RunaBin;

/// A program's source, by line, as a debugger shows it beside where a run is.
pub struct Listing<'a> {
    list_lines: Vec<&'a str>,
}

impl<'a> Listing<'a> {
    /// The source a program carries.
    pub fn new(program: &'a RunaBin) -> Listing<'a> {
        Listing {
            list_lines: program
                .list_sources
                .first()
                .map(|source| source.text.lines().collect())
                .unwrap_or_default(),
        }
    }

    /// A line's text, from 1.
    pub fn line(&self, line: usize) -> Option<&'a str> {
        line.checked_sub(1)
            .and_then(|index| self.list_lines.get(index).copied())
    }

    /// The text of each of some lines, those the source has.
    pub fn lines(&self, list_lines: impl IntoIterator<Item = usize>) -> LineTexts {
        list_lines
            .into_iter()
            .filter_map(|line| self.line(line).map(|text| (line, text.to_string())))
            .collect()
    }
}
