//! Suggestions for the word being typed, as a phone keyboard offers them: corrections of a
//! misspelled word and completions of a word being written, in the language of the word's run.
//!
//! Corrections come from the run language's dictionary ([`wordcraft_proof::suggest_in`]);
//! completions from the words already in the same story that start with what was typed and are
//! spelled correctly in that language, the most frequent first.

use std::collections::HashMap;

use serde_json::{Value, json};
use wordcraft_doc::Pos;
use wordcraft_proof::ProofLang;

use super::{CmdError, CmdResult, Selection, Session, p, pos_json, sel_result};

/// Longest word, in bytes, that gets suggestions: past it a word is not being typed by hand,
/// and dictionary suggestions get slow.
const MAX_WORD_BYTES: usize = 64;
/// Text of the story scanned for completions, at most: a long document still answers at once.
const MAX_SCAN_BYTES: usize = 4 << 20;
/// Document words, most frequent first, whose spelling is checked as completions.
const MAX_COMPLETION_CHECKS: usize = 24;
/// Dictionary corrections asked for before they are merged with completions.
const DICTIONARY_SUGGESTIONS: usize = 8;

/// The word at the caret and what to offer for it.
#[derive(Clone, Debug, PartialEq)]
pub struct TypingSuggestions {
    /// The word as typed.
    pub word: String,
    pub start: Pos,
    pub end: Pos,
    /// The language of the word's run (its proofing language).
    pub lang: ProofLang,
    /// Whether the word is misspelled in [`Self::lang`].
    pub misspelled: bool,
    /// Best first; never the word itself.
    pub suggestions: Vec<String>,
}

/// The word the caret touches (or the one word the selection covers), with its range and run
/// language. None in text left unchecked (hyperlinks, hidden text, "Do not check spelling").
pub(crate) fn word_at_caret(s: &Session) -> Option<(Pos, Pos, String, ProofLang)> {
    let (a, b) = s.sel.ordered();
    if a.story != b.story || a.path != b.path {
        return None;
    }
    let para = s.doc.para_at(&s.sel.focus)?;
    if para.text.len() > 100_000 {
        return None;
    }
    let text = wordcraft_layout::para::proof_text(para);
    let (ws, we) = wordcraft_proof::words(&text).into_iter().find(|&(ws, we)| ws <= a.off && b.off <= we)?;
    // A selection names a word only when it is exactly that word.
    if !s.sel.is_collapsed() && (a.off, b.off) != (ws, we) {
        return None;
    }
    let word = text.get(ws..we)?;
    if word.len() > MAX_WORD_BYTES || !word.chars().any(char::is_alphabetic) {
        return None;
    }
    let runs = wordcraft_layout::para::proof_runs(&s.doc, para, None);
    if runs.iter().any(|r| r.skip && r.range.start < we && ws < r.range.end) {
        return None;
    }
    let lang = runs.iter().find(|r| r.range.start <= ws && ws < r.range.end).map(|r| r.lang).unwrap_or_default();
    let at = |off| Pos { story: a.story, path: a.path.clone(), off };
    Some((at(ws), at(we), word.to_string(), lang))
}

/// Suggestions for the word at the caret, at most `max`; None when the caret is not on a word.
pub fn typing_suggestions(s: &Session, max: usize) -> Option<TypingSuggestions> {
    let (start, end, word, lang) = word_at_caret(s)?;
    let opts = s.prefs.spelling();
    let misspelled = s.prefs.check_spelling && !wordcraft_proof::is_correct_in_with(&word, lang, &opts);
    let corrections = if misspelled { wordcraft_proof::suggest_in(&word, DICTIONARY_SUGGESTIONS, lang) } else { Vec::new() };
    let completions = completions(s, &start, &word, lang, &opts);
    let suggestions = merge(&word, corrections, completions, max);
    Some(TypingSuggestions { word, start, end, lang, misspelled, suggestions })
}

/// Words of `word`'s story longer than it and starting with it (ignoring case), spelled
/// correctly in `lang`, most frequent first and then alphabetically.
fn completions(s: &Session, at: &Pos, word: &str, lang: ProofLang, opts: &wordcraft_proof::Options) -> Vec<String> {
    let prefix = word.to_lowercase();
    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut scanned = 0usize;
    for path in s.doc.para_paths(at.story) {
        let Some(para) = s.doc.para(at.story, &path) else { continue };
        scanned = scanned.saturating_add(para.text.len());
        if scanned > MAX_SCAN_BYTES {
            break;
        }
        for (a, b) in wordcraft_proof::words(&para.text) {
            let Some(w) = para.text.get(a..b) else { continue };
            // The word being typed is no completion of itself (`path`'s own copy of it included).
            if w.len() > word.len() && w.len() <= MAX_WORD_BYTES && w.to_lowercase().starts_with(&prefix) {
                *counts.entry(w.to_lowercase()).or_default() += 1;
            }
        }
    }
    let mut ranked: Vec<(String, usize)> = counts.into_iter().collect();
    ranked.sort_unstable_by(|(w1, c1), (w2, c2)| c2.cmp(c1).then_with(|| w1.cmp(w2)));
    ranked
        .into_iter()
        .take(MAX_COMPLETION_CHECKS)
        .map(|(w, _)| w)
        // A lowercased proper noun is checked as it was most often written.
        .filter(|w| wordcraft_proof::is_correct_in_with(w, lang, opts) || wordcraft_proof::is_correct_in_with(&capitalized(w), lang, opts))
        .map(|w| if wordcraft_proof::is_correct_in_with(&w, lang, opts) { w } else { capitalized(&w) })
        .collect()
}

/// Completions from the document first (the words this author writes), then corrections that
/// start like the word (they complete it too), then the other corrections; each in the word's
/// case, never the word itself, no repeats.
fn merge(word: &str, corrections: Vec<String>, completions: Vec<String>, max: usize) -> Vec<String> {
    let prefix = word.to_lowercase();
    let (completing, other): (Vec<String>, Vec<String>) = corrections.into_iter().partition(|c| c.to_lowercase().starts_with(&prefix));
    let mut out: Vec<String> = Vec::with_capacity(max);
    for candidate in completions.into_iter().chain(completing).chain(other) {
        if out.len() >= max {
            break;
        }
        let candidate = in_case_of(word, &candidate);
        if candidate != word && !candidate.trim().is_empty() && !out.iter().any(|o| o.to_lowercase() == candidate.to_lowercase()) {
            out.push(candidate);
        }
    }
    out
}

fn capitalized(w: &str) -> String {
    let mut chars = w.chars();
    chars.next().map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}

/// `candidate` in `word`'s case: all capitals for a word of capitals, a capital first letter for
/// a capitalized word, otherwise as the dictionary or the document spells it.
fn in_case_of(word: &str, candidate: &str) -> String {
    let letters: Vec<char> = word.chars().filter(|c| c.is_alphabetic()).collect();
    if letters.len() > 1 && letters.iter().all(|c| c.is_uppercase()) {
        candidate.to_uppercase()
    } else if letters.first().is_some_and(|c| c.is_uppercase()) {
        capitalized(candidate)
    } else {
        candidate.to_string()
    }
}

/// `review.typingSuggestions`.
pub(super) fn suggestions_command(s: &mut Session, v: &Value) -> CmdResult {
    let max = p::u64(v, "max").map_or(3, |m| m.clamp(1, 20) as usize);
    Ok(typing_suggestions(s, max).map_or(Value::Null, |t| {
        json!({
            "word": t.word, "start": pos_json(&t.start), "end": pos_json(&t.end), "lang": t.lang.tag(),
            "misspelled": t.misspelled, "suggestions": t.suggestions,
        })
    }))
}

/// `review.replaceWord`: replaces the word at the caret with `text`, as typing would, then adds a
/// space unless one (or punctuation) already follows or `space` is false.
pub(super) fn replace_word(s: &mut Session, v: &Value) -> CmdResult {
    let text = p::req_str(v, "text")?.to_string();
    if text.trim().is_empty() || text.chars().any(char::is_control) {
        return Err(CmdError::Params("`text` must be a word: not empty, no line breaks or control characters".into()));
    }
    let (a, b, _, _) = word_at_caret(s).ok_or_else(|| CmdError::Failed("no word at the caret".into()))?;
    let next = s.doc.para_at(&b).and_then(|p| p.text.get(b.off..)).and_then(|t| t.chars().next());
    let space = p::bool(v, "space").unwrap_or(true) && next.is_none_or(|c| !c.is_whitespace() && !c.is_ascii_punctuation() && !"…»”’)".contains(c));
    s.sel = Selection { anchor: a, focus: b };
    super::super::type_text(s, &if space { format!("{text} ") } else { text })?;
    sel_result(s)
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use wordcraft_doc::Document;

    use super::*;

    fn session(text: &str) -> Session {
        let mut s = Session::new(Document::new());
        s.run("document.setText", &json!({"text": text})).unwrap();
        s
    }

    fn caret_at_end(s: &mut Session) {
        s.run("caret.docEnd", &json!({})).unwrap();
    }

    #[test]
    fn a_misspelled_word_gets_corrections_in_its_language() {
        let mut s = session("recieve");
        s.run("review.language", &json!({"lang": "en-US", "scope": "document"})).unwrap();
        caret_at_end(&mut s);
        let t = typing_suggestions(&s, 3).unwrap();
        assert!(t.misspelled);
        assert!(!t.suggestions.is_empty() && t.suggestions.len() <= 3);
        assert!(t.suggestions.iter().all(|w| w != "recieve"));
        assert!(t.suggestions.iter().any(|w| w == "receive"), "{:?}", t.suggestions);
    }

    #[test]
    fn a_word_being_typed_is_completed_from_the_document() {
        let mut s = session("Encyclopedia articles. Encyclopedia readers. Enc");
        s.run("review.language", &json!({"lang": "en-US", "scope": "document"})).unwrap();
        caret_at_end(&mut s);
        let t = typing_suggestions(&s, 3).unwrap();
        assert_eq!(t.word, "Enc");
        assert_eq!(t.suggestions.first().map(String::as_str), Some("Encyclopedia"));
    }

    /// A word in a language WordCraft doesn't proof is never "corrected" with another
    /// language's dictionary.
    #[test]
    fn suggestions_follow_the_language_of_the_word() {
        let mut s = session("helo");
        s.run("review.language", &json!({"lang": "en-US", "scope": "document"})).unwrap();
        caret_at_end(&mut s);
        assert!(typing_suggestions(&s, 3).unwrap().misspelled);
        s.run("review.language", &json!({"lang": "de-DE", "scope": "document"})).unwrap();
        caret_at_end(&mut s);
        let t = typing_suggestions(&s, 3).unwrap();
        assert!(!t.misspelled);
        assert!(t.suggestions.is_empty(), "{:?}", t.suggestions);
    }

    #[test]
    fn replacing_the_word_keeps_the_rest_and_adds_one_space() {
        let mut s = session("I like ths");
        caret_at_end(&mut s);
        s.run("review.replaceWord", &json!({"text": "this"})).unwrap();
        assert_eq!(s.doc.plain_text(wordcraft_doc::StoryRef::Body).trim_end_matches('\n'), "I like this ");
        // Undo takes the replacement back.
        s.run("edit.undo", &json!({})).unwrap();
        assert!(s.doc.plain_text(wordcraft_doc::StoryRef::Body).contains("ths"));
    }

    #[test]
    fn no_space_is_added_before_punctuation() {
        let mut s = session("ths.");
        s.run("caret.docStart", &json!({})).unwrap();
        s.run("review.replaceWord", &json!({"text": "this"})).unwrap();
        assert!(s.doc.plain_text(wordcraft_doc::StoryRef::Body).starts_with("this."));
    }

    #[test]
    fn a_caret_between_words_has_no_suggestions() {
        let mut s = session("one  two");
        s.sel = Selection::caret(Pos { story: wordcraft_doc::StoryRef::Body, path: s.sel.focus.path.clone(), off: 4 });
        assert!(typing_suggestions(&s, 3).is_none());
        assert!(s.run("review.replaceWord", &json!({"text": "x"})).is_err());
    }

    #[test]
    fn the_case_of_the_typed_word_is_kept() {
        assert_eq!(merge("THS", vec!["this".into()], vec![], 3), vec!["THIS".to_string()]);
        assert_eq!(merge("Ths", vec!["this".into()], vec![], 3), vec!["This".to_string()]);
    }
}
