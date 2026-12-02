//! High-level loading API for Scorium hosts.

use std::path::{Path, PathBuf};

pub use scorium_core::{self as core, parse, Document, Source, SCORIUM_LANGUAGE_VERSION};
pub use scorium_format as formatter;
pub use scorium_lua::{self as runtime, Runtime, RuntimeOptions};
pub use scorium_schema as schema;

use scorium_core::entry::Entry;
use scorium_lua::EvalError;

#[derive(Debug)]
pub struct LoadedScorium {
    pub source: Source,
    pub document: Document,
    pub entries: Vec<Entry>,
    pub warnings: Vec<String>,
    /// Messages scripts printed to the log sink (see `EvalOutput::log`).
    pub log: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    #[error("cannot read {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error(transparent)]
    Syntax(#[from] scorium_core::SyntaxError),
    #[error("failed to start evaluation runtime: {0}")]
    Runtime(String),
    #[error(transparent)]
    Evaluation(#[from] EvalError),
}

/// Read, parse, and evaluate a file using the safe default runtime.
pub fn load(path: impl AsRef<Path>) -> Result<LoadedScorium, LoadError> {
    let runtime = Runtime::new().map_err(|error| LoadError::Runtime(error.to_string()))?;
    load_with_runtime(path, &runtime)
}

/// Read, parse, and evaluate a file using a host-configured runtime.
pub fn load_with_runtime(path: impl AsRef<Path>, runtime: &Runtime) -> Result<LoadedScorium, LoadError> {
    let path = path.as_ref();
    let source = Source::from_path(path).map_err(|source| LoadError::Io { path: path.to_path_buf(), source })?;
    load_source_with_runtime(source, path.parent().unwrap_or_else(|| Path::new(".")), runtime)
}

/// Parse and evaluate an in-memory source with an explicit include base.
pub fn load_source_with_runtime(
    source: Source,
    base_dir: impl AsRef<Path>,
    runtime: &Runtime,
) -> Result<LoadedScorium, LoadError> {
    let document = parse(&source)?;
    let output = runtime.evaluate(&document, &source, base_dir.as_ref())?;
    Ok(LoadedScorium { source, document, entries: output.entries, warnings: output.warnings, log: output.log })
}
