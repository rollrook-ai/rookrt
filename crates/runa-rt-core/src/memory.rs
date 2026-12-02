use crate::agent::AgentHarness;
use crate::transcript::Transcript;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// An instruction or memory file the agent's harness loads for its project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryFile {
    /// Where it comes from: `user`, `project`, `local`, `rules` or `auto`.
    pub scope: String,
    /// The file.
    pub path: String,
    /// What it says, cut to [`AgentMemory::MEMORY_TEXT_MAX`] characters.
    pub text: String,
    /// How long it is, in bytes.
    pub bytes: u64,
    /// Whether the text was cut.
    pub is_truncated: bool,
    /// Whether it was changed after the point, so the agent may have read it otherwise then.
    pub changed_after: bool,
}

/// A skill installed for the agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillInfo {
    /// Its name: its front matter's, else its directory's.
    pub name: String,
    /// Its `SKILL.md`.
    pub path: String,
    /// Its front matter's description, cut to [`AgentMemory::MEMORY_DESCRIPTION_MAX`] characters.
    pub description: String,
}

/// Where an agent's harness finds its memory and skills: the harness, the directory the agent
/// works in and the harness's config folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentMemory {
    /// The harness.
    pub harness: AgentHarness,
    /// The directory the agent works in.
    pub cwd: PathBuf,
    /// The harness's config folder: `CLAUDE_CONFIG_DIR` or `~/.claude`, `CODEX_HOME` or
    /// `~/.codex`.
    pub config_dir: PathBuf,
}

impl AgentMemory {
    /// How many characters of a memory file are kept.
    pub const MEMORY_TEXT_MAX: usize = 16_000;
    /// How many characters of a skill's description are kept.
    pub const MEMORY_DESCRIPTION_MAX: usize = 300;
    /// Claude Code's instruction file.
    pub const MEMORY_CLAUDE_FILE: &'static str = "CLAUDE.md";
    /// Claude Code's own, uncommitted instruction file.
    pub const MEMORY_CLAUDE_LOCAL_FILE: &'static str = "CLAUDE.local.md";
    /// Claude Code's auto memory index, read before the other memory files.
    pub const MEMORY_INDEX_FILE: &'static str = "MEMORY.md";
    /// Codex's instruction file.
    pub const MEMORY_AGENTS_FILE: &'static str = "AGENTS.md";
    /// Codex's instruction file that stands in for `AGENTS.md` in its directory.
    pub const MEMORY_AGENTS_OVERRIDE_FILE: &'static str = "AGENTS.override.md";
    /// The folder of the agent skills standard, which Codex reads skills from.
    pub const MEMORY_SHARED_SKILLS_DIR: &'static str = ".agents";
    /// A skill's file, in its directory.
    pub const MEMORY_SKILL_FILE: &'static str = "SKILL.md";

    /// The memory files, in the order the harness loads them, read with what they say now.
    ///
    /// # Arguments
    ///
    /// * `changed_after_ms` - a point's time: a file changed after it is marked; `None` marks none
    pub fn files(&self, changed_after_ms: Option<u64>) -> Vec<MemoryFile> {
        let list_paths: Vec<(&str, PathBuf)> = match self.harness {
            AgentHarness::Claude => self.claude_paths(),
            AgentHarness::Codex => self.codex_paths(),
        };
        list_paths
            .into_iter()
            .filter_map(|(scope, path)| AgentMemory::read_file(scope, &path, changed_after_ms))
            .collect()
    }

    /// The skills installed for the project and for the user, by name within each: Claude Code's in
    /// the working directory's `.claude/skills`, Codex's in the `.agents/skills` of each directory from
    /// the git root down to the working directory, where rook installs a cookbook's skills for it.
    pub fn skills(&self) -> Vec<SkillInfo> {
        let mut list_dirs = match self.harness {
            AgentHarness::Claude => vec![self.cwd.join(".claude").join("skills")],
            AgentHarness::Codex => {
                AgentMemory::dirs_down_to(&self.cwd, Some(&self.git_root_or_cwd()))
                    .into_iter()
                    .map(|dir| {
                        dir.join(AgentMemory::MEMORY_SHARED_SKILLS_DIR)
                            .join("skills")
                    })
                    .collect()
            }
        };
        list_dirs.push(self.config_dir.join("skills"));
        list_dirs
            .iter()
            .flat_map(|dir| AgentMemory::skills_in(dir))
            .collect()
    }

    /// The git root above the working directory, or the working directory outside a repository.
    fn git_root_or_cwd(&self) -> PathBuf {
        self.cwd
            .ancestors()
            .find(|dir| dir.join(".git").exists())
            .map_or_else(|| self.cwd.clone(), Path::to_path_buf)
    }

    /// The name Claude Code keeps a project's files under in its config folder: the directory's
    /// path with every character but a letter or a digit made `-`.
    pub fn project_key(cwd: &Path) -> String {
        cwd.to_string_lossy()
            .chars()
            .map(|character| {
                if character.is_ascii_alphanumeric() {
                    character
                } else {
                    '-'
                }
            })
            .collect()
    }

    fn claude_paths(&self) -> Vec<(&'static str, PathBuf)> {
        let mut list_paths = vec![(
            "user",
            self.config_dir.join(AgentMemory::MEMORY_CLAUDE_FILE),
        )];
        let list_dirs = AgentMemory::dirs_down_to(&self.cwd, None);
        for dir in &list_dirs {
            list_paths.push(("project", dir.join(AgentMemory::MEMORY_CLAUDE_FILE)));
            list_paths.push((
                "project",
                dir.join(".claude").join(AgentMemory::MEMORY_CLAUDE_FILE),
            ));
        }
        for dir in &list_dirs {
            list_paths.push(("local", dir.join(AgentMemory::MEMORY_CLAUDE_LOCAL_FILE)));
        }
        for path in AgentMemory::markdown_in(&self.cwd.join(".claude").join("rules")) {
            list_paths.push(("rules", path));
        }
        let auto_dir = self
            .config_dir
            .join("projects")
            .join(AgentMemory::project_key(&self.cwd))
            .join("memory");
        let mut list_auto = AgentMemory::markdown_in(&auto_dir);
        list_auto.sort_by_key(|path| {
            path.file_name()
                .is_none_or(|name| name != AgentMemory::MEMORY_INDEX_FILE)
        });
        list_paths.extend(list_auto.into_iter().map(|path| ("auto", path)));
        list_paths
    }

    fn codex_paths(&self) -> Vec<(&'static str, PathBuf)> {
        let pick = |dir: &Path| -> PathBuf {
            let override_path = dir.join(AgentMemory::MEMORY_AGENTS_OVERRIDE_FILE);
            if override_path.is_file() {
                override_path
            } else {
                dir.join(AgentMemory::MEMORY_AGENTS_FILE)
            }
        };
        let mut list_paths = vec![("user", pick(&self.config_dir))];
        let top = self.git_root_or_cwd();
        for dir in AgentMemory::dirs_down_to(&self.cwd, Some(&top)) {
            list_paths.push(("project", pick(&dir)));
        }
        list_paths
    }

    /// The directories from `top` (else the filesystem's root) down to `cwd`, `cwd` last.
    fn dirs_down_to(cwd: &Path, top: Option<&Path>) -> Vec<PathBuf> {
        let mut list_dirs: Vec<PathBuf> = Vec::new();
        for dir in cwd.ancestors() {
            list_dirs.push(dir.to_path_buf());
            if top.is_some_and(|top| top == dir) {
                break;
            }
        }
        list_dirs.reverse();
        list_dirs
    }

    /// The `.md` files of a directory, by name.
    fn markdown_in(dir: &Path) -> Vec<PathBuf> {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut list_paths: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.is_file() && path.extension().is_some_and(|ext| ext == "md"))
            .collect();
        list_paths.sort();
        list_paths
    }

    fn read_file(scope: &str, path: &Path, changed_after_ms: Option<u64>) -> Option<MemoryFile> {
        let metadata = std::fs::metadata(path).ok().filter(|meta| meta.is_file())?;
        let whole = std::fs::read(path).ok()?;
        let (text, is_truncated) = Transcript::cut(
            &String::from_utf8_lossy(&whole),
            AgentMemory::MEMORY_TEXT_MAX,
        );
        let modified_ms = metadata
            .modified()
            .ok()
            .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
            .and_then(|elapsed| u64::try_from(elapsed.as_millis()).ok());
        Some(MemoryFile {
            scope: scope.to_string(),
            path: path.to_string_lossy().into_owned(),
            text,
            bytes: metadata.len(),
            is_truncated,
            changed_after: changed_after_ms
                .zip(modified_ms)
                .is_some_and(|(point, modified)| modified > point),
        })
    }

    fn skills_in(dir: &Path) -> Vec<SkillInfo> {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut list_dirs: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.join(AgentMemory::MEMORY_SKILL_FILE).is_file())
            .collect();
        list_dirs.sort();
        list_dirs
            .iter()
            .map(|skill_dir| {
                let path = skill_dir.join(AgentMemory::MEMORY_SKILL_FILE);
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                let dir_name = skill_dir
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let name = AgentMemory::front_matter(&text, "name").unwrap_or(dir_name);
                let description =
                    AgentMemory::front_matter(&text, "description").unwrap_or_default();
                SkillInfo {
                    name,
                    path: path.to_string_lossy().into_owned(),
                    description: Transcript::cut(&description, AgentMemory::MEMORY_DESCRIPTION_MAX)
                        .0,
                }
            })
            .collect()
    }

    /// A field of a Markdown file's front matter, its quotes taken off.
    fn front_matter(text: &str, key: &str) -> Option<String> {
        let mut list_lines = text.lines();
        if list_lines.next()?.trim() != "---" {
            return None;
        }
        for line in list_lines {
            if line.trim() == "---" {
                return None;
            }
            let Some((field, value)) = line.split_once(':') else {
                continue;
            };
            if field.trim() == key {
                let value = value.trim();
                let unquoted = value
                    .strip_prefix('"')
                    .and_then(|rest| rest.strip_suffix('"'))
                    .or_else(|| {
                        value
                            .strip_prefix('\'')
                            .and_then(|rest| rest.strip_suffix('\''))
                    })
                    .unwrap_or(value);
                return Some(unquoted.to_string());
            }
        }
        None
    }
}
