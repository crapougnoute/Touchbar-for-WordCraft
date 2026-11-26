//! WordCraft on the MacBook Pro Touch Bar: Bold, Italic, the highlighter and its colours, the
//! font size, and three suggestions for the word being typed.
//!
//! The bar only shows a [`State`] and reports the buttons pressed as [`Action`]s; the app turns
//! those into its registered commands, so the bar can do nothing the automation interface can't.
//! On other systems (and on a Mac without a Touch Bar) [`TouchBar`] does nothing.

pub use raw_window_handle::HasWindowHandle;

mod model;
pub use model::{Action, Config, Labels, State, Swatch};

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
use mac as imp;

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::{Action, Config, HasWindowHandle, State};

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
        pub(crate) fn update(&mut self, _: &State) {}
        pub(crate) fn take_actions(&mut self) -> Vec<Action> {
            Vec::new()
        }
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

    /// New labels, colours or sizes (the interface language changed): the bar is built again.
    pub fn set_config(&mut self, config: Config) {
        self.inner.set_config(config);
    }

    /// Shows `state`. Only what changed since the last call is sent to AppKit.
    pub fn update(&mut self, state: &State) {
        self.inner.update(state);
    }

    /// The buttons pressed since the last call, oldest first.
    pub fn take_actions(&mut self) -> Vec<Action> {
        self.inner.take_actions()
    }
}
