use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FileEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_directory: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GitChange {
    pub path: PathBuf,
    pub status: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PanelError {
    InvalidRoot,
    NotDirectory,
    Cancelled,
    TimedOut,
    StaleResult,
}

/// Read-only Files/Git model. It never executes a shell command and never
/// follows terminal output as a path, which keeps navigation local and safe.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReadOnlyPanel {
    root: PathBuf,
    current: PathBuf,
    entries: Vec<FileEntry>,
    changes: Vec<GitChange>,
    generation: u64,
}

impl ReadOnlyPanel {
    pub fn new(root: impl Into<PathBuf>) -> Result<Self, PanelError> {
        let root = root
            .into()
            .canonicalize()
            .map_err(|_| PanelError::InvalidRoot)?;
        if !root.is_dir() {
            return Err(PanelError::InvalidRoot);
        }
        Ok(Self {
            current: root.clone(),
            root,
            entries: Vec::new(),
            changes: Vec::new(),
            generation: 0,
        })
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn current(&self) -> &Path {
        &self.current
    }
    pub fn entries(&self) -> &[FileEntry] {
        &self.entries
    }
    pub fn changes(&self) -> &[GitChange] {
        &self.changes
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn navigate(&mut self, path: impl AsRef<Path>) -> Result<u64, PanelError> {
        let path = path.as_ref();
        let candidate = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.current.join(path)
        };
        let candidate = candidate
            .canonicalize()
            .map_err(|_| PanelError::NotDirectory)?;
        if !candidate.starts_with(&self.root) {
            return Err(PanelError::InvalidRoot);
        }
        if !candidate.is_dir() {
            return Err(PanelError::NotDirectory);
        }
        self.current = candidate;
        self.generation = self.generation.saturating_add(1);
        Ok(self.generation)
    }

    pub fn set_entries(
        &mut self,
        generation: u64,
        entries: Vec<FileEntry>,
    ) -> Result<(), PanelError> {
        if generation != self.generation {
            return Err(PanelError::StaleResult);
        }
        self.entries = entries;
        Ok(())
    }
    pub fn set_changes(
        &mut self,
        generation: u64,
        changes: Vec<GitChange>,
    ) -> Result<(), PanelError> {
        if generation != self.generation {
            return Err(PanelError::StaleResult);
        }
        self.changes = changes;
        Ok(())
    }
    pub fn copy_path(&self, path: impl AsRef<Path>) -> Result<String, PanelError> {
        let candidate = path.as_ref();
        if !candidate.starts_with(&self.root) {
            return Err(PanelError::InvalidRoot);
        }
        Ok(candidate.to_string_lossy().into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stale_async_results_are_rejected_after_navigation() {
        let root = std::env::temp_dir();
        let mut panel = ReadOnlyPanel::new(&root).unwrap();
        let generation = panel.generation();
        let _ = panel.navigate(".").unwrap();
        assert_eq!(
            panel.set_entries(generation, Vec::new()),
            Err(PanelError::StaleResult)
        );
    }
    #[test]
    fn paths_outside_root_are_rejected() {
        let root = std::env::temp_dir();
        let panel = ReadOnlyPanel::new(&root).unwrap();
        assert_eq!(
            panel.copy_path(Path::new("C:\\outside")),
            Err(PanelError::InvalidRoot)
        );
    }
}
