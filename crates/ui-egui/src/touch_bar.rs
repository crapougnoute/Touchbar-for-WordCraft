//! The MacBook Pro Touch Bar: editing tools on the left, a collapsible three-cell suggestion
//! strip on the right. Suggestions follow the proofing language at the caret.
//!
//! The bar runs the same registered commands as the ribbon (`format.*`,
//! `review.replaceWord`), so everything it does is also open to automation. Elsewhere than on
//! macOS [`wordcraft_touchbar::TouchBar`] does nothing.

use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use wordcraft_doc::props::{CharProps, Highlight};
use wordcraft_engine::cmd::review::{TypingRequest, TypingSuggestions};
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

/// The sizes offered, the ribbon's list.
const SIZES: &[f32] = &wordcraft_engine::cmd::format::SIZES;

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
            waiting: s.pending.clone(),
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
        || app.canvas.ime_join_text.is_some()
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
                app.canvas.canvas_rect.is_some_and(|r| r.contains(*pos))
                    && (*pressed
                        || i.pointer.button_double_clicked(PointerButton::Primary)
                        || i.pointer.button_triple_clicked(PointerButton::Primary))
            }
            Event::PointerButton { pos, button: PointerButton::Secondary, .. } => app.canvas.canvas_rect.is_some_and(|r| r.contains(*pos)),
            Event::PointerMoved(_) => app.canvas.drag_selecting(),
            _ => false,
        })
    })
}

const TYPING_PAUSE: Duration = Duration::from_millis(140);

type ResultReceiver = Receiver<TypingSuggestions>;

/// The app's Touch Bar and what it last showed.
#[derive(Default)]
pub struct TouchBarHost {
    bar: Option<TouchBar>,
    /// What the bar's labels and colours were built from: the interface language and the theme.
    built_for: Option<(Lang, Vec<wordcraft_doc::Rgb>)>,
    config: Config,
    /// Attaching failed once (no AppKit window): not tried again.
    unavailable: bool,
    suggestions: Option<(Asked, Option<TypingSuggestions>)>,
    deadline: Option<Instant>,
    job: Option<(Asked, ResultReceiver)>,
    /// The last state sent to the bar, and the editing context it represented.
    last: Option<(Asked, State)>,
}

impl TouchBarHost {
    /// One frame: attach the bar to `window` the first time, run the buttons pressed since the
    /// last frame, then show the formatting and suggestions at the selection.
    pub fn tick(&mut self, app: &mut WordApp, ctx: &egui::Context, window: &dyn HasWindowHandle) {
        if self.unavailable {
            return;
        }
        let lang = Lang::from_pref(&app.ui.language);
        let theme = &app.session.doc.settings.theme_colors;
        let rebuild = self.built_for.as_ref().is_none_or(|(l, t)| *l != lang || t != theme);
        if rebuild {
            self.config = config(lang, theme);
            self.built_for = Some((lang, theme.clone()));
        }
        let bar = self.bar.get_or_insert_with(|| {
            let ctx = ctx.clone();
            TouchBar::new(self.config.clone(), Box::new(move || ctx.request_repaint()))
        });
        if !bar.is_attached() && !bar.attach(window) {
            self.unavailable = true;
            self.bar = None;
            return;
        }
        if rebuild {
            bar.set_config(self.config.clone());
        }
        let actions = bar.take_actions();
        let canvas_focused = app.canvas.focused && ctx.input(|i| i.focused);
        let pending_input = canvas_focused && editor_input_pending(app, ctx);
        self.run_actions(app, actions, canvas_focused, pending_input);
        let asked = Asked::at(&app.session);
        let eligible = enabled(app) && !suggestions_hidden(app, canvas_focused);
        self.refresh_suggestions(app, ctx, &asked, eligible, pending_input, Instant::now());
        let state = self.state(app, canvas_focused, &asked);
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
                && (pending_input
                    || state.hide_suggestions
                    || suggestions_hidden(app, canvas_focused)
                    || *shown != Asked::at(&app.session)
                    || !self.suggestions.as_ref().is_some_and(|(key, result)| key == shown && result.is_some()))
            {
                continue;
            }
            let Some((id, params)) = command(&action, &self.config) else { continue };
            match app.run(id, params) {
                // The font colour button then wears the colour, as the ribbon's does.
                Ok(_) => {
                    if let Action::FontColor(i) = action
                        && let Some(rgb) = self.config.font_colors.get(i).and_then(|c| c.rgb)
                    {
                        app.canvas.last_font_color = hex(rgb);
                    }
                }
                // The command reported its refusal on the status line as any other would.
                Err(e) => log::info!("touch bar: {id}: {e}"),
            }
        }
    }

    fn refresh_suggestions(&mut self, app: &WordApp, ctx: &egui::Context, asked: &Asked, eligible: bool, pending_input: bool, now: Instant) {
        self.collect_suggestions(app, asked, eligible && !pending_input);
        if !eligible {
            self.deadline = None;
            self.suggestions = None;
            return;
        }
        if pending_input {
            self.deadline = Some(now + TYPING_PAUSE);
            self.suggestions = None;
        }
        if self.suggestions.as_ref().is_some_and(|(key, _)| key == asked) || self.job.as_ref().is_some_and(|(key, _)| key == asked) {
            return;
        }
        let due = *self.deadline.get_or_insert(now + TYPING_PAUSE);
        if now < due {
            ctx.request_repaint_after(due - now);
        } else if self.job.is_none() {
            self.deadline = None;
            self.start_lookup(app, ctx, asked);
        }
    }

    fn collect_suggestions(&mut self, app: &WordApp, asked: &Asked, accept: bool) {
        let Some((key, receiver)) = &self.job else { return };
        let result = match receiver.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => None,
        };
        if accept && key == asked && self.deadline.is_none() {
            let result = result.map(|mut result| {
                let max = SUGGESTION_SLOTS - 1;
                if !result.word.is_empty() && result.suggestions.len() < max {
                    for candidate in wordcraft_touchbar::spelling_alternatives(&result.word, &result.lang.tag(), app.session.prefs.check_spelling) {
                        if candidate != result.word && !result.suggestions.contains(&candidate) {
                            result.suggestions.push(candidate);
                            if result.suggestions.len() == max {
                                break;
                            }
                        }
                    }
                }
                result
            });
            self.suggestions = Some((asked.clone(), result));
        }
        self.job = None;
    }

    fn start_lookup(&mut self, app: &WordApp, ctx: &egui::Context, asked: &Asked) {
        if let Some(request) = TypingRequest::at(&app.session) {
            let (tx, rx) = mpsc::channel();
            let ctx = ctx.clone();
            let worker = std::thread::Builder::new().name("touch-bar-suggestions".into()).spawn(move || {
                let _ = tx.send(request.resolve(SUGGESTION_SLOTS));
                ctx.request_repaint();
            });
            match worker {
                Ok(_) => {
                    self.job = Some((asked.clone(), rx));
                    return;
                }
                Err(e) => log::warn!("could not start Touch Bar suggestions: {e}"),
            }
        }
        self.suggestions = Some((asked.clone(), None));
    }

    fn state(&mut self, app: &WordApp, canvas_focused: bool, asked: &Asked) -> State {
        if !enabled(app) {
            self.last = None;
            return State::default();
        }
        let s = &app.session;
        let hide_suggestions = suggestions_hidden(app, canvas_focused);
        let (bold, italic, underline, highlighted, font_size) = self
            .last
            .as_ref()
            // A column can change its ranges without changing either selection endpoint.
            .filter(|(key, _)| !asked.column_selection && key == asked)
            .map_or_else(
                || {
                    let (bold, italic, highlighted) = wordcraft_engine::cmd::format::native_toggles(s);
                    // The size and underline the ribbon shows: a null size when the selection mixes sizes.
                    let format = wordcraft_engine::cmd::format::state(s);
                    let size = format.get("size").and_then(Value::as_f64).map(|v| v as f32);
                    (bold, italic, format["underline"].as_bool().unwrap_or(false), highlighted, size)
                },
                |(_, state)| (state.bold, state.italic, state.underline, state.highlighted, state.font_size),
            );
        // While a lookup for the new caret is pending (typing), keep the words shown instead of
        // blanking them on every keystroke. Taps on them are refused until the lookup lands.
        let (word, suggestions) = match self.suggestions.as_ref().filter(|(key, _)| key == asked) {
            _ if hide_suggestions => (None, Vec::new()),
            Some((_, result)) => {
                let result = result.as_ref();
                (result.filter(|t| !t.word.is_empty()).map(|t| t.word.clone()), result.map(|t| t.suggestions.clone()).unwrap_or_default())
            }
            None => self.last.as_ref().map(|(_, state)| (state.word.clone(), state.suggestions.clone())).unwrap_or_default(),
        };
        let state = State {
            enabled: true,
            hide_suggestions,
            bold,
            italic,
            underline,
            highlighted,
            highlighter: s.last_highlight().rgb().map(|c| [c.0, c.1, c.2]),
            font_color: wordcraft_doc::Rgb::parse(&app.canvas.last_font_color).map(|c| [c.0, c.1, c.2]),
            font_size,
            word,
            suggestions,
        };
        self.last = Some((asked.clone(), state.clone()));
        state
    }
}

/// The command a button runs, with its parameters; None for a colour or size the bar does not offer.
fn command(action: &Action, config: &Config) -> Option<(&'static str, Value)> {
    Some(match action {
        Action::Bold => ("format.bold", json!({})),
        Action::Italic => ("format.italic", json!({})),
        Action::Underline => ("format.underline", json!({})),
        Action::HighlightColor(i) => ("format.highlight", json!({"color": COLORS.get(*i)?.ooxml()})),
        Action::FontColor(i) => ("format.color", json!({"color": config.font_colors.get(*i)?.rgb.map_or_else(|| "auto".into(), hex)})),
        Action::Shrink => ("format.shrinkFont", json!({})),
        Action::Grow => ("format.growFont", json!({})),
        Action::FontSize(i) => ("format.size", json!({"size": SIZES.get(*i)?})),
        Action::Suggestion { text, at_sentence_start } => ("review.replaceWord", json!({"text": text, "atSentenceStart": at_sentence_start})),
    })
}

/// The bar's labels in the interface language and its colours.
fn hex([r, g, b]: [u8; 3]) -> String {
    format!("{r:02X}{g:02X}{b:02X}")
}

/// The font colours the ribbon offers: Automatic, the theme colours and their tints, then the
/// standard colours. Swatches are named by their hex value, as the ribbon's have no names.
fn font_colors(lang: Lang, theme: &[wordcraft_doc::Rgb]) -> Vec<Swatch> {
    let named = |c: wordcraft_doc::Rgb| Swatch { name: c.hex(), rgb: Some([c.0, c.1, c.2]) };
    let standard = crate::widgets::STANDARD_COLORS.iter().filter_map(|h| wordcraft_doc::Rgb::parse(h));
    std::iter::once(Swatch { name: i18n::tr(lang, "Automatic").to_string(), rgb: None })
        .chain(crate::widgets::theme_rows(theme).into_iter().flatten().chain(standard).map(named))
        .collect()
}

fn config(lang: Lang, theme: &[wordcraft_doc::Rgb]) -> Config {
    let t = |s: &str| i18n::tr(lang, s).to_string();
    Config {
        labels: Labels {
            bold: t("Bold"),
            italic: t("Italic"),
            underline: t("Underline"),
            highlight: t("Text Highlight Color"),
            font_color: t("Font Color"),
            font_size: t("Font Size"),
            shrink: t("Decrease Font Size"),
            grow: t("Increase Font Size"),
            suggestion: t("Word Suggestion"),
        },
        swatches: COLORS.iter().map(|h| Swatch { name: t(h.name()), rgb: h.rgb().map(|c| [c.0, c.1, c.2]) }).collect(),
        font_colors: font_colors(lang, theme),
        font_sizes: SIZES.to_vec(),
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
        let asked = Asked::at(&app.session);
        host.suggestions = Some((asked.clone(), wordcraft_engine::cmd::review::typing_suggestions(&app.session, 2)));
        let word = host.state(&app, true, &asked).word.unwrap();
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

    /// Typing does not blank the strip: the words stay until the new lookup lands, and a tap on
    /// them meanwhile changes nothing.
    #[test]
    fn words_stay_shown_while_the_next_lookup_is_pending() {
        let mut app = word_app();
        let mut host = TouchBarHost::default();
        let asked = Asked::at(&app.session);
        host.suggestions = Some((asked.clone(), wordcraft_engine::cmd::review::typing_suggestions(&app.session, 2)));
        let before = host.state(&app, true, &asked);
        assert!(before.word.is_some());
        app.session.run("text.insert", &json!({"text": "s"})).unwrap();
        let typed = Asked::at(&app.session);
        let held = host.state(&app, true, &typed);
        assert_eq!((&held.word, &held.suggestions), (&before.word, &before.suggestions));
        let text = app.session.doc.plain_text(wordcraft_doc::StoryRef::Body);
        host.run_actions(&mut app, vec![Action::Suggestion { text: held.word.unwrap(), at_sentence_start: false }], true, false);
        assert_eq!(app.session.doc.plain_text(wordcraft_doc::StoryRef::Body), text);
    }

    #[test]
    fn a_lookup_finishing_during_new_input_does_not_publish_its_word() {
        let app = word_app();
        let asked = Asked::at(&app.session);
        let (tx, rx) = mpsc::channel();
        let mut host = TouchBarHost { job: Some((asked.clone(), rx)), ..Default::default() };
        tx.send(wordcraft_engine::cmd::review::typing_suggestions(&app.session, 2).unwrap()).unwrap();
        host.refresh_suggestions(&app, &egui::Context::default(), &asked, true, true, Instant::now());
        assert!(host.state(&app, true, &asked).word.is_none());
    }

    #[test]
    fn setting_the_same_caret_clears_the_touch_bars_pending_bold() {
        let mut app = word_app();
        let mut host = TouchBarHost::default();
        app.session.run("format.bold", &json!({})).unwrap();
        assert!(host.state(&app, true, &Asked::at(&app.session)).bold);
        let at = app.session.sel.focus.clone();
        app.session.run("caret.set", &json!({"pos": at})).unwrap();
        assert!(!host.state(&app, true, &Asked::at(&app.session)).bold);
    }

    /// Every colour the bar offers is one `format.highlight` accepts.
    #[test]
    fn every_offered_colour_is_accepted_by_the_highlight_command() {
        let mut s = wordcraft_engine::Session::new(wordcraft_doc::Document::new());
        s.run("document.setText", &json!({"text": "word"})).unwrap();
        s.run("select.all", &json!({})).unwrap();
        for i in 0..COLORS.len() {
            let (id, params) = command(&Action::HighlightColor(i), &Config::default()).unwrap();
            assert!(s.run(id, &params).is_ok(), "{params}");
        }
    }

    /// Every font colour and size the bar offers is one its command accepts, and each colour
    /// is a different one.
    #[test]
    fn every_offered_font_colour_and_size_is_accepted_by_its_command() {
        let mut s = wordcraft_engine::Session::new(wordcraft_doc::Document::new());
        s.run("document.setText", &json!({"text": "word"})).unwrap();
        s.run("select.all", &json!({})).unwrap();
        let config = config(Lang::from_pref(""), &s.doc.settings.theme_colors);
        // Automatic, six rows of theme colours and the standard colours, as the ribbon offers.
        assert!(config.font_colors.len() > 60, "{}", config.font_colors.len());
        for (i, swatch) in config.font_colors.iter().enumerate() {
            let (id, params) = command(&Action::FontColor(i), &config).unwrap();
            assert!(s.run(id, &params).is_ok(), "{params}");
            let applied = wordcraft_engine::cmd::format::state(&s)["color"].as_str().map(str::to_ascii_uppercase);
            if let Some(rgb) = swatch.rgb {
                assert_eq!(applied, Some(hex(rgb)), "{params}");
            }
        }
        for i in 0..config.font_sizes.len() {
            let (id, params) = command(&Action::FontSize(i), &config).unwrap();
            assert!(s.run(id, &params).is_ok(), "{params}");
        }
        assert!(command(&Action::FontSize(config.font_sizes.len()), &config).is_none());
    }

    /// The size between A− and A+ follows the selection, and shows none for mixed sizes.
    #[test]
    fn the_size_shown_follows_the_selection() {
        let mut app = word_app();
        let mut host = TouchBarHost::default();
        let shown = |host: &mut TouchBarHost, app: &WordApp| host.state(app, true, &Asked::at(&app.session)).font_size;
        let before = shown(&mut host, &app);
        assert!(before.is_some());
        app.session.run("select.all", &json!({})).unwrap();
        app.session.run("format.growFont", &json!({})).unwrap();
        let grown = shown(&mut host, &app);
        assert!(grown > before, "{grown:?} {before:?}");
        app.session.run("document.setText", &json!({"text": "two words"})).unwrap();
        app.session.run("select.all", &json!({})).unwrap();
        app.session.run("format.size", &json!({"size": 20})).unwrap();
        app.session.run("select.text", &json!({"text": "words"})).unwrap();
        app.session.run("format.size", &json!({"size": 30})).unwrap();
        app.session.run("select.all", &json!({})).unwrap();
        assert_eq!(shown(&mut host, &app), None);
    }
}
