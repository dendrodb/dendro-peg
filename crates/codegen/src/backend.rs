use crate::cpp;
use crate::rust::RustBackend;
use dendro_peg_grammar::{LoadedGrammar, GrammarError};
use std::path::Path;

pub struct GeneratedFile {
    pub relative_path: String,
    pub contents: String,
}

/// Compile-time dialect profile selected by the codegen wrapper.  The grammar
/// IR still comes entirely from the loaded vendor grammar + overlays; the
/// profile only selects the runtime dialect hook baked into generated code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodegenProfile {
    DuckDb,
    Sqlite,
}

impl CodegenProfile {
    pub fn parse_name(name: &str) -> Option<Self> {
        match name {
            "duckdb" => Some(CodegenProfile::DuckDb),
            "sqlite" => Some(CodegenProfile::Sqlite),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            CodegenProfile::DuckDb => "duckdb",
            CodegenProfile::Sqlite => "sqlite",
        }
    }
}

pub trait Backend {
    fn name(&self) -> &'static str;
    fn generate_with_profile(
        &self,
        loaded: &LoadedGrammar,
        profile: CodegenProfile,
    ) -> Result<Vec<GeneratedFile>, GrammarError>;
    fn generate(&self, loaded: &LoadedGrammar) -> Result<Vec<GeneratedFile>, GrammarError> {
        self.generate_with_profile(loaded, CodegenProfile::DuckDb)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackendKind {
    Cpp,
    Rust,
}

pub fn generate(kind: BackendKind, loaded: &LoadedGrammar, out_dir: &Path) -> Result<(), GrammarError> {
    generate_with_profile(kind, CodegenProfile::DuckDb, loaded, out_dir)
}

pub fn generate_with_profile(
    kind: BackendKind,
    profile: CodegenProfile,
    loaded: &LoadedGrammar,
    out_dir: &Path,
) -> Result<(), GrammarError> {
    let files = match kind {
        BackendKind::Cpp => cpp::CppBackend.generate_with_profile(loaded, profile)?,
        BackendKind::Rust => RustBackend.generate_with_profile(loaded, profile)?,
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
