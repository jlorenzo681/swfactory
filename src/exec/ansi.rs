//! Escape sequences removed from output before it is shown or stored.
//!
//! An agent that pipes a colouring tool into a file leaves `ESC [ 3 1 m` in the
//! transcript, and a log full of them is unreadable in an editor or a diff. Both
//! sinks therefore get the stripped line; nothing else about it changes.

/// Drops CSI, OSC and two-byte escapes, keeping every other character.
pub(super) fn strip(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(character) = chars.next() {
        if character != '\u{1b}' {
            out.push(character);
            continue;
        }
        match chars.next() {
            // `ESC [ parameters final` — colours, cursor moves, erases.
            Some('[') => {
                for character in chars.by_ref() {
                    if ('\u{40}'..='\u{7e}').contains(&character) {
                        break;
                    }
                }
            }
            // `ESC ] ... BEL` or `ESC ] ... ESC \` — window titles, hyperlinks.
            Some(']') => {
                while let Some(character) = chars.next() {
                    if character == '\u{7}' {
                        break;
                    }
                    if character == '\u{1b}' {
                        chars.next();
                        break;
                    }
                }
            }
            // `ESC ( B` and friends: designating a character set.
            Some('(' | ')') => {
                chars.next();
            }
            // Any other escape is two characters long.
            Some(_) => {}
            None => {}
        }
    }
    out
}
