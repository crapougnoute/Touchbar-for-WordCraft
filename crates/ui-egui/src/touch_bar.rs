//! The MacBook Pro Touch Bar: Bold, Italic, the highlighter and its colours, the font size and
//! three suggestions for the word being typed, in the word's language.
//!
//! The bar runs the same registered commands as the ribbon (`format.*`,
//! `review.replaceWord`), so everything it does is also open to automation. Elsewhere than on
//! macOS [`wordcraft_touchbar::TouchBar`] does nothing.

use serde_json::{Value, json};
use wordcraft_doc::props::Highlight;
use wordcraft_engine::{Selection, cmd::format::SIZES};
pub use wordcraft_touchbar::HasWindowHandle;
use wordcraft_touchbar::{Action, Config, Labels, State, Swatch, TouchBar};

use crate::WordApp;
use crate::i18n::{self, Lang};

/// The highlight colours offered, in Word's order: No Color first, then the fifteen colours.
const COLORS: [Highlight; 16] = [
    Highlight::None,
    Highlight::Yellow,
    Highlight::BrightGreen,
    Highlight::Turquoise,
    Highlight::Pink,
    Highlight::Blue,
    Highlight::Red,
    Highlight::DarkBlue,
    Highlight::Teal,
    Highlight::Green,
    Highlight::Violet,
    Highlight::DarkRed,
    Highlight::DarkYellow,
    Highlight::Gray50,
    Highlight::Gray25,
    Highlight::Black,
];

/// What the suggestions were worked out for: they are worked out again only when it changes.
#[derive(Clone, PartialEq)]
struct Asked {
    document: u64,
    rev: u64,
    dictionaries: u64,
    selection: Selection,
    check_spelling: bool,
}

/// The app's Touch Bar and what it last showed.
#[derive(Default)]
pub struct TouchBarHost {
    bar: Option<TouchBar>,
    /// The language the bar's labels are in.
    lang: Option<Lang>,
    /// Attaching failed once (no AppKit window): not tried again.
    unavailable: bool,
    suggestions: Option<(Asked, Vec<String>, bool)>,
}

impl TouchBarHost {
    /// One frame: attach the bar to `window` the first time, run the buttons pressed since the
    /// last frame, then show the formatting and suggestions at the selection.
    pub fn tick(&mut self, app: &mut WordApp, ctx: &egui::Context, window: Option<&dyn HasWindowHandle>) {
        if self.unavailable {
            return;
        }
        let lang = Lang::from_pref(&app.ui.language);
        let bar = self.bar.get_or_insert_with(|| {
            let ctx = ctx.clone();
            TouchBar::new(config(lang), Box::new(move || ctx.request_repaint()))
        });
        if !bar.is_attached() {
            let Some(window) = window else { return };
            if !bar.attach(window) {
                self.unavailable = true;
                self.bar = None;
                return;
            }
            self.lang = Some(lang);
        }
        if self.lang != Some(lang) {
            bar.set_config(config(lang));
            self.lang = Some(lang);
        }
        for action in bar.take_actions() {
            let (id, params) = command(&action);
            if let Err(e) = app.run(id, params) {
                // The command reported its refusal on the status line as any other would.
                log::info!("touch bar: {id}: {e}");
            }
        }
        let state = self.state(app);
        if let Some(bar) = &mut self.bar {
            bar.update(&state);
        }
    }

    fn state(&mut self, app: &WordApp) -> State {
        let enabled = !app.session.view.read_mode && !app.ui.backstage && !app.modal_open();
        if !enabled {
            return State::default();
        }
        let s = &app.session;
        let st = wordcraft_engine::cmd::format::state(s);
        let flag = |k: &str| st.get(k).and_then(Value::as_bool).unwrap_or(false);
        let asked = Asked {
            document: s.document_id(),
            rev: s.rev(),
            dictionaries: wordcraft_engine::proof::dictionary_generation(),
            selection: s.sel.clone(),
            check_spelling: s.prefs.check_spelling,
        };
        if self.suggestions.as_ref().is_none_or(|(a, _, _)| *a != asked) {
            let t = wordcraft_engine::cmd::review::typing_suggestions(s, 3);
            let (words, misspelled) = t.map_or((Vec::new(), false), |t| (t.suggestions, t.misspelled));
            self.suggestions = Some((asked, words, misspelled));
        }
        let (suggestions, misspelled) = self.suggestions.as_ref().map_or((Vec::new(), false), |(_, w, m)| (w.clone(), *m));
        State {
            enabled,
            bold: flag("bold"),
            italic: flag("italic"),
            highlighted: st.get("highlight").is_some_and(Value::is_string),
            highlighter: s.last_highlight().rgb().map(|c| [c.0, c.1, c.2]),
            size: st.get("size").and_then(Value::as_f64).map(|v| v as f32),
            suggestions,
            misspelled,
        }
    }
}

/// The command a button runs, with its parameters.
fn command(action: &Action) -> (&'static str, Value) {
    match action {
        Action::Bold => ("format.bold", json!({})),
        Action::Italic => ("format.italic", json!({})),
        Action::Highlight => ("format.highlight", json!({})),
        Action::HighlightColor(i) => ("format.highlight", json!({"color": COLORS.get(*i).copied().unwrap_or_default().ooxml()})),
        Action::Shrink => ("format.shrinkFont", json!({})),
        Action::Grow => ("format.growFont", json!({})),
        Action::Size(size) => ("format.size", json!({"size": size})),
        Action::Suggestion(text) => ("review.replaceWord", json!({"text": text})),
    }
}

/// The bar's labels in the interface language, its colours and its sizes.
fn config(lang: Lang) -> Config {
    let t = |s: &str| i18n::tr(lang, s).to_string();
    Config {
        labels: Labels {
            bold: t("Bold"),
            italic: t("Italic"),
            highlight: t("Text Highlight Color"),
            highlight_color: t("Highlight Colors"),
            shrink: t("Decrease Font Size"),
            grow: t("Increase Font Size"),
            font_size: t("Font Size"),
            suggestion: t("Word Suggestion"),
        },
        swatches: COLORS.iter().map(|h| Swatch { name: t(h.name()), rgb: h.rgb().map(|c| [c.0, c.1, c.2]) }).collect(),
        sizes: SIZES.to_vec(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every colour the bar offers is one `format.highlight` accepts.
    #[test]
    fn every_offered_colour_is_accepted_by_the_highlight_command() {
        let mut s = wordcraft_engine::Session::new(wordcraft_doc::Document::new());
        s.run("document.setText", &json!({"text": "word"})).unwrap();
        s.run("select.all", &json!({})).unwrap();
        for i in 0..COLORS.len() {
            let (id, params) = command(&Action::HighlightColor(i));
            assert!(s.run(id, &params).is_ok(), "{params}");
        }
    }
}
