//! A small, allocation-light fuzzy matcher in the spirit of Zed's file finder.
//!
//! Every whitespace-separated word of the query must appear in the candidate
//! as a (case-insensitive) subsequence. Matches at word boundaries and runs of
//! consecutive characters score higher; gaps cost a little.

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
fn score_word(word: &[char], cand: &[char]) -> Option<i64> {
    if word.is_empty() {
        return Some(0);
    }
    // Try every start position of the first char and keep the best greedy run;
    // candidates are short (titles/URLs), so this stays cheap.
    let mut best: Option<i64> = None;
    for start in 0..cand.len() {
        if cand[start] != word[0] {
            continue;
        }
        let mut score = 0;
        let mut ci = start;
        let mut last: Option<usize> = None;
        let mut ok = true;
        for &wc in word {
            let mut found = None;
            while ci < cand.len() {
                if cand[ci] == wc {
                    found = Some(ci);
                    break;
                }
                ci += 1;
            }
            let Some(i) = found else {
                ok = false;
                break;
            };
            score += BASE;
            if i == 0 {
                score += BONUS_START;
            } else if is_boundary(cand[i - 1]) {
                score += BONUS_BOUNDARY;
            }
            match last {
                Some(l) if l + 1 == i => score += BONUS_CONSECUTIVE,
                Some(l) => score -= ((i - l - 1) as i64 * GAP_PENALTY).min(MAX_GAP_PENALTY),
                None => score -= (i as i64 / 4).min(MAX_GAP_PENALTY),
            }
            last = Some(i);
            ci = i + 1;
        }
        if ok {
            best = Some(best.map_or(score, |b: i64| b.max(score)));
        }
    }
    best
}

/// Pre-processed query, so we lowercase/split once per keystroke.
pub struct Query {
    words: Vec<Vec<char>>,
}

impl Query {
    pub fn new(q: &str) -> Self {
        Self {
            words: q
                .split_whitespace()
                .map(|w| w.to_lowercase().chars().collect())
                .collect(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    pub fn score(&self, candidate: &str) -> Option<i64> {
        if self.words.is_empty() {
            return Some(0);
        }
        let cand: Vec<char> = candidate.to_lowercase().chars().collect();
        let mut total = 0;
        for w in &self.words {
            total += score_word(w, &cand)?;
        }
        Some(total)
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
}
