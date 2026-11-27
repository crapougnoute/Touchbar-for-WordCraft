//! What the bar shows and reports, independent of AppKit.

/// What the bar shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    /// False hides every item (Backstage, Read Mode, a dialog open).
    pub enabled: bool,
    /// Hide just the suggestion strip while a selection is active, leaving the tools in place.
    pub hide_suggestions: bool,
    pub bold: bool,
    pub italic: bool,
    /// Whether the selection (or the caret's typing) is highlighted.
    pub highlighted: bool,
    /// The colour the highlighter last applied, as sRGB; None for none.
    pub highlighter: Option<[u8; 3]>,
    /// The exact word typed, shown in quotes in the first cell; absent at a sentence start.
    pub word: Option<String>,
    /// Alternatives (or sentence openers), best first. Cells without an alternative are empty.
    pub suggestions: Vec<String>,
}

impl State {
    fn suggestion(&self, index: usize) -> Option<&str> {
        if !self.enabled || self.hide_suggestions || index >= SUGGESTION_SLOTS {
            return None;
        }
        let text = match &self.word {
            Some(word) if index == 0 => Some(word),
            Some(_) => self.suggestions.get(index - 1),
            None => self.suggestions.get(index),
        }?;
        (!text.is_empty()).then_some(text)
    }

    /// A non-breaking space keeps the native candidate cell empty but present. It has no action.
    pub(crate) fn suggestion_title(&self, index: usize) -> std::borrow::Cow<'_, str> {
        match self.suggestion(index) {
            Some(word) if index == 0 && self.word.is_some() => format!("«\u{a0}{word}\u{a0}»").into(),
            Some(word) => word.into(),
            None => "\u{a0}".into(),
        }
    }
}

/// A highlight colour the highlighter offers.
#[derive(Clone, Debug, PartialEq)]
pub struct Swatch {
    /// Its name for VoiceOver, translated.
    pub name: String,
    /// sRGB; None for No Color.
    pub rgb: Option<[u8; 3]>,
}

/// The bar's labels, translated: VoiceOver reads them and the bar's customization shows them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Labels {
    pub bold: String,
    pub italic: String,
    pub highlight: String,
    pub shrink: String,
    pub grow: String,
    pub suggestion: String,
}

/// What the bar is built from.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    pub labels: Labels,
    pub swatches: Vec<Swatch>,
}

/// A button pressed on the bar.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Bold,
    Italic,
    /// Highlight with [`Config::swatches`]`[i]` (picked after pressing the highlighter).
    HighlightColor(usize),
    Shrink,
    Grow,
    /// Accept the typed word or an alternative, or insert an opener at a sentence start.
    Suggestion {
        text: String,
        at_sentence_start: bool,
    },
}

/// The number of cells in the suggestion strip, including the literal typed word if any.
pub const SUGGESTION_SLOTS: usize = 3;

const BOLD: isize = 1;
const ITALIC: isize = 2;
const HIGHLIGHT: isize = 3;
const SHRINK: isize = 4;
const GROW: isize = 5;
const COLOR_BASE: isize = 1000;
const SUGGESTION_BASE: isize = 3000;
const BLOCK: isize = 1000;

/// What a button's tag means: an action, or a suggestion by index (its text is looked up when
/// it is pressed, as the bar shows it).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Tag {
    Bold,
    Italic,
    /// Opens the colour picker; the colour pressed there highlights.
    Highlight,
    Shrink,
    Grow,
    Color(usize),
    Suggestion(usize),
}

impl Tag {
    pub(crate) fn encode(self) -> isize {
        let index = |i: usize| isize::try_from(i).unwrap_or(BLOCK - 1).min(BLOCK - 1);
        match self {
            Tag::Bold => BOLD,
            Tag::Italic => ITALIC,
            Tag::Highlight => HIGHLIGHT,
            Tag::Shrink => SHRINK,
            Tag::Grow => GROW,
            Tag::Color(i) => COLOR_BASE + index(i),
            Tag::Suggestion(i) => SUGGESTION_BASE + index(i),
        }
    }

    pub(crate) fn decode(tag: isize) -> Option<Tag> {
        let index = |base: isize| usize::try_from(tag - base).ok();
        Some(match tag {
            BOLD => Tag::Bold,
            ITALIC => Tag::Italic,
            HIGHLIGHT => Tag::Highlight,
            SHRINK => Tag::Shrink,
            GROW => Tag::Grow,
            t if (COLOR_BASE..COLOR_BASE + BLOCK).contains(&t) => Tag::Color(index(COLOR_BASE)?),
            t if (SUGGESTION_BASE..SUGGESTION_BASE + BLOCK).contains(&t) => Tag::Suggestion(index(SUGGESTION_BASE)?),
            _ => return None,
        })
    }

    /// The action, given the state the bar shows; None for empty cells, stale indices and the
    /// highlighter, which only opens the colour picker.
    pub(crate) fn action(self, shown: &State) -> Option<Action> {
        Some(match self {
            Tag::Bold => Action::Bold,
            Tag::Italic => Action::Italic,
            Tag::Highlight => return None,
            Tag::Shrink => Action::Shrink,
            Tag::Grow => Action::Grow,
            Tag::Color(i) => Action::HighlightColor(i),
            Tag::Suggestion(i) => Action::Suggestion { text: shown.suggestion(i)?.to_string(), at_sentence_start: shown.word.is_none() },
        })
    }
}

/// An item of the main bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Item {
    Highlight,
    Bold,
    Italic,
    Shrink,
    Grow,
    Flexible,
    /// The collapsible suggestion strip, right of the editing controls.
    Suggestions,
}

/// Keep all formatting tools on the left, including when nothing follows the flexible space.
pub(crate) fn items(state: &State) -> Vec<Item> {
    if !state.enabled {
        return Vec::new();
    }
    let mut items = vec![Item::Highlight, Item::Bold, Item::Italic, Item::Shrink, Item::Grow, Item::Flexible];
    if !state.hide_suggestions {
        items.push(Item::Suggestions);
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tag_reads_back_as_itself() {
        let tags = [Tag::Bold, Tag::Italic, Tag::Highlight, Tag::Shrink, Tag::Grow, Tag::Color(0), Tag::Color(14), Tag::Suggestion(2)];
        for t in tags {
            assert_eq!(Tag::decode(t.encode()), Some(t));
        }
        assert_eq!(Tag::decode(0), None);
    }

    #[test]
    fn empty_cells_do_not_accept_a_suggestion() {
        let shown = State { enabled: true, suggestions: vec!["This".into()], ..State::default() };
        assert_eq!(Tag::Suggestion(0).action(&shown), Some(Action::Suggestion { text: "This".into(), at_sentence_start: true }));
        assert!(shown.suggestion_title(2).trim().is_empty());
        assert_eq!(Tag::Suggestion(2).action(&shown), None);
    }

    #[test]
    fn accepting_the_quoted_word_does_not_insert_quotes_or_change_case() {
        let shown = State { enabled: true, word: Some("b".into()), suggestions: vec!["Bon".into()], ..State::default() };
        assert_eq!(shown.suggestion_title(0), "«\u{a0}b\u{a0}»");
        assert_eq!(shown.suggestion_title(1), "Bon");
        assert!(shown.suggestion_title(2).trim().is_empty());
        assert_eq!(Tag::Suggestion(0).action(&shown), Some(Action::Suggestion { text: "b".into(), at_sentence_start: false }));
    }

    /// The highlighter asks for a colour first: pressing it highlights nothing by itself.
    #[test]
    fn the_highlighter_alone_does_not_highlight() {
        assert_eq!(Tag::Highlight.action(&State::default()), None);
        assert!(Tag::Color(1).action(&State::default()).is_some());
    }

    #[test]
    fn selecting_text_hides_only_suggestions_and_rejects_their_presses() {
        let mut shown = State { enabled: true, word: Some("b".into()), ..State::default() };
        let before = items(&shown);
        shown.hide_suggestions = true;
        let with_selection = items(&shown);
        assert!(!with_selection.contains(&Item::Suggestions));
        assert!(!with_selection.is_empty() && before.starts_with(&with_selection));
        assert_eq!(Tag::Suggestion(0).action(&shown), None);
        shown.hide_suggestions = false;
        assert_eq!(items(&shown), before);
    }

    #[test]
    fn editing_tools_stay_left_of_the_suggestion_strip_even_at_an_empty_caret() {
        let s = State { enabled: true, ..State::default() };
        let bar = items(&s);
        let at = |x: Item| bar.iter().position(|i| *i == x);
        let strip = at(Item::Suggestions).unwrap();
        for tool in [Item::Highlight, Item::Bold, Item::Italic, Item::Shrink, Item::Grow] {
            assert!(at(tool).is_some_and(|i| i < strip), "{bar:?}");
        }
        assert!(items(&State::default()).is_empty());
    }
}
