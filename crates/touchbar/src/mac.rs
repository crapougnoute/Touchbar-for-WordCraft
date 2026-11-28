//! The Touch Bar through AppKit (`NSTouchBar`). This is the one module of the workspace that may
//! use `unsafe`, for the AppKit calls objc2 can't check; every block says why it is sound.
//!
//! The editing tools stay to the left of AppKit's collapsible candidate list. It is attached
//! only to WordCraft's view and window, not to the system Control Strip.
#![allow(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, ProtocolObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSAnimatablePropertyContainer, NSAnimationContext, NSButton, NSButtonType, NSCandidateListTouchBarItem,
    NSCandidateListTouchBarItemDelegate, NSColor, NSControl, NSControlStateValueOff, NSControlStateValueOn, NSCustomTouchBarItem, NSImage,
    NSPopoverTouchBarItem, NSSpellChecker, NSTouchBar, NSTouchBarItem, NSTouchBarItemIdentifierFlexibleSpace, NSTouchBarItemPriorityLow, NSView,
    NSWindow,
};
use objc2_foundation::{NSArray, NSInteger, NSObjectProtocol, NSRange, NSSet, NSString};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::model::{self, Item, SUGGESTION_SLOTS, Tag};
use crate::{Action, Config, State};

pub(crate) fn spelling_alternatives(word: &str, language: &str, check_spelling: bool) -> Vec<String> {
    if MainThreadMarker::new().is_none() || word.is_empty() || word.len() > 64 || language == "und" {
        return Vec::new();
    }
    let checker = NSSpellChecker::sharedSpellChecker();
    let available = checker.availableLanguages();
    let language = language.replace('_', "-");
    let base = language.split('-').next().unwrap_or(&language);
    let locale = available
        .iter()
        .find(|name| name.to_string().replace('_', "-").eq_ignore_ascii_case(&language))
        .or_else(|| available.iter().find(|name| name.to_string().eq_ignore_ascii_case(base)));
    // Never ask macOS to choose a language automatically or to substitute a different language.
    let Some(locale) = locale else { return Vec::new() };
    let text = NSString::from_str(word);
    let range = NSRange::new(0, word.encode_utf16().count());
    let guesses =
        check_spelling.then(|| checker.guessesForWordRange_inString_language_inSpellDocumentWithTag(range, &text, Some(&locale), 0)).flatten();
    let completions = checker.completionsForPartialWordRange_inString_language_inSpellDocumentWithTag(range, &text, Some(&locale), 0);
    guesses
        .iter()
        .chain(completions.iter())
        .flat_map(|list| list.iter())
        .take(16)
        .map(|candidate| candidate.to_string())
        .filter(|text| !text.is_empty() && !text.chars().any(char::is_whitespace))
        .collect()
}

/// An index from a held touch is stale when the app changes the candidates before release.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CandidatePress {
    Idle,
    Tracking,
    Stale,
}

/// The buttons pressed, waiting for the app's next frame, and how to wake it.
struct Ivars {
    pressed: RefCell<Vec<Tag>>,
    candidate_press: Cell<CandidatePress>,
    wake: Box<dyn Fn()>,
    /// The highlighter's colour picker, opened when the highlighter is pressed.
    colors: RefCell<Option<Retained<NSPopoverTouchBarItem>>>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and `Target` does not implement `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "WordCraftTouchBarTarget"]
    #[ivars = Ivars]
    struct Target;

    impl Target {
        // SAFETY: an action method: AppKit calls it on the main thread with the control that was
        // pressed and expects nothing back. Only our buttons have it as their action.
        #[unsafe(method(pressed:))]
        fn pressed(&self, sender: &NSControl) {
            let Some(tag) = Tag::decode(sender.tag()) else { return };
            if tag == Tag::Highlight {
                // The highlighter asks for the colour first; the colour pressed then highlights.
                if let Ok(colors) = self.ivars().colors.try_borrow()
                    && let Some(colors) = colors.as_ref()
                {
                    // SAFETY: `showPopover:` accepts a nil sender.
                    unsafe { colors.showPopover(None) };
                }
                return;
            }
            self.push(tag);
        }
    }

    unsafe impl NSObjectProtocol for Target {}

    unsafe impl NSCandidateListTouchBarItemDelegate for Target {
        // SAFETY: AppKit calls this delegate on the main thread when a candidate touch starts.
        #[unsafe(method(candidateListTouchBarItem:beginSelectingCandidateAtIndex:))]
        fn begin_selecting(&self, _item: &NSCandidateListTouchBarItem, _index: NSInteger) {
            self.ivars().candidate_press.set(CandidatePress::Tracking);
        }

        // SAFETY: AppKit calls this delegate on the main thread when selection ends. Only
        // indices within our cells are valid; cancellation (NSNotFound) is ignored.
        #[unsafe(method(candidateListTouchBarItem:endSelectingCandidateAtIndex:))]
        fn end_selecting(&self, _item: &NSCandidateListTouchBarItem, index: NSInteger) {
            if self.ivars().candidate_press.replace(CandidatePress::Idle) != CandidatePress::Stale
                && let Ok(i) = usize::try_from(index)
                && i < SUGGESTION_SLOTS
            {
                self.push(Tag::Suggestion(i));
            }
        }
    }
);

impl Target {
    fn new(mtm: MainThreadMarker, wake: Box<dyn Fn()>) -> Retained<Target> {
        let this = Target::alloc(mtm).set_ivars(Ivars {
            pressed: RefCell::new(Vec::new()),
            candidate_press: Cell::new(CandidatePress::Idle),
            wake,
            colors: RefCell::new(None),
        });
        // SAFETY: NSObject's designated initializer takes no arguments and returns the object.
        unsafe { msg_send![super(this), init] }
    }

    fn push(&self, tag: Tag) {
        // Never panics across the Objective-C boundary: a re-entered borrow drops the press.
        if let Ok(mut pressed) = self.ivars().pressed.try_borrow_mut() {
            pressed.push(tag);
        }
        (self.ivars().wake)();
    }

    fn invalidate_candidate_press(&self) {
        let press = &self.ivars().candidate_press;
        if press.get() == CandidatePress::Tracking {
            press.set(CandidatePress::Stale);
        }
    }

    fn set_colors(&self, colors: Option<Retained<NSPopoverTouchBarItem>>) {
        if let Ok(mut slot) = self.ivars().colors.try_borrow_mut() {
            *slot = colors;
        }
    }
}

/// The bar's AppKit objects, attached to the app's view and window while it lives.
struct Ui {
    view: Retained<NSView>,
    window: Option<Retained<NSWindow>>,
    bar: Retained<NSTouchBar>,
    target: Retained<Target>,
    bold: Retained<NSButton>,
    italic: Retained<NSButton>,
    highlight: Retained<NSButton>,
    colors: Retained<NSPopoverTouchBarItem>,
    suggestions: Retained<NSCandidateListTouchBarItem>,
    /// Every button with `Target` as its target, cleared when the bar goes.
    buttons: Vec<Retained<NSButton>>,
}

impl Ui {
    fn set_candidates(&self, state: &State) {
        self.target.invalidate_candidate_press();
        let collapsed = self.suggestions.isCollapsed();
        let titles: [_; SUGGESTION_SLOTS] = std::array::from_fn(|i| ns(&state.suggestion_title(i)));
        let objects = titles.each_ref().map(|w| -> &AnyObject { w });
        self.suggestions.setCandidates_forSelectedRange_inString(&NSArray::from_slice(&objects), NSRange::new(0, 0), None);
        // Updating words must not unfold a manually collapsed strip.
        if self.suggestions.isCollapsed() != collapsed {
            self.suggestions.setCollapsed(collapsed);
        }
    }
}

impl Drop for Ui {
    fn drop(&mut self) {
        self.suggestions.setDelegate(None);
        self.target.ivars().candidate_press.set(CandidatePress::Idle);
        self.target.set_colors(None);
        for b in &self.buttons {
            // SAFETY: a nil target is always valid; the button then sends its action nowhere.
            unsafe { b.setTarget(None) };
        }
        self.view.setTouchBar(None);
        if let Some(window) = &self.window {
            window.setTouchBar(None);
        }
    }
}

/// A temporary hide for a selection, distinct from the user's choice with the chevron.
struct SuppressedStrip {
    collapsed: bool,
    remove_at: Option<Instant>,
}

const STRIP_TRANSITION: Duration = Duration::from_millis(160);

pub(crate) struct Inner {
    config: Config,
    /// Until the first attach, which makes the target that keeps it.
    wake: Option<Box<dyn Fn()>>,
    target: Option<Retained<Target>>,
    ui: Option<Ui>,
    /// What the bar shows; None makes the next update send everything.
    shown: Option<State>,
    /// Native toggle buttons flip themselves when pressed, even if the command does not run.
    refresh_toggles: bool,
    items: Vec<Item>,
    suppressed: Option<SuppressedStrip>,
}

impl Inner {
    pub(crate) fn new(config: Config, wake: Box<dyn Fn()>) -> Inner {
        Inner { config, wake: Some(wake), target: None, ui: None, shown: None, refresh_toggles: false, items: Vec::new(), suppressed: None }
    }

    pub(crate) fn attach(&mut self, window: &dyn HasWindowHandle) -> bool {
        if self.ui.is_some() {
            return true;
        }
        let Some(mtm) = MainThreadMarker::new() else { return false };
        let Ok(handle) = window.window_handle() else { return false };
        let RawWindowHandle::AppKit(appkit) = handle.as_raw() else { return false };
        // SAFETY: an AppKit window handle's `ns_view` is a live NSView while the handle is
        // borrowed (raw-window-handle's contract); retaining it keeps it alive after that.
        let Some(view) = (unsafe { Retained::retain(appkit.ns_view.as_ptr().cast::<NSView>()) }) else { return false };
        let target = match &self.target {
            Some(t) => t.clone(),
            None => {
                let t = Target::new(mtm, self.wake.take().unwrap_or_else(|| Box::new(|| {})));
                self.target = Some(t.clone());
                t
            }
        };
        self.ui = Some(build(mtm, &target, &self.config, view));
        self.shown = None;
        self.items.clear();
        true
    }

    pub(crate) fn is_attached(&self) -> bool {
        self.ui.is_some()
    }

    pub(crate) fn set_config(&mut self, config: Config) {
        if config == self.config {
            return;
        }
        self.config = config;
        let (Some(mtm), Some(target)) = (MainThreadMarker::new(), self.target.clone()) else { return };
        if let Some(old) = self.ui.take() {
            let view = old.view.clone();
            let collapsed = self.suppressed.take().map_or_else(|| old.suggestions.isCollapsed(), |strip| strip.collapsed);
            drop(old);
            let ui = build(mtm, &target, &self.config, view);
            ui.suggestions.setCollapsed(collapsed);
            self.ui = Some(ui);
            self.shown = None;
            self.items.clear();
        }
    }

    pub(crate) fn update(&mut self, state: &State, animate: bool) -> Option<Duration> {
        // Nothing changed: nothing is sent to AppKit (this runs every frame).
        if self.shown.as_ref() == Some(state) && !self.refresh_toggles && self.suppressed.as_ref().is_none_or(|strip| strip.remove_at.is_none()) {
            return None;
        }
        let ui = self.ui.as_ref()?;
        MainThreadMarker::new()?;
        let first = self.shown.is_none();
        let old = self.shown.take().unwrap_or_default();
        let refresh_toggles = std::mem::take(&mut self.refresh_toggles);
        let on = |b: bool| if b { NSControlStateValueOn } else { NSControlStateValueOff };
        if first || refresh_toggles || old.bold != state.bold {
            ui.bold.setState(on(state.bold));
        }
        if first || refresh_toggles || old.italic != state.italic {
            ui.italic.setState(on(state.italic));
        }
        if first || old.highlighted != state.highlighted || old.highlighter != state.highlighter {
            // The highlighter wears the colour of the highlight under the caret, else none.
            let tint = if state.highlighted { state.highlighter.map(color) } else { None };
            ui.highlight.setBezelColor(tint.as_deref());
        }
        if !state.enabled || state.hide_suggestions {
            ui.target.invalidate_candidate_press();
        } else if first || !old.enabled || old.hide_suggestions || old.word != state.word || old.suggestions != state.suggestions {
            ui.set_candidates(state);
        }
        let delay = self.update_layout(state, animate);
        self.shown = Some(state.clone());
        delay
    }

    fn update_layout(&mut self, state: &State, animate: bool) -> Option<Duration> {
        let ui = self.ui.as_ref()?;
        let now = Instant::now();
        let show = state.enabled && !state.hide_suggestions;
        let restore = if show { self.suppressed.take() } else { None };
        if state.enabled && state.hide_suggestions && self.suppressed.is_none() {
            let collapsed = ui.suggestions.isCollapsed();
            let start_transition = animate && self.items.contains(&Item::Suggestions);
            let transitioning = start_transition && hide_strip(&ui.suggestions, collapsed);
            self.suppressed = Some(SuppressedStrip { collapsed, remove_at: transitioning.then(|| now + STRIP_TRANSITION) });
        }
        let delay = self.suppressed.as_mut().and_then(|strip| {
            let at = strip.remove_at.take()?;
            let left = at.saturating_duration_since(now);
            if !animate || !state.enabled || left.is_zero() {
                return None;
            }
            strip.remove_at = Some(at);
            Some(left)
        });
        let mut items = model::items(state);
        if delay.is_some() {
            items.push(Item::Suggestions);
        }
        let reinserting = restore.is_some() && !self.items.contains(&Item::Suggestions);
        if let Some(strip) = &restore
            && ui.suggestions.isCollapsed() != strip.collapsed
        {
            ui.suggestions.setCollapsed(strip.collapsed);
        }
        if items != self.items {
            ui.bar.setDefaultItemIdentifiers(&identifiers(&items));
            self.items = items;
        }
        if restore.is_some() {
            if animate && reinserting {
                strip_alpha(&ui.suggestions, 0.0, Duration::ZERO);
            }
            // If the caret returned mid-fade, reverse from the current opacity. A zero-duration
            // animator update stops an in-flight fade when animations have been turned off.
            strip_alpha(&ui.suggestions, 1.0, if animate { STRIP_TRANSITION } else { Duration::ZERO });
        }
        delay
    }

    pub(crate) fn take_actions(&mut self) -> Vec<Action> {
        let Some(target) = &self.target else { return Vec::new() };
        let pressed = match target.ivars().pressed.try_borrow_mut() {
            Ok(mut p) => std::mem::take(&mut *p),
            Err(_) => return Vec::new(),
        };
        if pressed.is_empty() {
            return Vec::new();
        }
        self.refresh_toggles |= pressed.iter().any(|tag| matches!(tag, Tag::Bold | Tag::Italic));
        let empty = State::default();
        let shown = self.shown.as_ref().unwrap_or(&empty);
        pressed
            .into_iter()
            .filter_map(|tag| {
                if let (Tag::Color(_), Some(ui)) = (tag, &self.ui) {
                    // SAFETY: `dismissPopover:` accepts a nil sender.
                    unsafe { ui.colors.dismissPopover(None) };
                }
                tag.action(shown)
            })
            .collect()
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        // The bar goes (and its buttons forget the target) before the target is released.
        self.ui = None;
    }
}

/// Fade the strip if AppKit exposes its view; otherwise try its own collapse before removal.
fn hide_strip(item: &NSCandidateListTouchBarItem, collapsed: bool) -> bool {
    if strip_alpha(item, 0.0, STRIP_TRANSITION) {
        return true;
    }
    if !collapsed {
        item.setCollapsed(true);
        return true;
    }
    false
}

fn strip_alpha(item: &NSCandidateListTouchBarItem, alpha: f64, duration: Duration) -> bool {
    let Some(view) = item.view() else { return false };
    NSAnimationContext::beginGrouping();
    NSAnimationContext::currentContext().setDuration(duration.as_secs_f64());
    view.animator().setAlphaValue(alpha);
    NSAnimationContext::endGrouping();
    true
}

fn color([r, g, b]: [u8; 3]) -> Retained<NSColor> {
    NSColor::colorWithSRGBRed_green_blue_alpha(f64::from(r) / 255.0, f64::from(g) / 255.0, f64::from(b) / 255.0, 1.0)
}

fn ns(s: &str) -> Retained<NSString> {
    NSString::from_str(s)
}

const BOLD: &str = "org.wordcraft.touchbar.bold";
const ITALIC: &str = "org.wordcraft.touchbar.italic";
const HIGHLIGHT: &str = "org.wordcraft.touchbar.highlight";
const SHRINK: &str = "org.wordcraft.touchbar.shrink";
const GROW: &str = "org.wordcraft.touchbar.grow";
const SUGGESTIONS_ID: &str = "org.wordcraft.touchbar.suggestions";

/// The main bar's identifiers for `items`, in order.
fn identifiers(items: &[Item]) -> Retained<NSArray<NSString>> {
    // SAFETY: AppKit defines this immutable identifier constant before any code of the app runs.
    let flexible = unsafe { NSTouchBarItemIdentifierFlexibleSpace };
    let owned: Vec<Option<Retained<NSString>>> = items
        .iter()
        .map(|item| match item {
            Item::Highlight => Some(ns(HIGHLIGHT)),
            Item::Bold => Some(ns(BOLD)),
            Item::Italic => Some(ns(ITALIC)),
            Item::Suggestions => Some(ns(SUGGESTIONS_ID)),
            Item::Shrink => Some(ns(SHRINK)),
            Item::Grow => Some(ns(GROW)),
            Item::Flexible => None,
        })
        .collect();
    let refs: Vec<&NSString> = items
        .iter()
        .zip(&owned)
        .filter_map(|(item, id)| match item {
            Item::Flexible => Some(flexible),
            _ => id.as_deref(),
        })
        .collect();
    NSArray::from_slice(&refs)
}

/// A button sending `tag` to `target`: an SF Symbol when given and the system has it, else `title`.
fn button(mtm: MainThreadMarker, target: &Target, tag: Tag, symbol: Option<&str>, title: &str, label: &str) -> Retained<NSButton> {
    let label = ns(label);
    let image = symbol.and_then(|s| NSImage::imageWithSystemSymbolName_accessibilityDescription(&ns(s), Some(&label)));
    let target: &AnyObject = target;
    // SAFETY: `pressed:` is `Target`'s action method, taking the sender. Controls don't retain
    // their target: `Inner` keeps it for as long as the bar, and `Ui::drop` clears the targets.
    let b = unsafe {
        match &image {
            Some(image) => NSButton::buttonWithImage_target_action(image, Some(target), Some(sel!(pressed:)), mtm),
            None => NSButton::buttonWithTitle_target_action(&ns(title), Some(target), Some(sel!(pressed:)), mtm),
        }
    };
    b.setTag(tag.encode());
    b.setAccessibilityLabel(Some(&label));
    b
}

fn custom(mtm: MainThreadMarker, id: &str, view: &NSView, label: &str) -> Retained<NSCustomTouchBarItem> {
    let item = NSCustomTouchBarItem::initWithIdentifier(NSCustomTouchBarItem::alloc(mtm), &ns(id));
    item.setView(view);
    item.setCustomizationLabel(Some(&ns(label)));
    item
}

/// A bar of `items` (identifier, item), shown in that order.
fn bar_of(mtm: MainThreadMarker, items: &[(String, Retained<NSTouchBarItem>)]) -> Retained<NSTouchBar> {
    let bar = NSTouchBar::new(mtm);
    let all: Vec<&NSTouchBarItem> = items.iter().map(|(_, i)| &**i).collect();
    bar.setTemplateItems(&NSSet::from_slice(&all));
    let ids: Vec<Retained<NSString>> = items.iter().map(|(id, _)| ns(id)).collect();
    bar.setDefaultItemIdentifiers(&NSArray::from_retained_slice(&ids));
    bar
}

fn build(mtm: MainThreadMarker, target: &Retained<Target>, config: &Config, view: Retained<NSView>) -> Ui {
    let l = &config.labels;
    let mut buttons = Vec::new();
    let mut keep = |b: Retained<NSButton>| {
        buttons.push(b.clone());
        b
    };
    let toggle = |b: Retained<NSButton>| {
        b.setButtonType(NSButtonType::PushOnPushOff);
        b
    };
    let bold = keep(toggle(button(mtm, target, Tag::Bold, Some("bold"), "B", &l.bold)));
    let italic = keep(toggle(button(mtm, target, Tag::Italic, Some("italic"), "I", &l.italic)));
    let highlight = keep(button(mtm, target, Tag::Highlight, Some("highlighter"), &l.highlight, &l.highlight));
    // A− and A+, as the user reads them on a font size control.
    let shrink = keep(button(mtm, target, Tag::Shrink, None, "A−", &l.shrink));
    let grow = keep(button(mtm, target, Tag::Grow, None, "A+", &l.grow));

    // The colour picker: no button of its own on the bar, the highlighter opens it.
    let swatches: Vec<(String, Retained<NSTouchBarItem>)> = config
        .swatches
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let id = format!("{HIGHLIGHT}.color{i}");
            let b = keep(match s.rgb {
                Some(rgb) => {
                    let b = button(mtm, target, Tag::Color(i), None, "\u{2003}\u{2003}", &s.name);
                    b.setBezelColor(Some(&color(rgb)));
                    b
                }
                None => button(mtm, target, Tag::Color(i), Some("xmark"), &s.name, &s.name),
            });
            let item = custom(mtm, &id, &b, &s.name);
            (id, Retained::into_super(item))
        })
        .collect();
    let colors = NSPopoverTouchBarItem::initWithIdentifier(NSPopoverTouchBarItem::alloc(mtm), &ns(HIGHLIGHT));
    colors.setPopoverTouchBar(&bar_of(mtm, &swatches));
    colors.setCustomizationLabel(Some(&ns(&l.highlight)));
    // The bar shows the highlighter button itself; the popover opens from it.
    colors.setCollapsedRepresentation(&highlight);
    target.set_colors(Some(colors.clone()));

    // The suggestion strip, AppKit's candidate list: three words, folded with its chevron.
    let suggestions = NSCandidateListTouchBarItem::<AnyObject>::initWithIdentifier(NSCandidateListTouchBarItem::alloc(mtm), &ns(SUGGESTIONS_ID));
    suggestions.setCustomizationLabel(Some(&ns(&l.suggestion)));
    suggestions.setAllowsTextInputContextCandidates(false);
    suggestions.setAllowsCollapsing(true);
    suggestions.setCollapsed(false);
    // If the Control Strip leaves too little room, favor the editing tools.
    suggestions.setVisibilityPriority(NSTouchBarItemPriorityLow);
    suggestions.setDelegate(Some(ProtocolObject::from_ref(&**target)));

    let items: Vec<(String, Retained<NSTouchBarItem>)> = vec![
        (HIGHLIGHT.into(), Retained::into_super(colors.clone())),
        (BOLD.into(), Retained::into_super(custom(mtm, BOLD, &bold, &l.bold))),
        (ITALIC.into(), Retained::into_super(custom(mtm, ITALIC, &italic, &l.italic))),
        (SUGGESTIONS_ID.into(), Retained::into_super(suggestions.clone())),
        (SHRINK.into(), Retained::into_super(custom(mtm, SHRINK, &shrink, &l.shrink))),
        (GROW.into(), Retained::into_super(custom(mtm, GROW, &grow, &l.grow))),
    ];
    // Nothing shows until the first update sets the items for the state.
    let bar = bar_of(mtm, &[]);
    let all: Vec<&NSTouchBarItem> = items.iter().map(|(_, i)| &**i).collect();
    bar.setTemplateItems(&NSSet::from_slice(&all));
    view.setTouchBar(Some(&bar));
    let window = view.window();
    if let Some(w) = &window {
        w.setTouchBar(Some(&bar));
    }
    Ui { view, window, bar, target: target.clone(), bold, italic, highlight, colors, suggestions, buttons }
}
