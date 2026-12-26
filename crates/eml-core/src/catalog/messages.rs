//! Structured English messages for retained content and size changes.
#![deny(clippy::wildcard_enum_match_arm)]
use crate::{KeepReason, RemovalReason, display::DisplayText};

/// Language used for human-facing text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Locale {
    /// English, the source language and default locale.
    #[default]
    English,
}

/// Cardinal plural categories from CLDR.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Plural {
    /// Zero category.
    Zero,
    /// One category.
    One,
    /// Two category.
    Two,
    /// Few category.
    Few,
    /// Many category.
    Many,
    /// Other category.
    Other,
}

impl Plural {
    /// Choose the cardinal category for an integer count.
    pub const fn of(locale: Locale, count: usize) -> Self {
        match locale {
            Locale::English => match count {
                1 => Self::One,
                _ => Self::Other,
            },
        }
    }
}

/// Named parameters for one observation shown by an interface.
pub enum Message<'a> {
    /// A named or typed attachment-like part stayed in the message.
    Kept {
        /// The filename or media type.
        name: DisplayText<'a>,
        /// The reason this part was preserved.
        reason: KeepReason,
    },
    /// Attachment-like content was preserved by a protection.
    AttachmentsKept {
        /// Attachments that were kept to preserve their signature.
        protected: usize,
    },
    /// The edited message's outer signature fields no longer apply.
    SignatureRemoved,
    /// A planned copy will omit obsolete signature fields.
    SignatureWillBeRemoved,
    /// The candidate's size minus the original size, in bytes.
    SizeChange {
        /// Candidate bytes minus original bytes.
        bytes: i64,
    },
}

impl Message<'_> {
    /// Render the message in the requested language.
    pub fn render(&self, locale: Locale) -> String {
        match locale {
            Locale::English => match self {
                Self::Kept { name, reason } => format!("Kept: {name} ({})", kept_reason(*reason)),
                Self::AttachmentsKept { protected: 0 } => "Some attachments were kept.".to_owned(),
                Self::AttachmentsKept { protected } => {
                    let count = super::format_count(*protected);
                    match Plural::of(locale, *protected) {
                        Plural::One => {
                            format!("{count} attachment was kept so the signature stays valid.")
                        }
                        Plural::Zero | Plural::Two | Plural::Few | Plural::Many | Plural::Other => {
                            format!("{count} attachments were kept so the signature stays valid.")
                        }
                    }
                }
                Self::SignatureWillBeRemoved => {
                    "Signature headers will be removed from the copy.".to_owned()
                }
                Self::SignatureRemoved => {
                    "Signature headers removed. This copy is no longer signed.".to_owned()
                }
                Self::SizeChange { bytes } => {
                    let size = super::format_bytes(bytes.unsigned_abs());
                    if *bytes > 0 {
                        format!("{size} larger (removal note).")
                    } else {
                        format!("{size} smaller.")
                    }
                }
            },
        }
    }
}

fn kept_reason(reason: KeepReason) -> &'static str {
    match reason {
        KeepReason::Referenced => "shown in the message",
        KeepReason::Protected => "kept so the signature stays valid",
        KeepReason::Encrypted => "encrypted; contents can’t be checked",
        KeepReason::EncodedForward => "inside a forwarded message that can’t be edited",
        KeepReason::Calendar => "calendar invitation",
        KeepReason::Report => "part of a delivery report",
        KeepReason::Preamble => "text before the first part",
        KeepReason::Epilogue => "text after the last part",
    }
}

/// Additional explanation for a removed part whose reference will remain in the copy.
pub fn removed_reason(reason: RemovalReason) -> Option<&'static str> {
    match reason {
        RemovalReason::ReferencedNotShown => {
            Some("referenced by the message, but can’t be shown there")
        }
        RemovalReason::Attachment | RemovalReason::UnreferencedFile => None,
    }
}
