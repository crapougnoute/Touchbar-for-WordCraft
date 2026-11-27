//! The MacBook Pro Touch Bar: editing tools on the left, a collapsible three-cell suggestion
//! strip on the right. Suggestions use the installed WordCraft dictionary at the caret.
//!
//! The bar runs the same registered commands as the ribbon (`format.*`,
//! `review.replaceWord`), so everything it does is also open to automation. Elsewhere than on
//! macOS [`wordcraft_touchbar::TouchBar`] does nothing.

use serde_json::{Value, json};
use wordcraft_doc::props::{CharProps, Highlight};
use wordcraft_engine::cmd::review::{TypingSuggestions, installed_typing_suggestions};
use wordcraft_engine::{Selection, Session};
pub use wordcraft_touchbar::HasWindowHandle;
use wordcraft_touchbar::{Action, Config, Labels, SUGGESTION_SLOTS, State, Swatch, TouchBar};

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
    column_selection: bool,
    /// A caret move can end a typing group, making spelling corrections outrank completions.
    typing_open: bool,
    /// A caret command can clear the pending language or formatting without moving the caret or editing the document.
    waiting: Option<CharProps>,
    spelling: [bool; 4],
}

impl Asked {
    fn at(s: &Session) -> Self {
        let p = &s.prefs;
        Self {
            document: s.document_id(),
            rev: s.rev(),
            dictionaries: wordcraft_engine::proof::dictionary_generation(),
            selection: s.sel.clone(),
            column_selection: has_column_selection(s),
            typing_open: s.typing_open(),
            waiting: s.waiting().cloned(),
            spelling: [p.check_spelling, p.ignore_uppercase, p.ignore_numbers, p.ignore_internet],
        }
    }
}

fn enabled(app: &WordApp) -> bool {
    app.has_document() && app.session.md_source.is_none() && !app.session.view.read_mode && !app.ui.backstage && !app.modal_open()
}

fn has_column_selection(s: &Session) -> bool {
    s.column.as_ref().is_some_and(|block| block.sel == s.sel)
}

/// Even a collapsed document selection can be behind part of the UI that owns typing instead.
fn suggestions_hidden(app: &WordApp, canvas_focused: bool) -> bool {
    !canvas_focused
        || !app.session.sel.is_collapsed()
        || has_column_selection(&app.session)
        || app.session.math.is_some()
        || !app.canvas.ime_preedit.is_empty()
        || app.session.ime_text_join_pending()
        || crate::canvas::preview_sel(app).is_some()
}

/// Edits and caret moves by the canvas are applied after this logic pass. Do not apply a
/// suggestion to the old caret when this pass is about to type or move it.
fn editor_input_pending(app: &WordApp, ctx: &egui::Context) -> bool {
    use egui::{Event, Key, PointerButton};
    ctx.input(|i| {
        i.events.iter().any(|e| match e {
            Event::Text(_) | Event::Paste(_) | Event::Cut | Event::Ime(_) => true,
            Event::Key { key, pressed: true, modifiers, .. } => {
                matches!(
                    key,
                    Key::ArrowLeft
                        | Key::ArrowRight
                        | Key::ArrowUp
                        | Key::ArrowDown
                        | Key::Home
                        | Key::End
                        | Key::PageUp
                        | Key::PageDown
                        | Key::Backspace
                        | Key::Delete
                        | Key::Enter
                        | Key::Tab
                        | Key::Escape
                ) || (modifiers.command && matches!(key, Key::A | Key::V | Key::X | Key::Y | Key::Z))
            }
            Event::PointerButton { pos, button: PointerButton::Primary, pressed, .. } => {
                app.canvas.contains(*pos)
                    && (*pressed
                        || i.pointer.button_double_clicked(PointerButton::Primary)
                        || i.pointer.button_triple_clicked(PointerButton::Primary))
            }
            Event::PointerButton { pos, button: PointerButton::Secondary, .. } => app.canvas.contains(*pos),
            Event::PointerMoved(_) => app.canvas.drag_selecting(),
            _ => false,
        })
    })
}

/// The app's Touch Bar and what it last showed.
#[derive(Default)]
pub struct TouchBarHost {
    bar: Option<TouchBar>,
    /// The language the bar's labels are in.
    lang: Option<Lang>,
    /// Attaching failed once (no AppKit window): not tried again.
    unavailable: bool,
    suggestions: Option<(Asked, Option<TypingSuggestions>)>,
    /// The last state sent to the bar, and the editing context it represented.
    last: Option<(Asked, State)>,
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
        let actions = bar.take_actions();
        let canvas_focused = app.canvas.focused(ctx);
        let pending_input = editor_input_pending(app, ctx);
        if pending_input {
            // The next logic pass can see where the canvas input actually left the caret.
            ctx.request_repaint();
        }
        self.run_actions(app, actions, canvas_focused, pending_input);
        let state = self.state(app, canvas_focused);
        if let Some(bar) = &mut self.bar
            && let Some(delay) = bar.update(&state, app.animations_on())
        {
            ctx.request_repaint_after(delay);
        }
    }

    fn run_actions(&self, app: &mut WordApp, actions: Vec<Action>, canvas_focused: bool, pending_input: bool) {
        let Some((shown, state)) = &self.last else { return };
        for action in actions {
            if !enabled(app) || shown.document != app.session.document_id() {
                break;
            }
            // Suggestions also belong to the displayed caret and dictionary, not the state an
            // intervening keystroke, other queued action, or pack installation left behind.
            if matches!(action, Action::Suggestion { .. })
                && (pending_input || state.hide_suggestions || suggestions_hidden(app, canvas_focused) || *shown != Asked::at(&app.session))
            {
                continue;
            }
            let (id, params) = command(&action);
            if let Err(e) = app.run(id, params) {
                // The command reported its refusal on the status line as any other would.
                log::info!("touch bar: {id}: {e}");
            }
        }
    }

    fn state(&mut self, app: &WordApp, canvas_focused: bool) -> State {
        if !enabled(app) {
            self.last = None;
            return State::default();
        }
        let s = &app.session;
        let asked = Asked::at(s);
        let hide_suggestions = suggestions_hidden(app, canvas_focused);
        let highlighter = s.last_highlight().rgb().map(|c| [c.0, c.1, c.2]);
        if let Some((a, state)) = &self.last
            // A column can change its ranges without changing either selection endpoint.
            && !asked.column_selection
            && *a == asked
            && state.hide_suggestions == hide_suggestions
            && state.highlighter == highlighter
        {
            return state.clone();
        }
        let st = wordcraft_engine::cmd::format::state(s);
        let flag = |k: &str| st.get(k).and_then(Value::as_bool).unwrap_or(false);
        let suggestions = if hide_suggestions {
            None
        } else {
            if self.suggestions.as_ref().is_none_or(|(a, _)| *a != asked) {
                self.suggestions = Some((asked.clone(), installed_typing_suggestions(s, SUGGESTION_SLOTS)));
            }
            self.suggestions.as_ref().and_then(|(_, t)| t.as_ref())
        };
        let state = State {
            enabled: true,
            hide_suggestions,
            bold: flag("bold"),
            italic: flag("italic"),
            highlighted: st.get("highlight").is_some_and(Value::is_string),
            highlighter,
            word: suggestions.filter(|t| !t.word.is_empty()).map(|t| t.word.clone()),
            suggestions: suggestions.map(|t| t.suggestions.clone()).unwrap_or_default(),
        };
        self.last = Some((asked, state.clone()));
        state
    }
}

/// The command a button runs, with its parameters.
fn command(action: &Action) -> (&'static str, Value) {
    match action {
        Action::Bold => ("format.bold", json!({})),
        Action::Italic => ("format.italic", json!({})),
        Action::HighlightColor(i) => ("format.highlight", json!({"color": COLORS.get(*i).copied().unwrap_or_default().ooxml()})),
        Action::Shrink => ("format.shrinkFont", json!({})),
        Action::Grow => ("format.growFont", json!({})),
        Action::Suggestion { text, at_sentence_start } => ("review.replaceWord", json!({"text": text, "atSentenceStart": at_sentence_start})),
    }
}

/// The bar's labels in the interface language and its colours.
fn config(lang: Lang) -> Config {
    let t = |s: &str| i18n::tr(lang, s).to_string();
    Config {
        labels: Labels {
            bold: t("Bold"),
            italic: t("Italic"),
            highlight: t("Text Highlight Color"),
            shrink: t("Decrease Font Size"),
            grow: t("Increase Font Size"),
            suggestion: t("Word Suggestion"),
        },
        swatches: COLORS.iter().map(|h| Swatch { name: t(h.name()), rgb: h.rgb().map(|c| [c.0, c.1, c.2]) }).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word_app() -> WordApp {
        let mut s = Session::new(wordcraft_doc::Document::new());
        s.run("document.setText", &json!({"text": "word"})).unwrap();
        s.run("caret.docEnd", &json!({})).unwrap();
        WordApp::new(s, crate::Services::default())
    }

    #[test]
    fn queued_caret_input_blocks_a_suggestion_but_hover_does_not() {
        let mut app = word_app();
        let mut host = TouchBarHost::default();
        let ctx = egui::Context::default();
        let before = app.session.sel.clone();
        let word = host.state(&app, true).word.unwrap();
        let action = Action::Suggestion { text: word, at_sentence_start: false };
        let left = egui::Event::Key { key: egui::Key::ArrowLeft, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
        let hover = egui::Event::PointerMoved(egui::pos2(1.0, 1.0));
        for (event, should_apply) in [(left, false), (hover, true)] {
            let raw = egui::RawInput { events: vec![event], ..Default::default() };
            ctx.run_ui(raw, |ui| {
                let pending_input = editor_input_pending(&app, ui.ctx());
                host.run_actions(&mut app, vec![action.clone()], true, pending_input);
            })
            .drop_without_applying_deltas();
            assert_eq!(app.session.sel.focus > before.focus, should_apply);
        }
    }

    #[test]
    fn setting_the_same_caret_clears_the_touch_bars_pending_bold() {
        let mut app = word_app();
        let mut host = TouchBarHost::default();
        app.session.run("format.bold", &json!({})).unwrap();
        assert!(host.state(&app, true).bold);
        let at = app.session.sel.focus.clone();
        app.session.run("caret.set", &json!({"pos": at})).unwrap();
        assert!(!host.state(&app, true).bold);
    }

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
