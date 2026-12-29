pub fn same_word(left: &str, right: &str) -> bool {
    left.trim().eq_ignore_ascii_case(right.trim())
}

pub fn same_selection(
    left: &crate::word_detection::WordSelection,
    right: &crate::word_detection::WordSelection,
) -> bool {
    same_word(&left.word, &right.word) && left.context == right.context
}

pub fn repeated_word_translation<'a>(
    selection: &crate::word_detection::WordSelection,
    previous_selection: Option<&crate::word_detection::WordSelection>,
    previous_translation: Option<&'a str>,
) -> Option<&'a str> {
    previous_selection
        .is_some_and(|previous| same_selection(previous, selection))
        .then_some(previous_translation)
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_repeated_words_without_case_sensitivity() {
        assert!(same_word("Charge", "charge"));
        assert!(!same_word("Charge", "charge-up"));
    }

    #[test]
    fn reuses_translation_only_for_the_same_word_and_context() {
        let selection = crate::word_detection::WordSelection {
            word: "charge".to_owned(),
            context: "Charge the gate".to_owned(),
        };
        let same_word_different_context = crate::word_detection::WordSelection {
            word: "charge".to_owned(),
            context: "Charge your weapon".to_owned(),
        };
        let new_word = crate::word_detection::WordSelection {
            word: "health".to_owned(),
            context: "Restore health".to_owned(),
        };
        assert_eq!(
            repeated_word_translation(&selection, Some(&selection), Some("serang")),
            Some("serang")
        );
        assert_eq!(
            repeated_word_translation(
                &same_word_different_context,
                Some(&selection),
                Some("serang")
            ),
            None
        );
        assert_eq!(
            repeated_word_translation(&new_word, Some(&selection), Some("serang")),
            None
        );
    }
}
