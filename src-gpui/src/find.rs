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
    let bytes = haystack.as_bytes();
    let query = query.as_bytes();
    let mut found = Vec::new();
    let mut start = 0;
    while start + query.len() <= bytes.len() {
        // Both ends have to sit on a char boundary, or a match would slice a
        // character in half and the caller could not highlight it.
        if haystack.is_char_boundary(start)
            && haystack.is_char_boundary(start + query.len())
            && bytes[start..start + query.len()].eq_ignore_ascii_case(query)
        {
            found.push(Match {
                start,
                end: start + query.len(),
            });
            start += query.len();
        } else {
            start += 1;
        }
    }
    found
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
    format!("{} of {}", active.map_or(1, |index| index + 1), count)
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
}
