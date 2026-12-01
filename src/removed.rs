//! The one wording for a construct of the removed label system.
//!
//! A removed construct is rejected, never parsed and ignored: there is no mode
//! in which a classification is accepted and has no effect. Every rejection
//! names the construct and the command that rewrites label-era input.
use crate::Diagnostic;

/// Diagnostic code of every label-system rejection.
pub const CODE: &str = "LABEL_REMOVED";
/// The command that rewrites label-era source and policy.
pub const MIGRATION_COMMAND: &str = "wodget migrate-labels";

/// The message for `construct`, a short noun phrase naming what was written.
pub fn message(construct: &str) -> String {
    format!(
        "{construct} belongs to the removed label system; run `{MIGRATION_COMMAND}` to rewrite label-era source and policy, and state flow rules in a flow contract"
    )
}

/// A `LABEL_REMOVED` diagnostic for `construct` at a source position.
pub fn diagnostic(construct: &str, line: usize, column: usize) -> Diagnostic {
    Diagnostic::new(CODE, message(construct), line, column)
}

/// The most characters of a name a diagnostic shows.
pub const MAX_NAME_CHARACTERS: usize = crate::limits::DEFAULT.diagnostic_name_characters;
/// The most characters of another reader's message a diagnostic repeats.
pub const MAX_EXCERPT_CHARACTERS: usize = crate::limits::DEFAULT.diagnostic_excerpt_characters;

/// A name copied from an input, as a diagnostic shows it between backticks.
///
/// A control character, and a character that can reorder or hide text (the
/// set a flow contract label refuses), is written as its `\u{...}` escape,
/// so a name cannot start a line or move the cursor where the diagnostic is
/// printed. A backslash is doubled and a backtick is escaped, so a name
/// cannot spell an escape or end its own quotation. A name longer than
/// [`MAX_NAME_CHARACTERS`] is cut there, with the count of what was left
/// out. Any other name is shown as written.
pub fn name(written: &str) -> String {
    shown(written, crate::limits::diagnostic_name_characters(), true)
}

/// A message another reader produced, which may quote a name of its input,
/// as a diagnostic repeats it. Escaped and cut as [`name`] is, to
/// [`MAX_EXCERPT_CHARACTERS`], except that the message's own backticks and
/// backslashes stay.
pub fn excerpt(written: &str) -> String {
    shown(
        written,
        crate::limits::diagnostic_excerpt_characters(),
        false,
    )
}

fn shown(written: &str, limit: usize, quoted: bool) -> String {
    use std::fmt::Write;
    let mut shown = String::new();
    let mut characters = written.chars();
    for character in characters.by_ref().take(limit) {
        match character {
            '\\' if quoted => shown.push_str("\\\\"),
            '`' if !quoted => shown.push('`'),
            c if c != '`' && crate::flow_contract::vocabulary::label_character_admitted(c) => {
                shown.push(c);
            }
            c => {
                let _ = write!(shown, "\\u{{{:x}}}", u32::from(c));
            }
        }
    }
    let omitted = characters.count();
    if omitted > 0 {
        let _ = write!(shown, "...({omitted} more characters)");
    }
    shown
}

/// The text a non-diagnostic error (a CLI or provider error) carries.
pub fn error_text(construct: &str) -> String {
    format!("{CODE}: {}", message(construct))
}

#[cfg(test)]
mod tests {
    use super::{MAX_EXCERPT_CHARACTERS, MAX_NAME_CHARACTERS, excerpt, name};

    #[test]
    fn a_name_is_shown_as_written_unless_it_could_mislead_where_it_is_printed() {
        for ordinary in [
            "notes",
            "post_message",
            "a-b.c d",
            "né",
            "名前",
            "x\u{200D}y",
        ] {
            assert_eq!(name(ordinary), ordinary);
        }
        assert_eq!(
            name("a\u{1b}[31m\nother.json: LABEL_REMOVED b"),
            "a\\u{1b}[31m\\u{a}other.json: LABEL_REMOVED b"
        );
        assert_eq!(name("a\r\tb\0"), "a\\u{d}\\u{9}b\\u{0}");
        assert_eq!(
            name("a\u{202E}b\u{2028}c\u{FEFF}"),
            "a\\u{202e}b\\u{2028}c\\u{feff}"
        );
        // A name cannot spell an escape or close its own quotation.
        assert_eq!(name("a\\u{a}b`c"), "a\\\\u{a}b\\u{60}c");
        let long = "é".repeat(MAX_NAME_CHARACTERS + 300_000);
        assert_eq!(
            name(&long),
            format!(
                "{}...(300000 more characters)",
                "é".repeat(MAX_NAME_CHARACTERS)
            )
        );
        assert_eq!(
            name(&"x".repeat(MAX_NAME_CHARACTERS)).len(),
            MAX_NAME_CHARACTERS
        );
    }

    #[test]
    fn an_excerpt_keeps_the_quoting_of_the_message_and_escapes_the_rest() {
        assert_eq!(
            excerpt("unknown field `a\nb`, expected `c\\d`"),
            "unknown field `a\\u{a}b`, expected `c\\d`"
        );
        assert_eq!(
            excerpt(&"x".repeat(MAX_EXCERPT_CHARACTERS + 2)),
            format!(
                "{}...(2 more characters)",
                "x".repeat(MAX_EXCERPT_CHARACTERS)
            )
        );
    }
}
