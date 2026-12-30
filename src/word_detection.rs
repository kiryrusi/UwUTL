#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PointF {
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RectF {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RecognizedWord {
    pub text: String,
    pub bounds: RectF,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RecognizedLine {
    pub text: String,
    pub words: Vec<RecognizedWord>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WordSelection {
    pub word: String,
    pub context: String,
}

#[cfg(test)]
pub fn select_word(
    lines: &[RecognizedLine],
    cursor: PointF,
    fallback_radius: f32,
) -> Option<WordSelection> {
    select_word_scaled(lines, cursor, fallback_radius, 1.0)
}

pub fn select_word_scaled(
    lines: &[RecognizedLine],
    cursor: PointF,
    fallback_radius: f32,
    scale: f32,
) -> Option<WordSelection> {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let mut closest: Option<(bool, f32, WordSelection)> = None;
    let mut ambiguous = false;
    let max_distance_squared = fallback_radius * fallback_radius;

    for line in lines {
        for word in &line.words {
            let word_text = clean_word(&word.text);
            if word_text.is_empty() {
                continue;
            }
            let bounds = expanded_hit_bounds(word.bounds, scale);
            let contains_cursor = contains(bounds, cursor);
            let distance_squared = if contains_cursor {
                squared_distance_to_center(cursor, bounds)
            } else {
                squared_distance_to_rect(cursor, bounds)
            };
            if !contains_cursor && distance_squared > max_distance_squared {
                continue;
            }
            let selection = WordSelection {
                word: complete_word_from_line(&word_text, &line.text),
                context: line.text.trim().to_owned(),
            };

            match closest.as_ref() {
                None => {
                    closest = Some((contains_cursor, distance_squared, selection));
                    ambiguous = false;
                }
                Some((best_contains_cursor, best_distance, _))
                    if (contains_cursor && !best_contains_cursor)
                        || (contains_cursor == *best_contains_cursor
                            && distance_squared < *best_distance) =>
                {
                    closest = Some((contains_cursor, distance_squared, selection));
                    ambiguous = false;
                }
                Some((best_contains_cursor, best_distance, best_selection))
                    if contains_cursor == *best_contains_cursor
                        && distance_squared == *best_distance
                        && selection != *best_selection =>
                {
                    ambiguous = true;
                }
                _ => {}
            }
        }
    }

    if ambiguous {
        None
    } else {
        closest.map(|(_, _, selection)| selection)
    }
}

fn contains(rect: RectF, point: PointF) -> bool {
    point.x >= rect.left && point.x < rect.right && point.y >= rect.top && point.y < rect.bottom
}

fn squared_distance_to_center(point: PointF, rect: RectF) -> f32 {
    let dx = point.x - (rect.left + rect.right) / 2.0;
    let dy = point.y - (rect.top + rect.bottom) / 2.0;
    dx.mul_add(dx, dy * dy)
}

fn squared_distance_to_rect(point: PointF, rect: RectF) -> f32 {
    let dx = if point.x < rect.left {
        rect.left - point.x
    } else if point.x > rect.right {
        point.x - rect.right
    } else {
        0.0
    };
    let dy = if point.y < rect.top {
        rect.top - point.y
    } else if point.y > rect.bottom {
        point.y - rect.bottom
    } else {
        0.0
    };
    dx.mul_add(dx, dy * dy)
}

fn clean_word(text: &str) -> String {
    if text.contains(['\u{FFFD}', '\u{2022}', '\u{00B7}', '\u{25E6}', '\u{25AA}', '\u{25AB}']) {
        return String::new();
    }
    text.trim_matches(|character: char| !character.is_alphanumeric())
        .to_owned()
}

fn expanded_hit_bounds(bounds: RectF, scale: f32) -> RectF {
    let screen_height = (bounds.bottom - bounds.top) / scale;
    let padding = if screen_height.is_finite() && screen_height > 0.0 {
        (screen_height * 0.2).clamp(1.0, 4.0) * scale
    } else {
        0.0
    };
    RectF {
        left: bounds.left - padding,
        top: bounds.top - padding,
        right: bounds.right + padding,
        bottom: bounds.bottom + padding,
    }
}

fn complete_word_from_line(word: &str, line: &str) -> String {
    let tokens = line
        .split_whitespace()
        .map(clean_word)
        .filter(|token| !token.is_empty())
        .collect::<Vec<_>>();

    let word_lower = word.to_lowercase();
    if tokens.iter().any(|token| token.to_lowercase() == word_lower) {
        return word.to_owned();
    }

    let word_char_count = word_lower.chars().count();
    let mut candidates = tokens.into_iter().filter(|token| {
        let token_lower = token.to_lowercase();
        token_lower.chars().count() > word_char_count && token_lower.starts_with(&word_lower)
    });
    match (candidates.next(), candidates.next()) {
        (Some(candidate), None) => candidate,
        _ => word.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_lines() -> Vec<RecognizedLine> {
        vec![RecognizedLine {
            text: "Open the rusty gate".to_owned(),
            words: vec![
                RecognizedWord {
                    text: "Open".to_owned(),
                    bounds: RectF {
                        left: 0.0,
                        top: 0.0,
                        right: 40.0,
                        bottom: 20.0,
                    },
                },
                RecognizedWord {
                    text: "rusty".to_owned(),
                    bounds: RectF {
                        left: 50.0,
                        top: 0.0,
                        right: 95.0,
                        bottom: 20.0,
                    },
                },
            ],
        }]
    }

    #[test]
    fn selects_the_word_under_the_cursor_and_keeps_line_context() {
        let selected = select_word(&sample_lines(), PointF { x: 70.0, y: 10.0 }, 24.0).unwrap();
        assert_eq!(selected.word, "rusty");
        assert_eq!(selected.context, "Open the rusty gate");
    }

    #[test]
    fn uses_nearby_word_only_inside_the_fallback_radius() {
        let selected = select_word(&sample_lines(), PointF { x: 98.0, y: 10.0 }, 4.0).unwrap();
        assert_eq!(selected.word, "rusty");
        assert!(select_word(&sample_lines(), PointF { x: 120.0, y: 10.0 }, 4.0).is_none());
    }

    #[test]
    fn selects_words_just_outside_the_ocr_box_using_text_sized_padding() {
        let selected = select_word(&sample_lines(), PointF { x: 41.0, y: 22.0 }, 0.0).unwrap();
        assert_eq!(selected.word, "Open");
    }

    #[test]
    fn refuses_ambiguous_nearest_word_in_a_gap() {
        assert!(select_word(&sample_lines(), PointF { x: 45.0, y: 10.0 }, 6.0).is_none());
    }

    #[test]
    fn selects_the_nearest_center_when_word_bounds_overlap() {
        let mut lines = sample_lines();
        lines[0].words[1].bounds.left = 30.0;

        let selected = select_word(&lines, PointF { x: 35.0, y: 10.0 }, 0.0).unwrap();
        assert_eq!(selected.word, "Open");
    }

    #[test]
    fn ignores_ocr_tokens_that_are_only_punctuation() {
        let lines = vec![RecognizedLine {
            text: "...".to_owned(),
            words: vec![RecognizedWord {
                text: "...".to_owned(),
                bounds: RectF {
                    left: 0.0,
                    top: 0.0,
                    right: 20.0,
                    bottom: 20.0,
                },
            }],
        }];
        assert!(select_word(&lines, PointF { x: 10.0, y: 10.0 }, 0.0).is_none());
    }

    #[test]
    fn ignores_words_with_ocr_replacement_characters() {
        let lines = vec![RecognizedLine {
            text: "These ru�ns are old".to_owned(),
            words: vec![RecognizedWord {
                text: "ru�ns".to_owned(),
                bounds: RectF {
                    left: 0.0,
                    top: 0.0,
                    right: 40.0,
                    bottom: 20.0,
                },
            }],
        }];
        assert!(select_word(&lines, PointF { x: 20.0, y: 10.0 }, 0.0).is_none());
    }

    #[test]
    fn ignores_words_occluded_by_cursor_bullet_artifacts() {
        let lines = vec![RecognizedLine {
            text: "What bad tim•ng...!".to_owned(),
            words: vec![RecognizedWord {
                text: "tim•ng".to_owned(),
                bounds: RectF {
                    left: 0.0,
                    top: 0.0,
                    right: 40.0,
                    bottom: 20.0,
                },
            }],
        }];
        assert!(select_word(&lines, PointF { x: 20.0, y: 10.0 }, 0.0).is_none());
    }

    #[test]
    fn completes_a_partial_ocr_word_from_its_unique_line_token() {
        let lines = vec![RecognizedLine {
            text: "Ursus decided to abandon this place".to_owned(),
            words: vec![RecognizedWord {
                text: "aba".to_owned(),
                bounds: RectF {
                    left: 0.0,
                    top: 0.0,
                    right: 40.0,
                    bottom: 20.0,
                },
            }],
        }];

        let selected = select_word(&lines, PointF { x: 20.0, y: 10.0 }, 0.0).unwrap();
        assert_eq!(selected.word, "abandon");
    }

    #[test]
    fn keeps_partial_ocr_word_when_line_has_ambiguous_prefixes() {
        let lines = vec![RecognizedLine {
            text: "The hat had a handle".to_owned(),
            words: vec![RecognizedWord {
                text: "ha".to_owned(),
                bounds: RectF {
                    left: 0.0,
                    top: 0.0,
                    right: 20.0,
                    bottom: 20.0,
                },
            }],
        }];

        let selected = select_word(&lines, PointF { x: 10.0, y: 10.0 }, 0.0).unwrap();
        assert_eq!(selected.word, "ha");
    }

    #[test]
    fn scaled_hit_bounds_match_in_screen_pixels_across_scales() {
        let lines_2x = vec![RecognizedLine {
            text: "word".to_owned(),
            words: vec![RecognizedWord {
                text: "word".to_owned(),
                bounds: RectF {
                    left: 0.0,
                    top: 0.0,
                    right: 80.0,
                    bottom: 32.0,
                },
            }],
        }];
        let lines_1x = vec![RecognizedLine {
            text: "word".to_owned(),
            words: vec![RecognizedWord {
                text: "word".to_owned(),
                bounds: RectF {
                    left: 0.0,
                    top: 0.0,
                    right: 40.0,
                    bottom: 16.0,
                },
            }],
        }];

        // 3 screen px outside bottom edge: 16 * 0.2 = 3.2 screen px padding -> hit on both 1x and 2x.
        assert!(select_word_scaled(&lines_1x, PointF { x: 20.0, y: 19.0 }, 0.0, 1.0).is_some());
        assert!(select_word_scaled(&lines_2x, PointF { x: 40.0, y: 38.0 }, 0.0, 2.0).is_some());
        // 3.5 screen px outside bottom edge -> miss on both 1x and 2x.
        assert!(select_word_scaled(&lines_1x, PointF { x: 20.0, y: 19.5 }, 0.0, 1.0).is_none());
        assert!(select_word_scaled(&lines_2x, PointF { x: 40.0, y: 39.0 }, 0.0, 2.0).is_none());
    }

    #[test]
    fn completes_unicode_prefix_without_byte_slice_mismatch() {
        let lines = vec![RecognizedLine {
            text: "Überfall in the town".to_owned(),
            words: vec![RecognizedWord {
                text: "üb".to_owned(),
                bounds: RectF {
                    left: 0.0,
                    top: 0.0,
                    right: 20.0,
                    bottom: 20.0,
                },
            }],
        }];

        let selected = select_word(&lines, PointF { x: 10.0, y: 10.0 }, 0.0).unwrap();
        assert_eq!(selected.word, "Überfall");
    }
}
