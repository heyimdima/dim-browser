//! A small fuzzy matcher in the spirit of Zed's file finder.
//!
//! Every whitespace-separated word of the query must appear in the candidate
//! as a (case-insensitive) subsequence. Matches at word boundaries and runs of
//! consecutive characters score higher; gaps cost a little.
//!
//! It runs over the whole history at every key press, so scoring allocates
//! nothing: candidates are lowercased into buffers that are used again.

use std::cell::RefCell;

const BONUS_START: i64 = 16;
const BONUS_BOUNDARY: i64 = 10;
const BONUS_CONSECUTIVE: i64 = 8;
const BASE: i64 = 4;
const GAP_PENALTY: i64 = 1;
const MAX_GAP_PENALTY: i64 = 12;

fn is_boundary(prev: char) -> bool {
    matches!(prev, ' ' | '/' | '.' | '-' | '_' | ':' | '?' | '=' | '&' | '#' | '—')
}

/// Score one query word against the candidate (both already lowercase).
fn score_word<T: Copy + PartialEq + Into<char>>(word: &[T], cand: &[T]) -> Option<i64> {
    let Some(&first) = word.first() else { return Some(0) };
    // Try every start position of the first letter and keep the best greedy
    // run; candidates are short (titles and addresses), so this stays cheap.
    let mut best: Option<i64> = None;
    for start in 0..cand.len() {
        if cand[start] != first {
            continue;
        }
        // What does not fit in the text from here will not from further on.
        let Some(score) = score_from(word, cand, start) else { break };
        best = Some(best.map_or(score, |b| b.max(score)));
    }
    best
}

fn score_from<T: Copy + PartialEq + Into<char>>(word: &[T], cand: &[T], start: usize) -> Option<i64> {
    let mut score = 0;
    let mut next = start;
    let mut last: Option<usize> = None;
    for w in word {
        let i = next + cand[next..].iter().position(|c| c == w)?;
        score += BASE;
        if i == 0 {
            score += BONUS_START;
        } else if is_boundary(cand[i - 1].into()) {
            score += BONUS_BOUNDARY;
        }
        match last {
            Some(l) if l + 1 == i => score += BONUS_CONSECUTIVE,
            Some(l) => score -= ((i - l - 1) as i64 * GAP_PENALTY).min(MAX_GAP_PENALTY),
            None => score -= (i as i64 / 4).min(MAX_GAP_PENALTY),
        }
        last = Some(i);
        next = i + 1;
    }
    Some(score)
}

/// A query, lowercased and split once per key press.
pub struct Query {
    words: Vec<Vec<char>>,
    /// The same words as bytes, for plain English candidates; none if the
    /// query has other letters, which such a candidate cannot match.
    ascii: Option<Vec<Vec<u8>>>,
    bytes: RefCell<Vec<u8>>,
    chars: RefCell<Vec<char>>,
}

impl Query {
    pub fn new(q: &str) -> Self {
        let words: Vec<String> = q.split_whitespace().map(str::to_lowercase).collect();
        Self {
            ascii: words.iter().all(|w| w.is_ascii()).then(|| words.iter().map(|w| w.clone().into_bytes()).collect()),
            words: words.iter().map(|w| w.chars().collect()).collect(),
            bytes: RefCell::default(),
            chars: RefCell::default(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    pub fn score(&self, candidate: &str) -> Option<i64> {
        self.score_two(candidate, "")
    }

    /// Score two texts as if they were one with a space between.
    pub fn score_two(&self, a: &str, b: &str) -> Option<i64> {
        if self.words.is_empty() {
            return Some(0);
        }
        let space = if b.is_empty() { "" } else { " " };
        if a.is_ascii() && b.is_ascii() {
            let words = self.ascii.as_ref()?;
            let mut hay = self.bytes.borrow_mut();
            hay.clear();
            hay.extend([a, space, b].iter().flat_map(|s| s.bytes()).map(|c| c.to_ascii_lowercase()));
            return words.iter().map(|w| score_word(w, &hay)).sum();
        }
        let mut hay = self.chars.borrow_mut();
        hay.clear();
        hay.extend([a, space, b].iter().flat_map(|s| s.chars()).flat_map(char::to_lowercase));
        self.words.iter().map(|w| score_word(w, &hay)).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subsequence_required() {
        let q = Query::new("gthb");
        assert!(q.score("github.com").is_some());
        assert!(q.score("gitlab.com").is_none());
    }

    #[test]
    fn prefers_boundaries_and_runs() {
        let q = Query::new("new tab");
        let a = q.score("New Tab").unwrap();
        let b = q.score("reNEW the TABle").unwrap();
        assert!(a > b, "{a} <= {b}");

        let q = Query::new("rel");
        assert!(q.score("Reload").unwrap() > q.score("Hard reload page").unwrap());
    }

    #[test]
    fn multi_word_any_order() {
        let q = Query::new("docs rust");
        assert!(q.score("The Rust Programming Language — doc.rust-lang.org/docs").is_some());
    }

    #[test]
    fn other_alphabets() {
        assert!(Query::new("ПРИ").score("Привет").is_some());
        assert!(Query::new("при").score("hello").is_none());
        assert!(Query::new("hel").score("Hello — Привет").is_some());
    }

    #[test]
    fn two_texts_are_one() {
        let q = Query::new("rust org");
        assert_eq!(q.score_two("Rust", "rust-lang.org"), q.score("Rust rust-lang.org"));
        assert!(Query::new("nothing here").score_two("Rust", "rust-lang.org").is_none());
    }
}
