//! Literal search over response text: case-insensitive, non-overlapping, and
//! aware that the caller slices a UTF-8 body.

/// One match, as byte offsets into the haystack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Match {
    pub start: usize,
    pub end: usize,
}

/// Every match in reading order. The query is matched literally, never as a
/// pattern, and an empty query matches nothing.
pub fn matches(haystack: &str, query: &str) -> Vec<Match> {
    if query.is_empty() {
        return Vec::new();
    }
    let wanted = query.chars().count();
    let mut found = Vec::new();
    let mut cursor = haystack.char_indices();
    while let Some((start, _)) = cursor.next() {
        // `cursor` now points at the second character. Counting `wanted - 1`
        // more from there lands on the first character past the candidate,
        // which is its end byte offset. Cloned iterators are cheap: response
        // bodies can be 512 KiB and this runs on every keystroke.
        let end = cursor
            .clone()
            .nth(wanted - 1)
            .map_or(haystack.len(), |(at, _)| at);
        if eq_ignore_case(&haystack[start..end], query) {
            found.push(Match { start, end });
            // Non-overlapping: skip the rest of the match.
            for _ in 0..wanted - 1 {
                cursor.next();
            }
        }
    }
    found
}

/// Case-insensitive equality that folds non-ASCII too, so `ä` finds `Ä`. The
/// comparison is char-by-char so both sides keep their length and the caller's
/// byte offsets stay exact.
fn eq_ignore_case(left: &str, right: &str) -> bool {
    let mut left = left.chars();
    let mut right = right.chars();
    loop {
        match (left.next(), right.next()) {
            (None, None) => return true,
            (Some(a), Some(b)) => {
                if a == b {
                    continue;
                }
                let mut folded_left = a.to_lowercase();
                let mut folded_right = b.to_lowercase();
                if folded_left.next() != folded_right.next()
                    || folded_left.next().is_some()
                    || folded_right.next().is_some()
                {
                    return false;
                }
            }
            _ => return false,
        }
    }
}

/// The next active match, wrapping at both ends. `None` when there is nothing
/// to step through.
pub fn step(active: Option<usize>, count: usize, forward: bool) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let Some(current) = active else {
        return Some(if forward { 0 } else { count - 1 });
    };
    Some(if forward {
        (current + 1) % count
    } else {
        (current + count - 1) % count
    })
}

/// What the find bar shows beside the input.
pub fn label(active: Option<usize>, count: usize, query: &str) -> String {
    if query.is_empty() {
        return String::new();
    }
    if count == 0 {
        return "No matches".to_owned();
    }
    // `active` can outlive a narrowing query; clamp it rather than print "4 of 1".
    let position = active.map_or(1, |index| index.min(count - 1) + 1);
    format!("{position} of {count}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_are_case_insensitive_and_non_overlapping() {
        assert_eq!(
            matches("aaaa", "aa"),
            vec![Match { start: 0, end: 2 }, Match { start: 2, end: 4 }]
        );
        assert_eq!(matches("AbC abc", "abc").len(), 2);
        assert!(matches("abc", "").is_empty());
    }

    #[test]
    fn matches_do_not_treat_the_query_as_a_pattern() {
        assert_eq!(matches("a.c abc", "."), vec![Match { start: 1, end: 2 }]);
        assert!(matches("abc", ".*").is_empty());
    }

    #[test]
    fn step_wraps_in_both_directions() {
        assert_eq!(step(None, 3, true), Some(0));
        assert_eq!(step(Some(0), 3, false), Some(2));
        assert_eq!(step(Some(2), 3, true), Some(0));
        assert_eq!(step(None, 0, true), None);
    }

    #[test]
    fn label_reports_progress_and_empty_states() {
        assert_eq!(label(None, 0, ""), "");
        assert_eq!(label(None, 0, "zzz"), "No matches");
        assert_eq!(label(Some(2), 12, "abc"), "3 of 12");
    }

    #[test]
    fn label_clamps_an_active_index_left_over_from_a_longer_query() {
        assert_eq!(label(Some(3), 1, "x"), "1 of 1");
        assert_eq!(label(Some(9), 4, "x"), "4 of 4");
    }

    #[test]
    fn matches_fold_non_ascii_case() {
        assert_eq!(matches("Ärger", "ärger").len(), 1);
        assert_eq!(matches("café", "CAFÉ"), vec![Match { start: 0, end: 5 }]);
        // Folding must not shift the offsets of the text that follows.
        assert_eq!(matches("ßx", "x"), vec![Match { start: 2, end: 3 }]);
    }
}
