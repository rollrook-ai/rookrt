/// The globs `on edit` and `on command` match: in a path, `*` within a directory, `**` across
/// directories and `?` one character but `/`; in a command, `*` anything and `?` one character.
pub struct Glob;

impl Glob {
    /// Whether a path or a command matches a glob, as a whole.
    ///
    /// # Arguments
    ///
    /// * `pattern` - the glob
    /// * `subject` - the path, relative to the project, or the command
    /// * `is_path` - whether the subject is a path
    pub fn matches(pattern: &str, subject: &str, is_path: bool) -> bool {
        let list_pattern: Vec<char> = pattern.chars().collect();
        let list_subject: Vec<char> = subject.chars().collect();
        let width = list_subject.len() + 1;
        let mut list_matched = vec![false; (list_pattern.len() + 1) * width];
        let cell =
            |pattern_index: usize, subject_index: usize| pattern_index * width + subject_index;
        list_matched[cell(list_pattern.len(), list_subject.len())] = true;
        for pattern_index in (0..list_pattern.len()).rev() {
            let is_double = list_pattern[pattern_index] == '*'
                && list_pattern.get(pattern_index + 1) == Some(&'*');
            for subject_index in (0..=list_subject.len()).rev() {
                let current = list_subject.get(subject_index).copied();
                let is_matched = match list_pattern[pattern_index] {
                    '*' if is_double => {
                        list_matched[cell(pattern_index + 2, subject_index)]
                            || (current.is_some()
                                && list_matched[cell(pattern_index, subject_index + 1)])
                    }
                    '*' if pattern_index > 0 && list_pattern[pattern_index - 1] == '*' => {
                        list_matched[cell(pattern_index + 1, subject_index)]
                    }
                    '*' => {
                        list_matched[cell(pattern_index + 1, subject_index)]
                            || (current.is_some_and(|character| !is_path || character != '/')
                                && list_matched[cell(pattern_index, subject_index + 1)])
                    }
                    '?' => {
                        current.is_some_and(|character| !is_path || character != '/')
                            && list_matched[cell(pattern_index + 1, subject_index + 1)]
                    }
                    literal => {
                        current == Some(literal)
                            && list_matched[cell(pattern_index + 1, subject_index + 1)]
                    }
                };
                list_matched[cell(pattern_index, subject_index)] = is_matched;
            }
        }
        list_matched[cell(0, 0)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs_match_within_and_across_directories() {
        assert!(Glob::matches("src/**", "src/a/b.py", true));
        assert!(Glob::matches("src/*.py", "src/a.py", true));
        assert!(!Glob::matches("src/*.py", "src/a/b.py", true));
        assert!(Glob::matches("python3 *", "python3 scripts/x.py", false));
        assert!(Glob::matches("**/*.md", "docs/a/b.md", true));
        assert!(Glob::matches("a?c", "abc", true));
        assert!(!Glob::matches("a?c", "a/c", true));
        assert!(Glob::matches("CHANGELOG.md", "CHANGELOG.md", true));
        assert!(!Glob::matches("CHANGELOG.md", "docs/CHANGELOG.md", true));
        assert!(Glob::matches("*", "", false));
        assert!(Glob::matches("make *test*", "make unit-test -j4", false));
    }
}
