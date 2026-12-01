//! WordCraft on the MacBook Pro Touch Bar: Bold, Italic, Underline, the highlighter, the font colour
//! and one A− size A+ block on the left, and a collapsible three-cell word suggestion strip to their right. The strip uses
//! AppKit's [candidate list item](https://developer.apple.com/documentation/appkit/nscandidatelisttouchbaritem).
//!
//! The bar only shows a [`State`] and reports the buttons pressed as [`Action`]s; the app turns
//! those into its registered commands, so the bar can do nothing the automation interface can't.
//! On other systems (and on a Mac without a Touch Bar) [`TouchBar`] does nothing.

use std::time::Duration;

pub use raw_window_handle::HasWindowHandle;

mod model;
pub use model::{Action, Config, Labels, SUGGESTION_SLOTS, State, Swatch};

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
use mac as imp;

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::{Action, Config, Duration, HasWindowHandle, State};

    pub(crate) struct Inner;

    impl Inner {
        pub(crate) fn new(_: Config, _: Box<dyn Fn()>) -> Inner {
            Inner
        }
        pub(crate) fn attach(&mut self, _: &dyn HasWindowHandle) -> bool {
            false
        }
        pub(crate) fn is_attached(&self) -> bool {
            false
        }
        pub(crate) fn set_config(&mut self, _: Config) {}
        pub(crate) fn update(&mut self, _: &State, _: bool) -> Option<Duration> {
            None
        }
        pub(crate) fn take_actions(&mut self) -> Vec<Action> {
            Vec::new()
        }
    }
}

/// Local macOS spelling guesses and completions for one word in an explicitly matched language.
/// No text is sent to a network service by WordCraft. Off macOS, this returns no candidates.
pub fn spelling_alternatives(word: &str, language: &str, check_spelling: bool) -> Vec<String> {
    #[cfg(target_os = "macos")]
    {
        mac::spelling_alternatives(word, language, check_spelling)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (word, language, check_spelling);
        Vec::new()
    }
}

/// The app's Touch Bar. Every method must be called on the main thread (where eframe runs the
/// app); off it they do nothing.
pub struct TouchBar {
    inner: imp::Inner,
}

impl TouchBar {
    /// A bar not shown yet. `wake` is called when a button is pressed, so the app runs a frame
    /// and collects the [`Action`] ([`Self::take_actions`]).
    pub fn new(config: Config, wake: Box<dyn Fn()>) -> TouchBar {
        TouchBar { inner: imp::Inner::new(config, wake) }
    }

    /// Shows the bar for `window`. True once it is shown; false on other systems, off the main
    /// thread or for a window that is not an AppKit one. Calling it again changes nothing.
    pub fn attach(&mut self, window: &dyn HasWindowHandle) -> bool {
        self.inner.attach(window)
    }

    pub fn is_attached(&self) -> bool {
        self.inner.is_attached()
    }

    /// New labels or colours (the interface language changed): the bar is built again.
    pub fn set_config(&mut self, config: Config) {
        self.inner.set_config(config);
    }

    /// Shows `state`. If a transition is in progress, returns when to update again to finish it.
    pub fn update(&mut self, state: &State, animate: bool) -> Option<Duration> {
        self.inner.update(state, animate)
    }

    /// The buttons pressed since the last call, oldest first.
    pub fn take_actions(&mut self) -> Vec<Action> {
        self.inner.take_actions()
    }
}
