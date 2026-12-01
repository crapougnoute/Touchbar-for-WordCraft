//! Suggestions in the proofing language at the caret, never in the interface language.
//! WordCraft uses the active dictionary for corrections and completions from the story.
//! At a sentence start, known opener words can also be offered without a dictionary, and after a
//! space mid-sentence, likely next words from the story and a small curated list.

mod next_words;
mod starters;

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
    /// The word as typed; empty at an empty caret (a sentence start or after a space), where
    /// `start == end`.
    pub word: String,
    pub start: Pos,
    pub end: Pos,
    /// The proofing language of the word being revisited, or the language used for typing.
    pub lang: ProofLang,
    /// Whether the word is misspelled in [`Self::lang`].
    pub misspelled: bool,
    /// Best first; never the word itself.
    pub suggestions: Vec<String>,
}

/// True when the text before the caret leaves it at the start of a sentence.
fn is_sentence_start(before: &str) -> bool {
    let before = before.trim_end_matches(|c: char| c.is_whitespace() || "\"'‘’“”«»‹›()[]".contains(c));
    before.is_empty() || before.ends_with(['.', '!', '?', '…', '。', '！', '？', '؟'])
}

/// Caret movement closes the typing group. The position alone doesn't tell us whether the
/// caret at a word's end is still typing it or has returned there to edit it.
fn typing_prefix(s: &Session, end: usize) -> bool {
    s.typing_open() && s.sel.is_collapsed() && s.sel.focus.off == end
}

fn target(s: &Session) -> Option<TypingSuggestions> {
    let (a, b) = s.sel.ordered();
    if a.story != b.story || a.path != b.path || s.column.as_ref().is_some_and(|block| block.sel == s.sel) {
        return None;
    }
    let para = s.doc.para_at(&s.sel.focus)?;
    if para.text.len() > 100_000 {
        return None;
    }
    // Use pending formatting for new text, including the paragraph mark and style in an empty
    // paragraph. Revisited words use the run they are in, not a different run to their left.
    let typing_lang = || {
        let rc = s.doc.styles.resolve_char(para.props.style.as_deref(), &s.typing_props());
        (!(rc.no_proof || rc.hidden || rc.link.is_some())).then(|| ProofLang::from_tag(rc.lang.as_deref()))
    };
    let text = wordcraft_layout::para::proof_text(para);
    let (ws, we, lang) = match wordcraft_proof::words(&text).into_iter().find(|&(ws, we)| ws <= a.off && b.off <= we) {
        Some((ws, we)) => {
            // A selection names a word only when it is exactly that word.
            if !s.sel.is_collapsed() && (a.off, b.off) != (ws, we) {
                return None;
            }
            let runs = wordcraft_layout::para::proof_runs(&s.doc, para, None);
            if runs.iter().any(|r| r.skip && r.range.start < we && ws < r.range.end) {
                return None;
            }
            let lang =
                if typing_prefix(s, we) { typing_lang()? } else { runs.iter().find(|r| r.range.contains(&ws)).map(|r| r.lang).unwrap_or_default() };
            (ws, we, lang)
        }
        None if s.sel.is_collapsed() && is_sentence_start(text.get(..a.off)?) => (a.off, a.off, typing_lang()?),
        // After a space in the middle of a sentence, the next word goes here. A caret with more
        // space after it sits inside a gap between words instead.
        None if s.sel.is_collapsed() && text.get(..a.off)?.ends_with(char::is_whitespace) && !text.get(a.off..)?.starts_with(char::is_whitespace) => {
            (a.off, a.off, typing_lang()?)
        }
        None => return None,
    };
    let word = text.get(ws..we)?;
    if word.len() > MAX_WORD_BYTES || (!word.is_empty() && !word.chars().any(char::is_alphabetic)) {
        return None;
    }
    let at = |off| Pos { story: a.story, path: a.path.clone(), off };
    Some(TypingSuggestions { word: word.to_string(), start: at(ws), end: at(we), lang, misspelled: false, suggestions: Vec::new() })
}

/// At most `max` alternatives for the word at the caret, or words to start the next sentence
/// or go on with this one at an empty caret.
pub fn typing_suggestions(s: &Session, max: usize) -> Option<TypingSuggestions> {
    suggestions(s, max, false)
}

fn suggestions(s: &Session, max: usize, installed_only: bool) -> Option<TypingSuggestions> {
    let t = target(s)?;
    if installed_only && (!t.lang.is_proofed() || !crate::packs::has_user_dictionary(s, t.lang)) {
        return (!t.word.is_empty()).then_some(t);
    }
    let prefix = prefer_completions(s, &t);
    Some(generate(&s.doc, t, &s.prefs.spelling(), s.prefs.check_spelling, prefix, max, installed_only))
}

/// An immutable document snapshot for a suggestion lookup off the UI thread. Document blocks
/// are shared with the editor and copied on write, so the worker never borrows the live session.
pub struct TypingRequest {
    doc: wordcraft_doc::Document,
    target: TypingSuggestions,
    options: wordcraft_proof::Options,
    spell: bool,
    prefix: bool,
}

impl TypingRequest {
    pub fn at(s: &Session) -> Option<Self> {
        let target = target(s)?;
        let prefix = prefer_completions(s, &target);
        Some(Self { doc: s.doc.clone(), target, options: s.prefs.spelling(), spell: s.prefs.check_spelling, prefix })
    }

    pub fn resolve(self, max: usize) -> TypingSuggestions {
        generate(&self.doc, self.target, &self.options, self.spell, self.prefix, max, false)
    }
}

fn prefer_completions(s: &Session, t: &TypingSuggestions) -> bool {
    // A single letter at its end can still be a prefix (for example, after deleting letters).
    typing_prefix(s, t.end.off)
        || (s.sel.is_collapsed() && s.sel.focus.off == t.end.off && t.word.chars().filter(|c| c.is_alphabetic()).nth(1).is_none())
}

fn generate(
    doc: &wordcraft_doc::Document,
    mut t: TypingSuggestions,
    opts: &wordcraft_proof::Options,
    spell: bool,
    prefix_mode: bool,
    max: usize,
    installed_only: bool,
) -> TypingSuggestions {
    let prefix = t.word.to_lowercase();
    let before = doc.para_at(&t.start).map(wordcraft_layout::para::proof_text).and_then(|text| text.get(..t.start.off).map(str::to_owned));
    let sentence_initial = before.as_deref().is_none_or(is_sentence_start);
    // These are words for the document, not translated interface labels. Check that each
    // candidate is actually in the active dictionary (including its regional variant).
    let strict = wordcraft_proof::Options { ignore_uppercase: false, ignore_numbers: false, ignore_internet: false };
    let correct = |w: &str| wordcraft_proof::is_correct_in_with(w, t.lang, &strict);
    let openers = starters::words(t.lang).split_whitespace().filter_map(|w| {
        let lower = w.to_lowercase();
        if lower == prefix || !lower.starts_with(&prefix) {
            return None;
        }
        if !sentence_initial && correct(&lower) { Some(lower) } else { correct(w).then(|| w.to_string()) }
    });
    if t.word.is_empty() && !sentence_initial {
        t.suggestions = next_words(doc, &t, before.as_deref().unwrap_or_default(), &strict, installed_only, max);
        return t;
    }
    if t.word.is_empty() {
        if installed_only {
            t.suggestions = openers.take(max).collect();
        } else {
            // Curated words already belong to this language and don't need a download.
            t.suggestions = starters::words(t.lang).split_whitespace().take(max).map(str::to_owned).collect();
        }
        if t.suggestions.len() < max && t.lang.is_proofed() {
            let words = document_words(doc, &t.start, "", t.lang, &strict).into_iter().map(|w| capitalized(&w));
            t.suggestions = merge("", t.suggestions.into_iter().chain(words), max);
        }
        return t;
    }
    if !t.lang.is_proofed() {
        return t;
    }

    t.misspelled = spell && !wordcraft_proof::is_correct_in_with(&t.word, t.lang, opts);
    let dictionary = if t.misspelled { wordcraft_proof::suggest_in(&t.word, DICTIONARY_SUGGESTIONS, t.lang) } else { Vec::new() };
    let (extensions, mut corrections): (Vec<_>, Vec<_>) = dictionary.into_iter().partition(|c| {
        let lower = c.to_lowercase();
        lower.len() > prefix.len() && lower.starts_with(&prefix)
    });
    let match_case = |w: String| {
        let cased = in_case_of(&t.word, &w);
        if cased == w || correct(&cased) { cased } else { w }
    };
    let completions = || document_words(doc, &t.start, &prefix, t.lang, &strict).into_iter().chain(openers);
    if prefix_mode {
        t.suggestions = merge(&t.word, completions().chain(extensions).chain(corrections).map(match_case), max);
    } else {
        // An unambiguous repeated-letter fix beats changing that letter to another one.
        corrections.sort_by_key(|w| !drops_repeated_letter(&prefix, &w.to_lowercase()));
        let fixes = merge(&t.word, corrections.into_iter().chain(extensions).map(match_case), max);
        t.suggestions = if fixes.len() == max { fixes } else { merge(&t.word, fixes.into_iter().chain(completions().map(match_case)), max) };
    }
    t
}

/// Whether a dictionary candidate differs only by removing one repeated letter, such as
/// `beautifull` → `beautiful`. Compare UTF-8 characters rather than bytes.
fn drops_repeated_letter(word: &str, candidate: &str) -> bool {
    let mut candidate = candidate.chars().peekable();
    for (offset, c) in word.char_indices() {
        if candidate.next_if_eq(&c).is_none() {
            return c.is_alphabetic() && word[..offset].ends_with(c) && word[offset + c.len_utf8()..].chars().eq(candidate);
        }
    }
    false
}

/// Words of the same story that can complete `prefix`, or start a sentence if it is empty.
/// Most frequent first, spell-checked in the caret's language.
fn document_words(doc: &wordcraft_doc::Document, at: &Pos, prefix: &str, lang: ProofLang, opts: &wordcraft_proof::Options) -> Vec<String> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut scanned = 0usize;
    for path in doc.para_paths(at.story) {
        let Some(para) = doc.para(at.story, &path) else { continue };
        scanned = scanned.saturating_add(para.text.len());
        if scanned > MAX_SCAN_BYTES {
            break;
        }
        for (a, b) in wordcraft_proof::words(&para.text) {
            let Some(w) = para.text.get(a..b) else { continue };
            if w.len() > MAX_WORD_BYTES || !w.chars().any(char::is_alphabetic) {
                continue;
            }
            let lower = w.to_lowercase();
            let fits = if prefix.is_empty() {
                para.text.get(..a).is_some_and(is_sentence_start)
            } else {
                lower.len() > prefix.len() && lower.starts_with(prefix)
            };
            if fits {
                *counts.entry(lower).or_default() += 1;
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

/// Words to go on with a sentence at an empty caret after `before`: words that followed the
/// previous word in the story, then common followers of that word, then frequent words.
fn next_words(
    doc: &wordcraft_doc::Document,
    t: &TypingSuggestions,
    before: &str,
    opts: &wordcraft_proof::Options,
    installed_only: bool,
    max: usize,
) -> Vec<String> {
    // Only the word right before the space: a comma or other mark in between ends the phrase.
    let previous = wordcraft_proof::words(before)
        .last()
        .and_then(|&(a, b)| before.get(b..)?.chars().all(char::is_whitespace).then(|| before.get(a..b)).flatten())
        .map_or_else(String::new, |w| w.chars().flat_map(char::to_lowercase).map(|c| if c == '’' { '\'' } else { c }).collect());
    let from_doc = if t.lang.is_proofed() && !previous.is_empty() { document_followers(doc, &t.start, &previous, t.lang, opts) } else { Vec::new() };
    let curated = next_words::followers(t.lang, &previous)
        .split_whitespace()
        .chain(next_words::frequent(t.lang).split_whitespace())
        .filter(|w| !installed_only || wordcraft_proof::is_correct_in_with(w, t.lang, opts))
        .map(str::to_owned);
    let fresh = from_doc.into_iter().chain(curated).filter(|w| w.to_lowercase() != previous);
    merge("", fresh, max)
}

/// Words of the same story written right after `previous` (lowercase), most frequent first, in
/// the case they were first written and spell-checked in the caret's language.
fn document_followers(doc: &wordcraft_doc::Document, at: &Pos, previous: &str, lang: ProofLang, opts: &wordcraft_proof::Options) -> Vec<String> {
    let mut counts: HashMap<String, (usize, String)> = HashMap::new();
    let mut scanned = 0usize;
    for path in doc.para_paths(at.story) {
        let Some(para) = doc.para(at.story, &path) else { continue };
        scanned = scanned.saturating_add(para.text.len());
        if scanned > MAX_SCAN_BYTES {
            break;
        }
        let words = wordcraft_proof::words(&para.text);
        for pair in words.windows(2) {
            let [(a1, b1), (a2, b2)] = [pair[0], pair[1]];
            let (Some(first), Some(gap), Some(next)) = (para.text.get(a1..b1), para.text.get(b1..a2), para.text.get(a2..b2)) else { continue };
            if !gap.chars().all(char::is_whitespace) || next.len() > MAX_WORD_BYTES || !next.chars().any(char::is_alphabetic) {
                continue;
            }
            if first.chars().flat_map(char::to_lowercase).map(|c| if c == '’' { '\'' } else { c }).eq(previous.chars()) {
                counts.entry(next.to_lowercase()).or_insert_with(|| (0, next.to_string())).0 += 1;
            }
        }
    }
    let mut ranked: Vec<(String, (usize, String))> = counts.into_iter().collect();
    ranked.sort_unstable_by(|(w1, (c1, _)), (w2, (c2, _))| c2.cmp(c1).then_with(|| w1.cmp(w2)));
    ranked
        .into_iter()
        .take(MAX_COMPLETION_CHECKS)
        .map(|(_, (_, written))| written)
        .filter(|w| wordcraft_proof::is_correct_in_with(w, lang, opts))
        .collect()
}

/// Keep candidate order and dictionary casing, without repeats or the literal word itself.
fn merge(word: &str, candidates: impl IntoIterator<Item = String>, max: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for candidate in candidates {
        if out.len() >= max {
            break;
        }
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
    let installed_only = p::bool(v, "installedOnly").unwrap_or(false);
    Ok(suggestions(s, max, installed_only).map_or(Value::Null, |t| {
        json!({
            "word": t.word, "start": pos_json(&t.start), "end": pos_json(&t.end), "lang": t.lang.tag(),
            "misspelled": t.misspelled, "suggestions": t.suggestions,
        })
    }))
}

/// Replace a word, or insert a word at an empty caret (a sentence start or after a space) if
/// requested. A tap on the literal word accepts it without rewriting the existing text or its
/// formatting.
pub(super) fn replace_word(s: &mut Session, v: &Value) -> CmdResult {
    let text = p::req_str(v, "text")?;
    if text.trim().is_empty() || text.chars().any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')) {
        return Err(CmdError::Params("`text` must be a word: not empty, no line breaks or control characters".into()));
    }
    let at_sentence_start = p::bool(v, "atSentenceStart").unwrap_or(false);
    let t = target(s)
        .filter(|t| t.word.is_empty() == at_sentence_start)
        .ok_or_else(|| CmdError::Failed(if at_sentence_start { "no empty caret to insert a word at" } else { "no word at the caret" }.into()))?;
    let para = s.doc.para_at(&t.end);
    let next = para.and_then(|p| p.text.get(t.end.off..)).and_then(|t| t.chars().next());
    let leading = at_sentence_start && para.and_then(|p| p.text.get(..t.start.off)).is_some_and(|before| before.ends_with(['.', '!', '?', '…', '؟']));
    let finishing = at_sentence_start || (s.sel.is_collapsed() && s.sel.focus.off == t.end.off);
    let trailing = p::bool(v, "space").unwrap_or(finishing) && next.is_none_or(char::is_alphanumeric);
    let mut insert = String::new();
    if text == t.word {
        s.sel = Selection::caret(t.end);
    } else {
        s.sel = Selection { anchor: t.start, focus: t.end };
        if leading {
            insert.push(' ');
        }
        insert.push_str(text);
    }
    if trailing {
        insert.push(' ');
    }
    if !insert.is_empty() {
        super::super::type_text(s, &insert)?;
    }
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

    #[test]
    fn a_blank_french_document_offers_localized_starters_without_a_pack() {
        let mut s = session("");
        s.run("review.language", &json!({"lang": "fr-Latn", "scope": "document"})).unwrap();
        let t = TypingRequest::at(&s).unwrap().resolve(3);
        assert!(t.word.is_empty() && t.start == t.end);
        assert!(t.suggestions.contains(&"Nous".to_string()), "{:?}", t.suggestions);
        s.run("review.replaceWord", &json!({"text": "Nous", "atSentenceStart": true})).unwrap();
        assert_eq!(s.doc.para_at(&t.start).unwrap().text, "Nous ");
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
        let mut s = session("Encyclopedia articles. Encyclopedia readers. ");
        s.run("review.language", &json!({"lang": "en-US", "scope": "document"})).unwrap();
        caret_at_end(&mut s);
        s.run("text.insert", &json!({"text": "Enc", "raw": true})).unwrap();
        let t = typing_suggestions(&s, 3).unwrap();
        assert_eq!(t.word, "Enc");
        assert_eq!(t.suggestions.first().map(String::as_str), Some("Encyclopedia"));
    }

    #[test]
    fn a_revisited_typo_uses_its_dictionary_before_document_completions() {
        let before = "Beautifully. Élan ";
        let start = before.len();
        let end = start + "Beautifull".len();
        let original = format!("{before}Beautifull。");
        let mut s = session(&original);
        s.run("review.language", &json!({"lang": "en-US", "scope": "document"})).unwrap();
        s.doc.format_range(&Pos::body(0, "Beautifully. ".len()), &Pos::body(0, start), &|c| c.lang = Some("x-none".into())).unwrap();
        // After a differently tagged space, the caret at the word's left edge must not use that
        // space's language. At its right edge, "Beautifully" from the story must not crowd out the
        // dictionary's correction.
        for off in [start, end] {
            s.run("caret.set", &json!({"pos": {"block": 0, "off": off}})).unwrap();
            let t = typing_suggestions(&s, 1).unwrap();
            assert!(t.misspelled);
            assert_eq!(t.suggestions.first().map(String::as_str), Some("Beautiful"));
        }
        s.run("review.replaceWord", &json!({"text": "Beautiful"})).unwrap();
        assert_eq!(s.doc.para_at(&s.sel.focus).unwrap().text, format!("{before}Beautiful。"));
        s.run("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc.para_at(&s.sel.focus).unwrap().text, original);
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
    fn a_sentence_opener_is_inserted_without_replacing_the_previous_word() {
        let mut s = session("Hello!");
        caret_at_end(&mut s);
        s.run("review.replaceWord", &json!({"text": "This", "atSentenceStart": true})).unwrap();
        assert!(s.doc.plain_text(wordcraft_doc::StoryRef::Body).starts_with("Hello! This "));
        s.run("edit.undo", &json!({})).unwrap();
        assert_eq!(s.doc.plain_text(wordcraft_doc::StoryRef::Body).trim_end_matches('\n'), "Hello!");
    }

    #[test]
    fn accepting_a_correction_inside_a_word_replaces_it_without_appending_a_space() {
        let mut s = session("Please recieve");
        s.run("review.language", &json!({"lang": "en-US", "scope": "document"})).unwrap();
        s.sel = Selection::caret(Pos::body(0, "Please re".len()));
        let t = typing_suggestions(&s, 2).unwrap();
        let correction = t.suggestions.iter().find(|word| word.as_str() == "receive").unwrap();
        s.run("review.replaceWord", &json!({"text": correction})).unwrap();
        assert_eq!(s.doc.para_at(&s.sel.focus).unwrap().text, "Please receive");
    }

    #[test]
    fn accept_as_typed_preserves_formatting_inside_the_word() {
        let mut s = session("Bin");
        s.doc.format_range(&Pos::body(0, 1), &Pos::body(0, 3), &|c| c.bold = Some(true)).unwrap();
        caret_at_end(&mut s);
        s.run("review.replaceWord", &json!({"text": "Bin"})).unwrap();
        let para = s.doc.para_at(&s.sel.focus).unwrap();
        assert_eq!(para.text, "Bin ");
        assert_ne!(para.props_of_char(0).bold, para.props_of_char(1).bold);
    }

    #[test]
    fn after_a_space_mid_sentence_next_words_are_offered_and_inserted() {
        let mut s = session("Je ");
        s.run("review.language", &json!({"lang": "fr-FR", "scope": "document"})).unwrap();
        caret_at_end(&mut s);
        let t = TypingRequest::at(&s).unwrap().resolve(3);
        assert!(t.word.is_empty() && t.start == t.end && t.lang.tag().starts_with("fr"));
        assert!(!t.suggestions.is_empty(), "{:?}", t.suggestions);
        let next = t.suggestions[0].clone();
        s.run("review.replaceWord", &json!({"text": next, "atSentenceStart": true})).unwrap();
        assert_eq!(s.doc.para_at(&t.start).unwrap().text, format!("Je {next} "));
    }

    #[test]
    fn a_word_that_followed_the_previous_word_in_the_story_comes_first() {
        let mut s = session("I saw the cat. Then the cat slept. Feed the ");
        s.run("review.language", &json!({"lang": "en-US", "scope": "document"})).unwrap();
        caret_at_end(&mut s);
        let t = TypingRequest::at(&s).unwrap().resolve(3);
        assert_eq!(t.suggestions.first().map(String::as_str), Some("cat"), "{:?}", t.suggestions);
        assert_eq!(t.suggestions.len(), 3, "curated words fill the rest: {:?}", t.suggestions);
    }

    #[test]
    fn a_word_without_a_space_after_it_is_still_completed() {
        let mut s = session("Encyclopedia articles. I like Enc");
        s.run("review.language", &json!({"lang": "en-US", "scope": "document"})).unwrap();
        caret_at_end(&mut s);
        let t = TypingRequest::at(&s).unwrap().resolve(3);
        assert_eq!(t.word, "Enc");
        assert_eq!(t.suggestions.first().map(String::as_str), Some("Encyclopedia"));
    }

    #[test]
    fn a_sentence_start_fills_every_cell() {
        for lang in ["fr-FR", "en-US"] {
            let mut s = session("Fin. ");
            s.run("review.language", &json!({"lang": lang, "scope": "document"})).unwrap();
            caret_at_end(&mut s);
            let t = TypingRequest::at(&s).unwrap().resolve(3);
            assert_eq!(t.suggestions.len(), 3, "{lang}: {:?}", t.suggestions);
        }
    }

    #[test]
    fn the_case_of_the_typed_word_is_kept() {
        assert_eq!(in_case_of("THS", "this"), "THIS");
        assert_eq!(in_case_of("Ths", "this"), "This");
        assert_eq!(in_case_of("ÉL", "élan"), "ÉLAN");
    }
}
