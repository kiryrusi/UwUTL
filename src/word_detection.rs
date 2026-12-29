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

pub fn select_word(
    lines: &[RecognizedLine],
    cursor: PointF,
    fallback_radius: f32,
) -> Option<WordSelection> {
    let mut closest: Option<(bool, f32, WordSelection)> = None;
    let mut ambiguous = false;
    let max_distance_squared = fallback_radius * fallback_radius;

    for line in lines {
        for word in &line.words {
            let word_text = clean_word(&word.text);
            if word_text.is_empty() {
                continue;
            }
            let contains_cursor = contains(word.bounds, cursor);
            let distance_squared = if contains_cursor {
                squared_distance_to_center(cursor, word.bounds)
            } else {
                squared_distance_to_rect(cursor, word.bounds)
            };
            if !contains_cursor && distance_squared > max_distance_squared {
                continue;
            }
            let selection = WordSelection {
                word: word_text,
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
    if text.contains('\u{FFFD}') {
        return String::new();
    }
    text.trim_matches(|character: char| !character.is_alphanumeric())
        .to_owned()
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
}
