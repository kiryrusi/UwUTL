const RESCAN_DISTANCE: i64 = 12;
const MATCHED_MISS_RESCAN_DELAY_MS: u64 = 500;
pub const HOVER_REFRESH_INTERVAL_MS: u64 = 400;
const MAX_HOVER_REFRESH_ATTEMPTS: u8 = 8;
const STABLE_HOVER_REFRESHES: u8 = 2;

pub fn should_continue_hover_refresh(refresh_attempts: u8, stable_refreshes: u8) -> bool {
    refresh_attempts < MAX_HOVER_REFRESH_ATTEMPTS && stable_refreshes < STABLE_HOVER_REFRESHES
}

pub fn next_stable_hover_refreshes(current: u8, same_selection: bool) -> u8 {
    if same_selection {
        current.saturating_add(1)
    } else {
        1
    }
}

pub fn hover_candidate_is_ready(stable_refreshes: u8, refresh_attempts: u8) -> bool {
    stable_refreshes >= STABLE_HOVER_REFRESHES || refresh_attempts >= MAX_HOVER_REFRESH_ATTEMPTS
}

pub fn same_word(left: &str, right: &str) -> bool {
    left.trim().eq_ignore_ascii_case(right.trim())
}

pub fn moved_after_missed_scan(
    scan_origin: crate::mouse::Point,
    cursor: crate::mouse::Point,
) -> bool {
    let dx = i64::from(cursor.x) - i64::from(scan_origin.x);
    let dy = i64::from(cursor.y) - i64::from(scan_origin.y);
    dx * dx + dy * dy >= RESCAN_DISTANCE * RESCAN_DISTANCE
}

pub fn should_rescan_after_miss(
    scan_had_match: bool,
    retry_stage_available: bool,
    scan_origin: crate::mouse::Point,
    cursor: crate::mouse::Point,
    miss_duration_ms: u64,
) -> bool {
    if scan_had_match {
        // Keep a region that already recognized text while sweeping across gaps
        // between words; only rescan after dwelling on empty space so an in-game
        // cursor isn't repeatedly captured on top of the next hovered word.
        moved_after_missed_scan(scan_origin, cursor)
            && miss_duration_ms >= MATCHED_MISS_RESCAN_DELAY_MS
    } else {
        retry_stage_available || moved_after_missed_scan(scan_origin, cursor)
    }
}

pub fn next_retry_attempt(current_attempt: u8, pointer_moved: bool) -> u8 {
    if pointer_moved {
        0
    } else {
        current_attempt.saturating_add(1)
    }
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
    fn requests_a_rescan_after_pointer_moves_from_a_missed_scan() {
        let origin = crate::mouse::Point { x: 100, y: 100 };
        assert!(!moved_after_missed_scan(
            origin,
            crate::mouse::Point { x: 108, y: 106 }
        ));
        assert!(moved_after_missed_scan(
            origin,
            crate::mouse::Point { x: 112, y: 100 }
        ));
    }

    #[test]
    fn keeps_matched_region_across_brief_word_gaps_and_rescans_after_dwell() {
        let origin = crate::mouse::Point { x: 100, y: 100 };
        let moved = crate::mouse::Point { x: 140, y: 100 };
        // Unmatched scan retries immediately when retry stage available, never when exhausted and stationary.
        assert!(should_rescan_after_miss(false, true, origin, origin, 0));
        assert!(!should_rescan_after_miss(false, false, origin, origin, 0));
        // Matched scan stays cached while moving quickly across a gap between words.
        assert!(!should_rescan_after_miss(true, true, origin, origin, 0));
        assert!(!should_rescan_after_miss(true, false, origin, moved, 160));
        // Matched scan rescans once cursor dwells on empty space past the delay.
        assert!(should_rescan_after_miss(
            true,
            false,
            origin,
            moved,
            MATCHED_MISS_RESCAN_DELAY_MS
        ));
    }

    #[test]
    fn movement_restarts_the_scale_retry_sequence() {
        assert_eq!(next_retry_attempt(0, false), 1);
        assert_eq!(next_retry_attempt(1, false), 2);
        assert_eq!(next_retry_attempt(1, true), 0);
    }

    #[test]
    fn hover_candidate_requires_two_matching_reads_or_the_retry_limit() {
        assert!(should_continue_hover_refresh(0, 0));
        assert!(!hover_candidate_is_ready(1, 0));

        let stable = next_stable_hover_refreshes(0, true);
        assert_eq!(stable, 1);
        assert!(should_continue_hover_refresh(1, stable));
        assert!(!hover_candidate_is_ready(stable, 1));

        let stable = next_stable_hover_refreshes(stable, true);
        assert_eq!(stable, 2);
        assert!(hover_candidate_is_ready(stable, 2));
        assert!(!should_continue_hover_refresh(2, stable));

        let changed = next_stable_hover_refreshes(stable, false);
        assert_eq!(changed, 1);
        assert!(should_continue_hover_refresh(3, changed));
        assert!(!hover_candidate_is_ready(changed, 3));
        assert!(hover_candidate_is_ready(changed, 8));
        assert!(!should_continue_hover_refresh(8, 0));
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
