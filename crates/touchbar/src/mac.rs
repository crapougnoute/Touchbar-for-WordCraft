//! The Touch Bar through AppKit (`NSTouchBar`). This is the one module of the workspace that may
//! use `unsafe`, for the AppKit calls objc2 can't check; every block says why it is sound.
#![allow(unsafe_code)]

use std::cell::RefCell;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSButton, NSButtonType, NSColor, NSControl, NSControlStateValueOff, NSControlStateValueOn, NSCustomTouchBarItem, NSImage,
    NSPopoverTouchBarItem, NSTouchBar, NSTouchBarItem, NSTouchBarItemIdentifierFixedSpaceSmall, NSTouchBarItemIdentifierFlexibleSpace, NSView,
    NSWindow,
};
use objc2_foundation::{NSArray, NSObjectProtocol, NSSet, NSString};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::model::{self, Item, SUGGESTIONS, Tag, size_label};
use crate::{Action, Config, State};

/// The buttons pressed, waiting for the app's next frame, and how to wake it.
struct Ivars {
    pressed: RefCell<Vec<Tag>>,
    wake: Box<dyn Fn()>,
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
            // Never panics across the Objective-C boundary: a re-entered borrow drops the press.
            if let Ok(mut pressed) = self.ivars().pressed.try_borrow_mut() {
                pressed.push(tag);
            }
            (self.ivars().wake)();
        }
    }

    unsafe impl NSObjectProtocol for Target {}
);

impl Target {
    fn new(mtm: MainThreadMarker, wake: Box<dyn Fn()>) -> Retained<Target> {
        let this = Target::alloc(mtm).set_ivars(Ivars { pressed: RefCell::new(Vec::new()), wake });
        // SAFETY: NSObject's designated initializer takes no arguments and returns the object.
        unsafe { msg_send![super(this), init] }
    }
}

/// The bar's AppKit objects, attached to the app's view and window while it lives.
struct Ui {
    view: Retained<NSView>,
    window: Option<Retained<NSWindow>>,
    bar: Retained<NSTouchBar>,
    bold: Retained<NSButton>,
    italic: Retained<NSButton>,
    highlight: Retained<NSButton>,
    colors: Retained<NSPopoverTouchBarItem>,
    size: Retained<NSPopoverTouchBarItem>,
    suggestions: Vec<Retained<NSButton>>,
    /// Every button with `Target` as its target, cleared when the bar goes.
    buttons: Vec<Retained<NSButton>>,
}

impl Drop for Ui {
    fn drop(&mut self) {
        self.view.setTouchBar(None);
        if let Some(window) = &self.window {
            window.setTouchBar(None);
        }
        for b in &self.buttons {
            // SAFETY: a nil target is always valid; the button then sends its action nowhere.
            unsafe { b.setTarget(None) };
        }
    }
}

pub(crate) struct Inner {
    config: Config,
    /// Until the first attach, which makes the target that keeps it.
    wake: Option<Box<dyn Fn()>>,
    target: Option<Retained<Target>>,
    ui: Option<Ui>,
    /// What the bar shows; None makes the next update send everything.
    shown: Option<State>,
    items: Vec<Item>,
}

impl Inner {
    pub(crate) fn new(config: Config, wake: Box<dyn Fn()>) -> Inner {
        Inner { config, wake: Some(wake), target: None, ui: None, shown: None, items: Vec::new() }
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
            drop(old);
            self.ui = Some(build(mtm, &target, &self.config, view));
            self.shown = None;
            self.items.clear();
        }
    }

    pub(crate) fn update(&mut self, state: &State) {
        let Some(ui) = &self.ui else { return };
        if MainThreadMarker::new().is_none() {
            return;
        }
        let first = self.shown.is_none();
        let old = self.shown.take().unwrap_or_default();
        let on = |b: bool| if b { NSControlStateValueOn } else { NSControlStateValueOff };
        if first || old.bold != state.bold {
            ui.bold.setState(on(state.bold));
        }
        if first || old.italic != state.italic {
            ui.italic.setState(on(state.italic));
        }
        if first || old.highlighted != state.highlighted {
            ui.highlight.setState(on(state.highlighted));
        }
        if first || old.highlighter != state.highlighter {
            ui.highlight.setBezelColor(state.highlighter.map(color).as_deref());
        }
        if first || old.size != state.size {
            ui.size.setCollapsedRepresentationLabel(&NSString::from_str(&size_label(state.size)));
        }
        for (i, button) in ui.suggestions.iter().enumerate() {
            let text = state.suggestions.get(i);
            if first || old.suggestions.get(i) != text {
                button.setTitle(&NSString::from_str(text.map_or("", String::as_str)));
            }
        }
        if (first || old.misspelled != state.misspelled)
            && let Some(best) = ui.suggestions.first()
        {
            // A correction stands out, as a phone keyboard shows the word it would put in.
            best.setBezelColor(state.misspelled.then(NSColor::systemBlueColor).as_deref());
        }
        let items = model::items(state);
        if first || items != self.items {
            ui.bar.setDefaultItemIdentifiers(&identifiers(&items));
            self.items = items;
        }
        self.shown = Some(state.clone());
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
        let suggestions = self.shown.as_ref().map(|s| s.suggestions.clone()).unwrap_or_default();
        let actions = pressed
            .into_iter()
            .filter_map(|tag| {
                if let Some(ui) = &self.ui {
                    let popover = match tag {
                        Tag::Color(_) => Some(&ui.colors),
                        Tag::Size(_) => Some(&ui.size),
                        _ => None,
                    };
                    if let Some(p) = popover {
                        // SAFETY: `dismissPopover:` accepts a nil sender.
                        unsafe { p.dismissPopover(None) };
                    }
                }
                tag.action(&self.config.sizes, &suggestions)
            })
            .collect();
        // A toggle button flipped itself when pressed: show the app's answer on every control.
        self.shown = None;
        actions
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        // The bar goes (and its buttons forget the target) before the target is released.
        self.ui = None;
    }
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
const COLORS: &str = "org.wordcraft.touchbar.highlightColors";
const SHRINK: &str = "org.wordcraft.touchbar.shrink";
const SIZE: &str = "org.wordcraft.touchbar.size";
const GROW: &str = "org.wordcraft.touchbar.grow";
const SUGGESTION: [&str; SUGGESTIONS] =
    ["org.wordcraft.touchbar.suggestion0", "org.wordcraft.touchbar.suggestion1", "org.wordcraft.touchbar.suggestion2"];

/// The main bar's identifiers for `items`, in order.
fn identifiers(items: &[Item]) -> Retained<NSArray<NSString>> {
    // SAFETY: AppKit defines these immutable identifier constants before any code of the app runs.
    let (space, flexible) = unsafe { (NSTouchBarItemIdentifierFixedSpaceSmall, NSTouchBarItemIdentifierFlexibleSpace) };
    let owned: Vec<Option<Retained<NSString>>> = items
        .iter()
        .map(|item| match item {
            Item::Bold => Some(ns(BOLD)),
            Item::Italic => Some(ns(ITALIC)),
            Item::Highlight => Some(ns(HIGHLIGHT)),
            Item::Colors => Some(ns(COLORS)),
            Item::Shrink => Some(ns(SHRINK)),
            Item::Size => Some(ns(SIZE)),
            Item::Grow => Some(ns(GROW)),
            Item::Suggestion(i) => SUGGESTION.get(*i).map(|id| ns(id)),
            Item::Space | Item::Flexible => None,
        })
        .collect();
    let refs: Vec<&NSString> = items
        .iter()
        .zip(&owned)
        .filter_map(|(item, id)| match item {
            Item::Space => Some(space),
            Item::Flexible => Some(flexible),
            _ => id.as_deref(),
        })
        .collect();
    NSArray::from_slice(&refs)
}

/// A button sending `tag` to `target`: an SF Symbol when the system has it, else `title`.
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

fn popover(mtm: MainThreadMarker, id: &str, label: &str, items: &[(String, Retained<NSTouchBarItem>)]) -> Retained<NSPopoverTouchBarItem> {
    let item = NSPopoverTouchBarItem::initWithIdentifier(NSPopoverTouchBarItem::alloc(mtm), &ns(id));
    item.setPopoverTouchBar(&bar_of(mtm, items));
    item.setCustomizationLabel(Some(&ns(label)));
    item.collapsedRepresentation().setAccessibilityLabel(Some(&ns(label)));
    item
}

fn build(mtm: MainThreadMarker, target: &Target, config: &Config, view: Retained<NSView>) -> Ui {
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
    let highlight = keep(toggle(button(mtm, target, Tag::Highlight, Some("highlighter"), &l.highlight, &l.highlight)));
    let shrink = keep(button(mtm, target, Tag::Shrink, Some("textformat.size.smaller"), "A−", &l.shrink));
    let grow = keep(button(mtm, target, Tag::Grow, Some("textformat.size.larger"), "A+", &l.grow));

    let swatches: Vec<(String, Retained<NSTouchBarItem>)> = config
        .swatches
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let id = format!("{COLORS}.{i}");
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
    let colors = popover(mtm, COLORS, &l.highlight_color, &swatches);
    if let Some(image) = NSImage::imageWithSystemSymbolName_accessibilityDescription(&ns("paintpalette"), Some(&ns(&l.highlight_color))) {
        colors.setCollapsedRepresentationImage(Some(&image));
    } else {
        colors.setCollapsedRepresentationLabel(&ns(&l.highlight_color));
    }

    let sizes: Vec<(String, Retained<NSTouchBarItem>)> = config
        .sizes
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let id = format!("{SIZE}.{i}");
            let text = size_label(Some(*s));
            let b = keep(button(mtm, target, Tag::Size(i), None, &text, &format!("{} {text}", l.font_size)));
            (id.clone(), Retained::into_super(custom(mtm, &id, &b, &text)))
        })
        .collect();
    let size = popover(mtm, SIZE, &l.font_size, &sizes);
    size.setCollapsedRepresentationLabel(&ns(&size_label(None)));

    let suggestions: Vec<Retained<NSButton>> =
        (0..SUGGESTIONS).map(|i| keep(button(mtm, target, Tag::Suggestion(i), None, "", &format!("{} {}", l.suggestion, i + 1)))).collect();

    let mut items: Vec<(String, Retained<NSTouchBarItem>)> = vec![
        (BOLD.into(), Retained::into_super(custom(mtm, BOLD, &bold, &l.bold))),
        (ITALIC.into(), Retained::into_super(custom(mtm, ITALIC, &italic, &l.italic))),
        (HIGHLIGHT.into(), Retained::into_super(custom(mtm, HIGHLIGHT, &highlight, &l.highlight))),
        (COLORS.into(), Retained::into_super(colors.clone())),
        (SHRINK.into(), Retained::into_super(custom(mtm, SHRINK, &shrink, &l.shrink))),
        (SIZE.into(), Retained::into_super(size.clone())),
        (GROW.into(), Retained::into_super(custom(mtm, GROW, &grow, &l.grow))),
    ];
    for (i, b) in suggestions.iter().enumerate() {
        let id = SUGGESTION[i];
        items.push((id.into(), Retained::into_super(custom(mtm, id, b, &l.suggestion))));
    }
    // Nothing shows until the first update sets the items for the state.
    let bar = bar_of(mtm, &[]);
    let all: Vec<&NSTouchBarItem> = items.iter().map(|(_, i)| &**i).collect();
    bar.setTemplateItems(&NSSet::from_slice(&all));

    view.setTouchBar(Some(&bar));
    let window = view.window();
    if let Some(w) = &window {
        w.setTouchBar(Some(&bar));
    }
    Ui { view, window, bar, bold, italic, highlight, colors, size, suggestions, buttons }
}
