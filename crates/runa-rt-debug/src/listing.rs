use crate::protocol::{FileLineTexts, LineTexts};
use runa_bin::RunaBin;
use runa_rt_core::Machine;

/// A program's files, by line, as a debugger shows them beside where a run is.
pub struct Listing<'a> {
    program: &'a RunaBin,
    list_files: Vec<Vec<&'a str>>,
}

impl<'a> Listing<'a> {
    /// The files a program carries.
    pub fn new(program: &'a RunaBin) -> Listing<'a> {
        Listing {
            program,
            list_files: program
                .list_sources
                .iter()
                .map(|source| source.text.lines().collect())
                .collect(),
        }
    }

    /// A line's text, from 1, in the entry.
    pub fn line(&self, line: usize) -> Option<&'a str> {
        self.line_in(None, line)
    }

    /// A line's text, from 1, in a file as the program's sources name it, the entry for none.
    pub fn line_in(&self, file: Option<&str>, line: usize) -> Option<&'a str> {
        let index = match file {
            None => 0,
            Some(file) => (0..self.list_files.len()).find(|index| {
                Machine::source_name(self.program, *index).as_deref() == Some(file)
            })?,
        };
        line.checked_sub(1)
            .and_then(|line_index| self.list_files.get(index)?.get(line_index).copied())
    }

    /// The text of each of some lines of the entry, those it has.
    pub fn lines(&self, list_lines: impl IntoIterator<Item = usize>) -> LineTexts {
        list_lines
            .into_iter()
            .filter_map(|line| self.line(line).map(|text| (line, text.to_string())))
            .collect()
    }

    /// The text of each of some lines of the entry, of those in a file that is the entry or none.
    pub fn entry_lines<'b>(
        &self,
        list_places: impl IntoIterator<Item = (Option<&'b str>, usize)>,
    ) -> LineTexts {
        let entry = Machine::source_name(self.program, 0);
        self.lines(
            list_places
                .into_iter()
                .filter(|(file, _)| file.is_none() || *file == entry.as_deref())
                .map(|(_, line)| line),
        )
    }

    /// The text of each of some lines, file by file, of the files the program has by name; a line
    /// of no file is the entry's.
    pub fn file_lines<'b>(
        &self,
        list_places: impl IntoIterator<Item = (Option<&'b str>, usize)>,
    ) -> FileLineTexts {
        let entry = Machine::source_name(self.program, 0);
        let mut map_files = FileLineTexts::new();
        for (file, line) in list_places {
            let Some(name) = file.map(str::to_string).or_else(|| entry.clone()) else {
                continue;
            };
            if let Some(text) = self.line_in(Some(&name), line) {
                map_files
                    .entry(name)
                    .or_default()
                    .insert(line, text.to_string());
            }
        }
        map_files
    }
}
