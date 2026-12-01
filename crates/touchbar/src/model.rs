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
    pub underline: bool,
    /// Whether the selection (or the caret's typing) is highlighted.
    pub highlighted: bool,
    /// The colour the highlighter last applied, as sRGB; None for none.
    pub highlighter: Option<[u8; 3]>,
    /// The font colour last applied, as sRGB, which the font colour button wears; None for
    /// Automatic.
    pub font_color: Option<[u8; 3]>,
    /// The font size at the caret or across the selection, in points; None when mixed.
    pub font_size: Option<f32>,
    /// The exact word typed, shown in quotes in the first cell; absent at a sentence start.
    pub word: Option<String>,
    /// Alternatives (or sentence openers), best first. Cells without an alternative are empty.
    pub suggestions: Vec<String>,
}

impl State {
    /// The size shown between A− and A+: whole sizes without a decimal, a dash when mixed.
    pub(crate) fn size_title(&self) -> String {
        match self.font_size {
            Some(size) if size.fract() == 0.0 => format!("{size:.0}"),
            Some(size) => size.to_string(),
            None => "\u{2013}".into(),
        }
    }

    /// Which of `sizes` is the size shown, if any.
    pub(crate) fn size_index(&self, sizes: &[f32]) -> Option<usize> {
        let size = self.font_size?;
        sizes.iter().position(|s| (s - size).abs() < 0.01)
    }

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

/// A colour the highlighter or the font colour button offers.
#[derive(Clone, Debug, PartialEq)]
pub struct Swatch {
    /// Its name for VoiceOver, translated.
    pub name: String,
    /// sRGB; None for No Color (highlighter) or Automatic (font colour).
    pub rgb: Option<[u8; 3]>,
}

/// The bar's labels, translated: VoiceOver reads them and the bar's customization shows them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Labels {
    pub bold: String,
    pub italic: String,
    pub underline: String,
    pub highlight: String,
    pub font_color: String,
    pub font_size: String,
    pub shrink: String,
    pub grow: String,
    pub suggestion: String,
}

/// What the bar is built from.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    pub labels: Labels,
    /// The highlighter's colours.
    pub swatches: Vec<Swatch>,
    /// The font colour button's colours.
    pub font_colors: Vec<Swatch>,
    /// The sizes offered when the size between A− and A+ is pressed, in points.
    pub font_sizes: Vec<f32>,
}

/// A button pressed on the bar.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Bold,
    Italic,
    Underline,
    /// Highlight with [`Config::swatches`]`[i]` (picked after pressing the highlighter).
    HighlightColor(usize),
    /// Colour the text with [`Config::font_colors`]`[i]` (picked after pressing the button).
    FontColor(usize),
    Shrink,
    Grow,
    /// Set the size to [`Config::font_sizes`]`[i]` (picked after pressing the size shown).
    FontSize(usize),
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
const FONT_COLOR_MENU: isize = 6;
const SIZE_MENU: isize = 7;
const UNDERLINE: isize = 8;
const COLOR_BASE: isize = 1000;
const FONT_COLOR_BASE: isize = 2000;
const SUGGESTION_BASE: isize = 3000;
const SIZE_BASE: isize = 4000;
const BLOCK: isize = 1000;

/// What a button's tag means: an action, or a suggestion by index (its text is looked up when
/// it is pressed, as the bar shows it).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Tag {
    Bold,
    Italic,
    Underline,
    /// Opens the colour picker; the colour pressed there highlights.
    Highlight,
    /// Opens the font colour picker.
    FontColorMenu,
    Shrink,
    Grow,
    /// The size between A− and A+: opens the size list.
    SizeMenu,
    Color(usize),
    FontColor(usize),
    Size(usize),
    Suggestion(usize),
}

impl Tag {
    pub(crate) fn encode(self) -> isize {
        let index = |i: usize| isize::try_from(i).unwrap_or(BLOCK - 1).min(BLOCK - 1);
        match self {
            Tag::Bold => BOLD,
            Tag::Italic => ITALIC,
            Tag::Underline => UNDERLINE,
            Tag::Highlight => HIGHLIGHT,
            Tag::Shrink => SHRINK,
            Tag::Grow => GROW,
            Tag::FontColorMenu => FONT_COLOR_MENU,
            Tag::SizeMenu => SIZE_MENU,
            Tag::Color(i) => COLOR_BASE + index(i),
            Tag::FontColor(i) => FONT_COLOR_BASE + index(i),
            Tag::Size(i) => SIZE_BASE + index(i),
            Tag::Suggestion(i) => SUGGESTION_BASE + index(i),
        }
    }

    pub(crate) fn decode(tag: isize) -> Option<Tag> {
        let index = |base: isize| usize::try_from(tag - base).ok();
        Some(match tag {
            BOLD => Tag::Bold,
            ITALIC => Tag::Italic,
            UNDERLINE => Tag::Underline,
            HIGHLIGHT => Tag::Highlight,
            SHRINK => Tag::Shrink,
            GROW => Tag::Grow,
            FONT_COLOR_MENU => Tag::FontColorMenu,
            SIZE_MENU => Tag::SizeMenu,
            t if (COLOR_BASE..COLOR_BASE + BLOCK).contains(&t) => Tag::Color(index(COLOR_BASE)?),
            t if (FONT_COLOR_BASE..FONT_COLOR_BASE + BLOCK).contains(&t) => Tag::FontColor(index(FONT_COLOR_BASE)?),
            t if (SIZE_BASE..SIZE_BASE + BLOCK).contains(&t) => Tag::Size(index(SIZE_BASE)?),
            t if (SUGGESTION_BASE..SUGGESTION_BASE + BLOCK).contains(&t) => Tag::Suggestion(index(SUGGESTION_BASE)?),
            _ => return None,
        })
    }

    /// The tag of a segment of the A− size A+ block, left to right.
    pub(crate) fn size_segment(segment: isize) -> Option<Tag> {
        [Tag::Shrink, Tag::SizeMenu, Tag::Grow].get(usize::try_from(segment).ok()?).copied()
    }

    /// For a pick inside a popover, the button that opened it: the popover closes once picked.
    pub(crate) fn opener(self) -> Option<Tag> {
        match self {
            Tag::Color(_) => Some(Tag::Highlight),
            Tag::FontColor(_) => Some(Tag::FontColorMenu),
            Tag::Size(_) => Some(Tag::SizeMenu),
            _ => None,
        }
    }

    /// The action, given the state the bar shows; None for empty cells, stale indices and the
    /// buttons that only open a popover (highlighter, font colour, size).
    pub(crate) fn action(self, shown: &State) -> Option<Action> {
        Some(match self {
            Tag::Bold => Action::Bold,
            Tag::Italic => Action::Italic,
            Tag::Underline => Action::Underline,
            Tag::Highlight | Tag::FontColorMenu | Tag::SizeMenu => return None,
            Tag::Shrink => Action::Shrink,
            Tag::Grow => Action::Grow,
            Tag::Color(i) => Action::HighlightColor(i),
            Tag::FontColor(i) => Action::FontColor(i),
            Tag::Size(i) => Action::FontSize(i),
            Tag::Suggestion(i) => Action::Suggestion { text: shown.suggestion(i)?.to_string(), at_sentence_start: shown.word.is_none() },
        })
    }
}

/// An item of the main bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Item {
    Bold,
    Italic,
    Underline,
    Highlight,
    FontColor,
    /// A−, the size and A+ in one block.
    Size,
    Flexible,
    /// The collapsible suggestion strip, right of the editing controls.
    Suggestions,
}

/// Keep all formatting tools on the left, including when nothing follows the flexible space.
pub(crate) fn items(state: &State) -> Vec<Item> {
    if !state.enabled {
        return Vec::new();
    }
    let mut items = vec![Item::Bold, Item::Italic, Item::Underline, Item::Highlight, Item::FontColor, Item::Size, Item::Flexible];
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
        let tags = [
            Tag::Bold,
            Tag::Italic,
            Tag::Underline,
            Tag::Highlight,
            Tag::FontColorMenu,
            Tag::Shrink,
            Tag::Grow,
            Tag::SizeMenu,
            Tag::Color(0),
            Tag::Color(14),
            Tag::FontColor(0),
            Tag::FontColor(14),
            Tag::Size(0),
            Tag::Size(16),
            Tag::Suggestion(2),
        ];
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

    /// The highlighter, font colour and size ask for a value first: pressing one changes
    /// nothing by itself, and a value picked closes the popover it was picked in.
    #[test]
    fn popover_buttons_alone_change_nothing() {
        for (opener, pick) in [(Tag::Highlight, Tag::Color(1)), (Tag::FontColorMenu, Tag::FontColor(1)), (Tag::SizeMenu, Tag::Size(1))] {
            assert_eq!(opener.action(&State::default()), None);
            assert!(pick.action(&State::default()).is_some());
            assert_eq!(pick.opener(), Some(opener));
        }
    }

    /// The middle of the A− size A+ block opens the list; its ends step the size.
    #[test]
    fn the_size_blocks_ends_step_and_its_middle_opens_the_list() {
        let segments: Vec<_> = (-1..4).map(Tag::size_segment).collect();
        assert_eq!(segments, [None, Some(Tag::Shrink), Some(Tag::SizeMenu), Some(Tag::Grow), None]);
    }

    #[test]
    fn a_mixed_size_marks_no_size_and_shows_no_number() {
        let sizes = [10.0, 10.5, 11.0];
        let at = |font_size| State { font_size, ..State::default() };
        assert_eq!(at(Some(10.5)).size_index(&sizes), Some(1));
        assert_eq!(at(Some(13.0)).size_index(&sizes), None);
        assert_eq!(at(None).size_index(&sizes), None);
        assert!(!at(None).size_title().chars().any(|c| c.is_ascii_digit()));
        assert!(!at(Some(12.0)).size_title().contains('.'));
        assert!(at(Some(10.5)).size_title().contains('.'));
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
        let tools = [Item::Bold, Item::Italic, Item::Underline, Item::Highlight, Item::FontColor, Item::Size];
        let places: Vec<_> = tools.iter().map(|t| at(*t)).collect();
        // In this order, all left of the strip.
        assert!(places.iter().all(|p| p.is_some_and(|i| i < strip)), "{bar:?}");
        assert!(places.windows(2).all(|w| w[0] < w[1]), "{bar:?}");
        assert!(items(&State::default()).is_empty());
    }
}
