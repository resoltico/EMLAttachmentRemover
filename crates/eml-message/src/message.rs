//! Immutable physical facts for the root and direct mixed entities.
use crate::{PreparationError, Refusal, error, grammar};
pub(crate) type Span = std::ops::Range<usize>;

pub(crate) struct Field {
    pub name: String,
    pub value: Vec<u8>,
    pub span: Span,
}
pub(crate) struct Node {
    pub span: Span,
    pub envelope: Span,
    pub fields: Vec<Field>,
    pub media: String,
    pub disposition: Option<String>,
    pub filename: Option<crate::Filename>,

    pub content_type: grammar::Structured,
    pub separated: bool,
}
pub(crate) struct Child {
    pub node: Node,
    pub opening: Span,
    pub next_delimiter: usize,
}
pub(crate) struct Mixed {
    pub children: Vec<Child>,
    pub prefix_end: usize,
    pub closing: Span,
}
pub(crate) struct Message<'a> {
    pub input: &'a [u8],
    pub root: Node,
    pub mixed: Option<Mixed>,
}
fn located(mut failure: PreparationError, source_section: Option<String>) -> PreparationError {
    if let PreparationError::Refused { section, .. } = &mut failure
        && section.is_none()
    {
        *section = source_section;
    }
    failure
}
fn malformed(detail: &'static str) -> PreparationError {
    error(Refusal::Malformed, detail)
}
fn limit() -> PreparationError {
    error(
        Refusal::LimitExceeded,
        "Inspected MIME part or header admission limit exceeded",
    )
}
fn previous_terminator(input: &[u8], start: usize, minimum: usize) -> usize {
    if start >= minimum + 2 && &input[start - 2..start] == b"\r\n" {
        start - 2
    } else if start > minimum && matches!(input[start - 1], b'\r' | b'\n') {
        start - 1
    } else {
        start
    }
}

mod parse;
mod scan;
pub(crate) use parse::parse;

#[cfg(test)]
mod differential;
