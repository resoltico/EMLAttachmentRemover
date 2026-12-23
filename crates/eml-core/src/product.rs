//! Shared display identity for CLI, desktop and distribution metadata.
use std::sync::LazyLock;

/// Release version inherited from the authoritative workspace package version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Source identity available when the application was compiled.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SourceRevision {
    /// A complete validated commit identifier.
    Commit(&'static str),
    /// The build had neither a supplied revision nor a workspace checkout.
    Unknown,
}

/// The recorded source identity of this executable.
pub const SOURCE_REVISION: SourceRevision = if env!("EML_SOURCE_REVISION").is_empty() {
    SourceRevision::Unknown
} else {
    SourceRevision::Commit(env!("EML_SOURCE_REVISION"))
};

/// Full human-facing source identity. Protocol fields retain the release version.
pub static VERSION_WITH_REVISION: LazyLock<String> =
    LazyLock::new(|| version_text(VERSION, SOURCE_REVISION));

/// About identity uses the first twelve characters of a known revision.
pub static ABOUT_VERSION: LazyLock<String> =
    LazyLock::new(|| version_text(VERSION, compact_revision(SOURCE_REVISION)));

fn compact_revision(revision: SourceRevision) -> SourceRevision {
    match revision {
        SourceRevision::Commit(value) => SourceRevision::Commit(&value[..12]),
        SourceRevision::Unknown => SourceRevision::Unknown,
    }
}

fn version_text(version: &str, revision: SourceRevision) -> String {
    let display = match revision {
        SourceRevision::Commit(value) => value,
        SourceRevision::Unknown => "unknown revision",
    };
    format!("{version} ({display})")
}

/// Canonical public CLI executable/command and protocol program identity.
/// The desktop executable and bundle use the display name.
pub const CLI_NAME: &str = "emlattachmentremover";

/// Shared human product name.
pub const DISPLAY_NAME: &str = "EML Attachment Remover";
/// Shared description of the product's message and original-preservation capability.
pub const PURPOSE: &str =
    "Remove identifiable attachments from EML messages.\nPreserve message content and originals.";
/// Project source and documentation.
pub const WEBSITE: &str = "https://github.com/resoltico/EMLAttachmentRemover";

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn full_source_identity_and_compact_about_identity_share_the_release_version() {
        let revision = "0123456789abcdef0123456789abcdef01234567";
        assert_eq!(
            version_text("7.0.0", SourceRevision::Unknown),
            "7.0.0 (unknown revision)"
        );
        assert_eq!(
            compact_revision(SourceRevision::Unknown),
            SourceRevision::Unknown
        );
        assert_eq!(
            version_text("7.0.0", SourceRevision::Commit(revision)),
            "7.0.0 (0123456789abcdef0123456789abcdef01234567)"
        );
        assert_eq!(
            version_text("7.0.0", compact_revision(SourceRevision::Commit(revision))),
            "7.0.0 (0123456789ab)"
        );
    }
}
