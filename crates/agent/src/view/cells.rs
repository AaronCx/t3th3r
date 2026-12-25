//! How many cells of a terminal a text needs, and what is left of it in less room.

use super::words;
use unicode_width::UnicodeWidthChar;

/// Letter by letter. A terminal can draw two of them as one sign, such as an emoji and its skin tone. Then this is
/// too much, and the line only leaves some room. It is too little in tmux 3.6a for some rare and new marks.
pub fn width(text: &str) -> usize {
    text.chars().map(cells).sum()
}

fn cells(letter: char) -> usize {
    match letter {
        // Hands and people that are wider in tmux than in the table of Unicode.
        '\u{261d}' | '\u{26f9}' | '\u{270c}' | '\u{270d}' => 2,
        '\u{1f3cb}' | '\u{1f3cc}' | '\u{1f574}' | '\u{1f575}' | '\u{1f590}' => 2,
        _ => letter.width().unwrap_or(0),
    }
}

/// Cut by cells and not by letters. What the hub adds to a second machine with the same name stays.
pub fn cut(name: &str, room: usize) -> String {
    if width(name) <= room {
        return name.into();
    }
    let (text, number) = words::split(name);
    let mut left = room.saturating_sub(1 + width(number));
    // A letter without a width belongs to the one before it.
    let has_room = |letter: &char| {
        let is_in = cells(*letter) <= left;
        left = left.saturating_sub(cells(*letter));
        is_in
    };
    let shown: String = text.chars().take_while(has_room).collect();
    // Two of these letters are one flag. The first one alone would be another sign.
    let of_flag = |letter: &char| ('\u{1f1e6}'..='\u{1f1ff}').contains(letter);
    let is_half = text[shown.len()..].starts_with(|letter| of_flag(&letter))
        && shown.chars().rev().take_while(of_flag).count() % 2 == 1;
    let shown = &shown[..shown.len() - if is_half { 4 } else { 0 }];
    format!("{}…{number}", shown.trim_end())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_needs_as_many_cells_as_in_a_terminal() {
        // tmux 3.6a gives the same number for each of them.
        for (text, expected) in [
            ("", 0),
            ("Desk (2)", 8),
            ("書斎", 4),
            ("ｱ", 1),
            // Marks on a letter, and letters that grow together.
            ("Bu\u{308}ro", 4),
            ("שָׁ", 1),
            ("\u{1112}\u{1161}\u{11ab}", 2),
            ("لا", 2),
            ("กำ", 2),
            // Emoji. The joiners between the three people go with the invisible letters.
            ("\u{1f468}\u{1f469}\u{1f467}", 6),
            ("\u{1f1e9}\u{1f1ea}", 2),
            ("1\u{20e3}", 1),
            ("\u{261d}\u{26f9}\u{270c}\u{270d}", 8),
            ("\u{1f3cb}\u{1f3cc}\u{1f574}\u{1f575}\u{1f590}", 10),
            // All the signs of a line.
            ("●◐○║—▲│■·…°¢", 12),
        ] {
            assert_eq!(width(text), expected, "{text}");
        }
        // These two are 2 there.
        assert_eq!(width("\u{1f44d}\u{1f3fd}"), 4);
        assert_eq!(width("क्षि"), 3);
    }

    #[test]
    fn a_name_is_cut_by_cells_and_keeps_its_number() {
        let long = "Example Workstation";
        for (name, room, expected) in [
            ("Studio", 6, "Studio"),
            ("Studio", 5, "Stud…"),
            (long, 16, "Example Worksta…"),
            // No space before the sign.
            (long, 9, "Example…"),
            (&format!("{long} (2)"), 16, "Example Wor… (2)"),
            (&format!("{long} (12)"), 16, "Example Wo… (12)"),
            (&format!("{long} (2)"), 9, "Exam… (2)"),
            (&format!("{long} (9999)"), 8, "… (9999)"),
            ("Desk (upstairs)", 9, "Desk (up…"),
            // Half of a wide letter is no letter.
            ("書斎のノートパソコン", 16, "書斎のノートパ…"),
            ("書斎のノートパソコン", 9, "書斎のノ…"),
            ("書斎のノートパソコン", 8, "書斎の…"),
            (&"漢".repeat(64), 16, "漢漢漢漢漢漢漢…"),
            // A mark stays with its letter.
            (&"e\u{301}".repeat(9), 5, &("e\u{301}".repeat(4) + "…")),
            ("Example \u{1f1e9}\u{1f1ea} Desk", 10, "Example…"),
            (
                "Exampl \u{1f1e9}\u{1f1ea} Desk",
                10,
                "Exampl \u{1f1e9}\u{1f1ea}…",
            ),
        ] {
            let text = cut(name, room);
            assert_eq!(text, expected, "{name}");
            assert!(width(&text) <= room);
        }
    }
}
