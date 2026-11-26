//! What the bar shows and reports, independent of AppKit.

/// What the bar shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct State {
    /// False hides every item (Backstage, Read Mode, a dialog open).
    pub enabled: bool,
    pub bold: bool,
    pub italic: bool,
    /// Whether the selection (or the caret's typing) is highlighted.
    pub highlighted: bool,
    /// The colour the highlighter applies, as sRGB; None for none.
    pub highlighter: Option<[u8; 3]>,
    /// The font size in points; None for a selection of mixed sizes.
    pub size: Option<f32>,
    /// Suggestions for the word at the caret, best first (at most three are shown).
    pub suggestions: Vec<String>,
    /// Whether the word at the caret is misspelled: the first suggestion is then a correction.
    pub misspelled: bool,
}

/// A highlight colour the colour picker offers.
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
    pub highlight_color: String,
    pub shrink: String,
    pub grow: String,
    pub font_size: String,
    pub suggestion: String,
}

/// What the bar is built from.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    pub labels: Labels,
    pub swatches: Vec<Swatch>,
    /// The sizes the size picker offers, in points.
    pub sizes: Vec<f32>,
}

/// A button pressed on the bar.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Bold,
    Italic,
    /// Highlight with the highlighter's colour (or take the highlight off).
    Highlight,
    /// Highlight with [`Config::swatches`]`[i]`.
    HighlightColor(usize),
    Shrink,
    Grow,
    Size(f32),
    /// Put this suggestion in place of the word at the caret.
    Suggestion(String),
}

/// How many suggestions the bar shows, as a phone keyboard does.
pub(crate) const SUGGESTIONS: usize = 3;

const BOLD: isize = 1;
const ITALIC: isize = 2;
const HIGHLIGHT: isize = 3;
const SHRINK: isize = 4;
const GROW: isize = 5;
const COLOR_BASE: isize = 1000;
const SIZE_BASE: isize = 2000;
const SUGGESTION_BASE: isize = 3000;
const BLOCK: isize = 1000;

/// What a button's tag means: an action, or a suggestion by index (its text is looked up when
/// it is pressed, as the bar shows it).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Tag {
    Bold,
    Italic,
    Highlight,
    Shrink,
    Grow,
    Color(usize),
    Size(usize),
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
            Tag::Size(i) => SIZE_BASE + index(i),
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
            t if (SIZE_BASE..SIZE_BASE + BLOCK).contains(&t) => Tag::Size(index(SIZE_BASE)?),
            t if (SUGGESTION_BASE..SUGGESTION_BASE + BLOCK).contains(&t) => Tag::Suggestion(index(SUGGESTION_BASE)?),
            _ => return None,
        })
    }

    /// The action, given the bar's sizes and the suggestions it shows; None for a stale index.
    pub(crate) fn action(self, sizes: &[f32], suggestions: &[String]) -> Option<Action> {
        Some(match self {
            Tag::Bold => Action::Bold,
            Tag::Italic => Action::Italic,
            Tag::Highlight => Action::Highlight,
            Tag::Shrink => Action::Shrink,
            Tag::Grow => Action::Grow,
            Tag::Color(i) => Action::HighlightColor(i),
            Tag::Size(i) => Action::Size(*sizes.get(i)?),
            Tag::Suggestion(i) => Action::Suggestion(suggestions.get(i)?.clone()),
        })
    }
}

/// An item of the main bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Item {
    Bold,
    Italic,
    Space,
    Highlight,
    Colors,
    Shrink,
    Size,
    Grow,
    Flexible,
    Suggestion(usize),
}

/// The main bar's items for `state`: none when disabled; the suggestions only when there are some.
pub(crate) fn items(state: &State) -> Vec<Item> {
    if !state.enabled {
        return Vec::new();
    }
    let mut out = vec![Item::Bold, Item::Italic, Item::Space, Item::Highlight, Item::Colors, Item::Space, Item::Shrink, Item::Size, Item::Grow];
    let shown = state.suggestions.iter().take(SUGGESTIONS).count();
    if shown > 0 {
        out.push(Item::Flexible);
        out.extend((0..shown).map(Item::Suggestion));
    }
    out
}

/// The size picker's label: `12`, `10.5`; a dash for mixed sizes.
pub(crate) fn size_label(size: Option<f32>) -> String {
    match size {
        Some(s) if s.is_finite() && s > 0.0 => {
            let tenths = (s * 10.0).round() / 10.0;
            if tenths.fract() == 0.0 { format!("{tenths:.0}") } else { format!("{tenths:.1}") }
        }
        _ => "–".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tag_reads_back_as_itself() {
        let tags = [Tag::Bold, Tag::Italic, Tag::Highlight, Tag::Shrink, Tag::Grow, Tag::Color(0), Tag::Color(14), Tag::Size(16), Tag::Suggestion(2)];
        for t in tags {
            assert_eq!(Tag::decode(t.encode()), Some(t));
        }
        assert_eq!(Tag::decode(0), None);
    }

    /// A press that arrives after the suggestions changed under it does nothing rather than
    /// inserting the wrong word.
    #[test]
    fn a_stale_suggestion_press_is_dropped() {
        let shown = vec!["this".to_string()];
        assert_eq!(Tag::Suggestion(0).action(&[], &shown), Some(Action::Suggestion("this".into())));
        assert_eq!(Tag::Suggestion(2).action(&[], &shown), None);
        assert_eq!(Tag::Size(3).action(&[8.0], &[]), None);
    }

    #[test]
    fn suggestions_take_room_only_when_there_are_some() {
        let mut s = State { enabled: true, ..State::default() };
        let without = items(&s);
        assert!(!without.iter().any(|i| matches!(i, Item::Suggestion(_) | Item::Flexible)));
        s.suggestions = ["a", "b", "c", "d"].map(String::from).to_vec();
        let with = items(&s);
        assert_eq!(with.iter().filter(|i| matches!(i, Item::Suggestion(_))).count(), SUGGESTIONS);
        assert!(with.len() > without.len());
        s.enabled = false;
        assert!(items(&s).is_empty());
    }

    #[test]
    fn a_half_point_size_keeps_its_half() {
        assert_eq!(size_label(Some(10.5)), "10.5");
        assert_eq!(size_label(Some(12.0)), "12");
        assert_ne!(size_label(None), size_label(Some(12.0)));
    }
}
