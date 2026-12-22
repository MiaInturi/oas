use std::{fmt, path::PathBuf};

/// Structured inputs for localized message formatting. These are separate
/// from the stable wire code, which can cover several distinct problems.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiagnosticReason {
    InvalidArchive,
    TooManyEntries,
    ArchiveTooLarge,
    EmptyPath,
    DuplicatePath(String),
    UnsupportedEntry(String),
    InvalidPath(PathBuf),
    MissingFile(PathBuf),
    InvalidEntrySize(PathBuf),
    UnsupportedFormat(PathBuf),
    UnsupportedFragment(String),
    TooManyReferences,
    ExpectedReferencedObject,
    Yaml(ayaml::ErrorCode),
    Json {
        unexpected_eof: bool,
    },
    ExpectedDocument,
    ExpectedOpenApi3,
    ExpectedComponents,
    ExpectedSchemas,
    ExpectedPaths,
    ExpectedMappingString,
    ExpectedRefString,
    ExternalReference(String),
    MissingPointer(String),
    CircularPointer(String),
    CircularAlias(String),
    CircularReference(PathBuf),
    InvalidSchema(String),
    InvalidTitle,
    InvalidVersion,
    Operation {
        method: String,
        path: String,
        problem: OperationProblem,
    },
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OperationProblem {
    InvalidOperation,
    InvalidId,
    DuplicateId(String),
    InvalidResponses,
}

impl OperationProblem {
    pub(crate) fn code(&self) -> &'static str {
        match self {
            Self::InvalidOperation => "INVALID_OPERATION",
            Self::InvalidId => "INVALID_OPERATION_ID",
            Self::DuplicateId(_) => "DUPLICATE_OPERATION_ID",
            Self::InvalidResponses => "INVALID_RESPONSES",
        }
    }
}

impl fmt::Display for OperationProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidOperation => f.write_str("Expected an operation object"),
            Self::InvalidId => f.write_str("Expected a string operationId"),
            Self::DuplicateId(id) => write!(f, "Duplicate operationId {id}"),
            Self::InvalidResponses => f.write_str("Expected a responses object"),
        }
    }
}

impl fmt::Display for DiagnosticReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidArchive => f.write_str("Invalid ZIP archive"),
            Self::TooManyEntries => f.write_str("Too many ZIP entries"),
            Self::ArchiveTooLarge => f.write_str("ZIP exceeds 64 MiB uncompressed"),
            Self::EmptyPath => f.write_str("Empty ZIP path"),
            Self::DuplicatePath(path) => write!(f, "Duplicate ZIP path: {path}"),
            Self::UnsupportedEntry(path) => write!(f, "Unsupported ZIP entry: {path}"),
            Self::InvalidPath(path) => write!(f, "Invalid path inside ZIP: {}", path.display()),
            Self::InvalidEntrySize(path) => write!(f, "Invalid ZIP size for {}", path.display()),
            Self::UnsupportedFormat(path) => {
                write!(f, "Expected YAML or JSON, got {}", path.display())
            }
            Self::UnsupportedFragment(value) => write!(f, "Unsupported fragment in {value}"),
            Self::TooManyReferences => f.write_str("Too many nested non-schema references"),
            Self::ExpectedReferencedObject => {
                f.write_str("Expected an object at external reference")
            }
            Self::MissingFile(path) => write!(f, "File not found in ZIP: {}", path.display()),
            Self::Yaml(_) => f.write_str("Invalid YAML"),
            Self::Json { .. } => f.write_str("Invalid JSON"),
            Self::ExpectedDocument => f.write_str("Expected an OpenAPI object"),
            Self::ExpectedOpenApi3 => f.write_str("Expected an OpenAPI 3 document"),
            Self::ExpectedComponents => f.write_str("Expected a components object"),
            Self::ExpectedSchemas => f.write_str("Expected a schemas object"),
            Self::ExpectedPaths => f.write_str("Expected a paths object"),
            Self::ExpectedMappingString => f.write_str("Expected a string discriminator mapping"),
            Self::ExpectedRefString => f.write_str("Expected a string $ref"),
            Self::ExternalReference(file) => {
                write!(f, "Only local references are supported: {file}")
            }
            Self::MissingPointer(target) => write!(f, "Missing pointer {target}"),
            Self::CircularPointer(value) => write!(f, "Circular pointer: {value}"),
            Self::CircularAlias(value) => write!(f, "Circular schema alias: {value}"),
            Self::CircularReference(file) => {
                write!(f, "Circular non-schema reference to {}", file.display())
            }
            Self::InvalidSchema(value) => write!(f, "Invalid schema at {value}"),
            Self::InvalidTitle => f.write_str("Expected a string at info.title"),
            Self::InvalidVersion => f.write_str("Expected a string at info.version"),
            Self::Operation {
                method,
                path,
                problem,
            } => write!(f, "{method} {path}: {problem}"),
            Self::Other => f.write_str("Could not bundle document"),
        }
    }
}

impl std::error::Error for DiagnosticReason {}
