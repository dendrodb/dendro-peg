//! C++ code generation backend (placeholder to be filled in).

use crate::backend::{Backend, GeneratedFile};
use dendro_peg_grammar::{GrammarError, LoadedGrammar};

pub struct CppBackend;

impl Backend for CppBackend {
    fn name(&self) -> &'static str {
        "cpp"
    }

    fn generate(&self, _loaded: &LoadedGrammar) -> Result<Vec<GeneratedFile>, GrammarError> {
        Err(GrammarError::new("C++ backend not implemented yet"))
    }
}
