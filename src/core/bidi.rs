//! Per-task text direction from the first strong character (Unicode UAX #9, rules P2 and P3).
//! Shaping and reordering are left to DirectWrite; strings are never reversed here.

fn is_rtl_strong(c: char) -> bool {
    let u = c as u32;
    if u == 0x200F || u == 0x061C {
        return true;
    }
    let in_rtl_block = matches!(u,
        0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF | 0x10800..=0x10FFF | 0x1E800..=0x1EFFF);
    // Arabic-Indic digits are numbers and combining marks are weak: neither is strong.
    in_rtl_block && c.is_alphabetic() && !is_combining(u)
}

fn is_combining(u: u32) -> bool {
    matches!(u, 0x0591..=0x05BD | 0x05BF | 0x05C1..=0x05C2 | 0x05C4..=0x05C5 | 0x05C7
        | 0x0610..=0x061A | 0x064B..=0x065F | 0x0670 | 0x06D6..=0x06DC | 0x06DF..=0x06E4
        | 0x06E7..=0x06E8 | 0x06EA..=0x06ED | 0x08D3..=0x08FF)
}

/// True when the text reads right to left. Text without a strong character is left to right.
pub fn is_rtl(text: &str) -> bool {
    let mut isolates = 0u32;
    for c in text.chars() {
        match c {
            '\u{2066}'..='\u{2068}' => isolates += 1,
            '\u{2069}' => isolates = isolates.saturating_sub(1),
            _ if isolates > 0 => {}
            _ if is_rtl_strong(c) => return true,
            '\u{200E}' => return false,
            _ if c.is_alphabetic() => return false,
            _ => {}
        }
    }
    false
}

/// Case- and spelling-insensitive key for search. Unifies the Arabic letter forms people
/// type interchangeably and drops vowel marks and tatweel.
pub fn search_key(text: &str) -> String {
    text.chars()
        .filter(|c| !is_combining(*c as u32) && *c != '\u{0640}')
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'أ' | 'إ' | 'آ' | 'ٱ' => 'ا',
            'ى' => 'ي',
            'ة' => 'ه',
            '٠'..='٩' => char::from(b'0' + (c as u32 - '٠' as u32) as u8),
            c => c,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_strong_character_decides() {
        assert!(!is_rtl("Buy groceries"));
        assert!(is_rtl("شراء البقالة"));
        assert!(is_rtl("12. مراجعة README"));
        assert!(!is_rtl("Review ملف التعريف"));
        assert!(is_rtl("مراجعة https://example.com"));
        assert!(!is_rtl("https://example.com مراجعة"));
        assert!(is_rtl("🎉 احتفال"));
        assert!(is_rtl("\"اقتباس\" quoted"));
    }

    #[test]
    fn neutral_text_is_left_to_right() {
        for t in ["", "123", "١٢٣", "🎉🎉", "--- !!", "\u{064B}"] {
            assert!(!is_rtl(t), "{t:?}");
        }
    }

    #[test]
    fn isolated_text_is_skipped() {
        assert!(is_rtl("\u{2068}Latin\u{2069} عربي"));
    }

    #[test]
    fn search_key_unifies_arabic_forms() {
        assert_eq!(search_key("أَحْمَد"), search_key("احمد"));
        assert_eq!(search_key("مكتبة"), search_key("مكتبه"));
        assert_eq!(search_key("Hello ٢٣"), "hello 23");
    }
}
