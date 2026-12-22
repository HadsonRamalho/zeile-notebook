use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompileFailure {
    UnsupportedLanguage(String),
    SecurityRejected(String),
    Workspace(String),
    Invocation {
        program: String,
        detail: String,
    },
    Timeout {
        limit_secs: u64,
    },
    ResourceLimit {
        language: &'static str,
        diagnostics: String,
    },
    Diagnostics {
        language: &'static str,
        diagnostics: String,
    },
}

fn diagnostics_prefix(language: &str) -> String {
    match language {
        "Rust" => "Compile error".to_string(),
        other => format!("{other} compile error"),
    }
}

impl fmt::Display for CompileFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CompileFailure::UnsupportedLanguage(language) => {
                write!(f, "Unsupported language: {language}")
            }
            CompileFailure::SecurityRejected(reason) => f.write_str(reason),
            CompileFailure::Workspace(detail) => write!(f, "Error saving file: {detail}"),
            CompileFailure::Invocation { program, detail } => {
                write!(f, "Failed to invoke {program}: {detail}")
            }
            CompileFailure::Timeout { limit_secs } => {
                write!(f, "Compilation exceeded {limit_secs}s and was interrupted.")
            }
            CompileFailure::ResourceLimit {
                language,
                diagnostics,
            }
            | CompileFailure::Diagnostics {
                language,
                diagnostics,
            } => write!(f, "{}:\n{diagnostics}", diagnostics_prefix(language)),
        }
    }
}
