//! Text that comes from features or agents is untrusted: it must not move the
//! cursor, change colors, set the window title or hide text when printed.

/// Drops escape sequences and control characters, keeping newlines and tabs.
pub fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\u{1b}' => skip_escape(&mut chars),
            '\u{9b}' => skip_csi(&mut chars),
            '\u{9d}' | '\u{90}' | '\u{98}' | '\u{9e}' | '\u{9f}' => skip_string(&mut chars),
            '\n' | '\t' => out.push(ch),
            '\r' => out.push('\n'),
            ch if ch.is_control() || is_bidi_control(ch) => {}
            ch => out.push(ch),
        }
    }
    out
}

/// A single line: newlines and tabs become spaces.
pub fn clean_line(text: &str) -> String {
    clean(text)
        .chars()
        .map(|ch| if ch == '\n' || ch == '\t' { ' ' } else { ch })
        .collect()
}

fn is_bidi_control(ch: char) -> bool {
    matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}')
}

fn skip_escape(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    match chars.peek().copied() {
        Some('[') => {
            chars.next();
            skip_csi(chars);
        }
        Some(']' | 'P' | 'X' | '^' | '_') => {
            chars.next();
            skip_string(chars);
        }
        Some(next) if ('\u{20}'..='\u{2f}').contains(&next) => {
            // nF sequence: intermediates, then one final byte.
            while chars
                .peek()
                .is_some_and(|c| ('\u{20}'..='\u{2f}').contains(c))
            {
                chars.next();
            }
            chars.next();
        }
        Some(_) => {
            chars.next();
        }
        None => {}
    }
}

fn skip_csi(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    for ch in chars.by_ref() {
        if ('\u{40}'..='\u{7e}').contains(&ch) {
            break;
        }
    }
}

/// OSC, DCS and friends end with BEL or ST (`ESC \`).
fn skip_string(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    while let Some(ch) = chars.next() {
        match ch {
            '\u{7}' | '\u{9c}' => break,
            '\u{1b}' => {
                if chars.peek() == Some(&'\\') {
                    chars.next();
                }
                break;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_with_accents_and_newlines_is_untouched() {
        assert_eq!(
            clean("Revisá el plan\n\tlinea ñ"),
            "Revisá el plan\n\tlinea ñ"
        );
    }

    #[test]
    fn color_and_cursor_sequences_disappear_entirely() {
        assert_eq!(
            clean("\u{1b}[31mrojo\u{1b}[0m y \u{1b}[2J\u{1b}[Hlisto"),
            "rojo y listo"
        );
    }

    #[test]
    fn title_and_link_sequences_disappear_with_their_payload() {
        assert_eq!(clean("a\u{1b}]0;pwned\u{7}b"), "ab");
        assert_eq!(
            clean("a\u{1b}]8;;http://x\u{1b}\\link\u{1b}]8;;\u{1b}\\b"),
            "alinkb"
        );
        assert_eq!(clean("a\u{9d}0;pwned\u{9c}b"), "ab");
    }

    #[test]
    fn controls_carriage_returns_and_bidi_overrides_are_dropped() {
        assert_eq!(clean("a\u{7}b\u{8}c\rd"), "abc\nd");
        assert_eq!(clean("x\u{202e}txt"), "xtxt");
        assert_eq!(clean("lone escape\u{1b}"), "lone escape");
    }

    #[test]
    fn one_line_collapses_newlines() {
        assert_eq!(clean_line("a\nb\tc"), "a b c");
    }
}
