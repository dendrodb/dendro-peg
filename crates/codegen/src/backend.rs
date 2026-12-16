use crate::cpp;
use dendro_peg_grammar::{LoadedGrammar, GrammarError};
use std::path::Path;

pub struct GeneratedFile {
    pub relative_path: String,
    pub contents: String,
}

pub trait Backend {
    fn name(&self) -> &'static str;
    fn generate(&self, loaded: &LoadedGrammar) -> Result<Vec<GeneratedFile>, GrammarError>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendKind {
    Cpp,
    Rust,
}

pub fn generate(kind: BackendKind, loaded: &LoadedGrammar, out_dir: &Path) -> Result<(), GrammarError> {
    let files = match kind {
        BackendKind::Cpp => cpp::CppBackend.generate(loaded)?,
        BackendKind::Rust => {
            return Err(GrammarError::new(
                "rust backend is reserved for phase 2; architecture and IR are shared with the C++ backend",
            ))
        }
    };
    for file in files {
        let path = out_dir.join(&file.relative_path);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                GrammarError::new(format!("failed to create {}: {}", parent.display(), e))
            })?;
        }
        std::fs::write(&path, file.contents).map_err(|e| {
            GrammarError::new(format!("failed to write {}: {}", path.display(), e))
        })?;
    }
    Ok(())
}
