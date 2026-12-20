//! Host-side key actions for the Ironclaw buttons the switcher used to suppress.
//!
//! The mouse's Interface 2 reports which of the 10 buttons are pressed. A button whose action is
//! [`ButtonAction::KeyHold`] is suppressed on the mouse by the key mask; this module turns the
//! press/release diff into a held key through MonoHub's existing injector (Windows `SendInput`,
//! the same scan-code path software macros use). Every held key is released on profile switch,
//! key-mask change, disconnect and quit.
//!
//! Linux is read-only for the Ironclaw: [`SystemKeySender`] reports an error there instead of
//! injecting a key. The state machine itself is platform-neutral and covered by tests with a fake
//! sender.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::ironclaw::bragi::{ButtonDiff, MouseButton};

/// Hardware keyboard scan code + extended flag for Windows SendInput (`KEYEVENTF_SCANCODE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ScanCode {
    pub code: u16,
    pub extended: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ButtonAction {
    Default,
    Disabled,
    KeyHold { key_name: String, scan_code: ScanCode },
}

impl ButtonAction {
    pub fn parse(spec: &str) -> std::result::Result<Self, String> {
        let trimmed = spec.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("default") {
            return Ok(ButtonAction::Default);
        }
        if trimmed.eq_ignore_ascii_case("disabled") || trimmed.eq_ignore_ascii_case("none") {
            return Ok(ButtonAction::Disabled);
        }
        if let Some((canonical, scan_code)) = lookup_key_scancode(trimmed) {
            return Ok(ButtonAction::KeyHold { key_name: canonical.to_string(), scan_code });
        }
        Err(format!("unsupported key action '{spec}'"))
    }

    pub fn is_suppressed(&self) -> bool {
        !matches!(self, ButtonAction::Default)
    }
}

/// Resolves human-readable key names into IBM Set 1 hardware scan codes (the same names and codes
/// as the switcher's `lookup_key_scancode`).
pub fn lookup_key_scancode(name: &str) -> Option<(&'static str, ScanCode)> {
    let sc = |code: u16, extended: bool| ScanCode { code, extended };
    match name.trim().to_ascii_lowercase().as_str() {
        "leftctrl" | "lctrl" | "left_ctrl" | "ctrl" => Some(("LeftCtrl", sc(0x1D, false))),
        "rightctrl" | "rctrl" | "right_ctrl" => Some(("RightCtrl", sc(0x1D, true))),
        "leftshift" | "lshift" | "left_shift" | "shift" => Some(("LeftShift", sc(0x2A, false))),
        "rightshift" | "rshift" | "right_shift" => Some(("RightShift", sc(0x36, false))),
        "leftalt" | "lalt" | "left_alt" | "alt" => Some(("LeftAlt", sc(0x38, false))),
        "rightalt" | "ralt" | "right_alt" => Some(("RightAlt", sc(0x38, true))),
        "escape" | "esc" => Some(("Escape", sc(0x01, false))),
        "tab" => Some(("Tab", sc(0x0F, false))),
        "space" => Some(("Space", sc(0x39, false))),
        "enter" | "return" => Some(("Enter", sc(0x1C, false))),
        "backspace" => Some(("Backspace", sc(0x0E, false))),
        "insert" | "ins" => Some(("Insert", sc(0x52, true))),
        "delete" | "del" => Some(("Delete", sc(0x53, true))),
        "home" => Some(("Home", sc(0x47, true))),
        "end" => Some(("End", sc(0x4F, true))),
        "pageup" | "pgup" => Some(("PageUp", sc(0x49, true))),
        "pagedown" | "pgdn" => Some(("PageDown", sc(0x51, true))),
        "up" => Some(("Up", sc(0x48, true))),
        "down" => Some(("Down", sc(0x50, true))),
        "left" => Some(("Left", sc(0x4B, true))),
        "right" => Some(("Right", sc(0x4D, true))),
        "1" => Some(("1", sc(0x02, false))),
        "2" => Some(("2", sc(0x03, false))),
        "3" => Some(("3", sc(0x04, false))),
        "4" => Some(("4", sc(0x05, false))),
        "5" => Some(("5", sc(0x06, false))),
        "6" => Some(("6", sc(0x07, false))),
        "7" => Some(("7", sc(0x08, false))),
        "8" => Some(("8", sc(0x09, false))),
        "9" => Some(("9", sc(0x0A, false))),
        "0" => Some(("0", sc(0x0B, false))),
        "q" => Some(("Q", sc(0x10, false))),
        "w" => Some(("W", sc(0x11, false))),
        "e" => Some(("E", sc(0x12, false))),
        "r" => Some(("R", sc(0x13, false))),
        "t" => Some(("T", sc(0x14, false))),
        "y" => Some(("Y", sc(0x15, false))),
        "u" => Some(("U", sc(0x16, false))),
        "i" => Some(("I", sc(0x17, false))),
        "o" => Some(("O", sc(0x18, false))),
        "p" => Some(("P", sc(0x19, false))),
        "a" => Some(("A", sc(0x1E, false))),
        "s" => Some(("S", sc(0x1F, false))),
        "d" => Some(("D", sc(0x20, false))),
        "f" => Some(("F", sc(0x21, false))),
        "g" => Some(("G", sc(0x22, false))),
        "h" => Some(("H", sc(0x23, false))),
        "j" => Some(("J", sc(0x24, false))),
        "k" => Some(("K", sc(0x25, false))),
        "l" => Some(("L", sc(0x26, false))),
        "z" => Some(("Z", sc(0x2C, false))),
        "x" => Some(("X", sc(0x2D, false))),
        "c" => Some(("C", sc(0x2E, false))),
        "v" => Some(("V", sc(0x2F, false))),
        "b" => Some(("B", sc(0x30, false))),
        "n" => Some(("N", sc(0x31, false))),
        "m" => Some(("M", sc(0x32, false))),
        "f1" => Some(("F1", sc(0x3B, false))),
        "f2" => Some(("F2", sc(0x3C, false))),
        "f3" => Some(("F3", sc(0x3D, false))),
        "f4" => Some(("F4", sc(0x3E, false))),
        "f5" => Some(("F5", sc(0x3F, false))),
        "f6" => Some(("F6", sc(0x40, false))),
        "f7" => Some(("F7", sc(0x41, false))),
        "f8" => Some(("F8", sc(0x42, false))),
        "f9" => Some(("F9", sc(0x43, false))),
        "f10" => Some(("F10", sc(0x44, false))),
        "f11" => Some(("F11", sc(0x57, false))),
        "f12" => Some(("F12", sc(0x58, false))),
        _ => None,
    }
}

/// Turns a scan code into a key down/up event. Tests use a fake; Windows uses `SendInput`.
pub trait KeySender: Send {
    fn press(&mut self, key: ScanCode, down: bool) -> Result<()>;
}

#[derive(Debug, Default)]
pub struct SystemKeySender;

impl KeySender for SystemKeySender {
    fn press(&mut self, key: ScanCode, down: bool) -> Result<()> {
        crate::softmacro::inject::send_scancode(key.code, key.extended, down)
    }
}

/// The held keys of one keyboard: pressing a key that is already held does nothing; releasing a
/// key that is not held does nothing. [`Self::release_all`] is called before a profile switch.
pub struct HeldKeys {
    sender: Box<dyn KeySender>,
    held: BTreeSet<ScanCode>,
}

impl HeldKeys {
    pub fn new(sender: Box<dyn KeySender>) -> Self {
        Self { sender, held: BTreeSet::new() }
    }

    pub fn press(&mut self, key: ScanCode) -> Result<()> {
        if self.held.insert(key)
            && let Err(error) = self.sender.press(key, true)
        {
            self.held.remove(&key);
            return Err(error);
        }
        Ok(())
    }

    pub fn release(&mut self, key: ScanCode) -> Result<()> {
        if self.held.remove(&key) {
            self.sender.press(key, false)?;
        }
        Ok(())
    }

    pub fn release_all(&mut self) {
        for key in std::mem::take(&mut self.held) {
            if let Err(error) = self.sender.press(key, false) {
                log::warn!("Ironclaw: releasing held key 0x{:02x} failed: {error}", key.code);
            }
        }
    }

    pub fn is_held(&self, key: ScanCode) -> bool {
        self.held.contains(&key)
    }
}

/// Button-to-action map and the keys currently held, shared with the Interface 2 listener thread.
pub struct KeyState {
    keys: HeldKeys,
    actions: BTreeMap<MouseButton, ButtonAction>,
}

impl KeyState {
    pub fn new(sender: Box<dyn KeySender>) -> Self {
        Self { keys: HeldKeys::new(sender), actions: BTreeMap::new() }
    }

    /// Replaces the actions (after a profile or key-mask change) and releases every held key.
    pub fn set_actions(&mut self, actions: BTreeMap<MouseButton, ButtonAction>) {
        self.keys.release_all();
        self.actions = actions;
    }

    /// Applies a press/release diff reported on Interface 2.
    pub fn handle_diff(&mut self, diff: &ButtonDiff) -> Result<()> {
        for &button in &diff.pressed {
            if let Some(ButtonAction::KeyHold { scan_code, .. }) = self.actions.get(&button) {
                self.keys.press(*scan_code)?;
            }
        }
        for &button in &diff.released {
            if let Some(ButtonAction::KeyHold { scan_code, .. }) = self.actions.get(&button) {
                self.keys.release(*scan_code)?;
            }
        }
        Ok(())
    }

    pub fn release_all(&mut self) {
        self.keys.release_all();
    }

    pub fn action_for(&self, button: MouseButton) -> Option<&ButtonAction> {
        self.actions.get(&button)
    }
}

impl Default for KeyState {
    fn default() -> Self {
        Self::new(Box::new(SystemKeySender))
    }
}

/// Called before any fallible work: turns an injector failure into a readable error.
pub fn no_injection_here() -> Error {
    Error::Invalid("key injection for the Ironclaw is implemented on Windows only".into())
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::ironclaw::bragi::ButtonMask;

    #[derive(Clone, Default)]
    struct RecordingSender {
        events: Arc<Mutex<Vec<(ScanCode, bool)>>>,
    }

    impl KeySender for RecordingSender {
        fn press(&mut self, key: ScanCode, down: bool) -> Result<()> {
            self.events.lock().unwrap().push((key, down));
            Ok(())
        }
    }

    #[test]
    fn key_names_resolve_to_the_agreed_scan_codes() {
        assert_eq!(lookup_key_scancode("LeftCtrl"), Some(("LeftCtrl", ScanCode { code: 0x1D, extended: false })));
        assert_eq!(lookup_key_scancode("K"), Some(("K", ScanCode { code: 0x25, extended: false })));
        assert_eq!(lookup_key_scancode("G"), Some(("G", ScanCode { code: 0x22, extended: false })));
        assert_eq!(lookup_key_scancode("F5"), Some(("F5", ScanCode { code: 0x3F, extended: false })));
        assert_eq!(lookup_key_scancode("M"), Some(("M", ScanCode { code: 0x32, extended: false })));
        assert_eq!(lookup_key_scancode("Right"), Some(("Right", ScanCode { code: 0x4D, extended: true })));
        assert_eq!(lookup_key_scancode("Left"), Some(("Left", ScanCode { code: 0x4B, extended: true })));
        assert!(lookup_key_scancode("NoSuchKey").is_none());
    }

    #[test]
    fn button_actions_parse_and_suppress() {
        assert_eq!(
            ButtonAction::parse("LeftCtrl"),
            Ok(ButtonAction::KeyHold {
                key_name: "LeftCtrl".into(),
                scan_code: ScanCode { code: 0x1D, extended: false },
            })
        );
        assert_eq!(ButtonAction::parse("default"), Ok(ButtonAction::Default));
        assert_eq!(ButtonAction::parse("disabled"), Ok(ButtonAction::Disabled));
        assert!(!ButtonAction::Default.is_suppressed());
        assert!(ButtonAction::Disabled.is_suppressed());
        assert!(ButtonAction::parse("Ctrl+Alt+Del").is_err());
    }

    #[test]
    fn a_forward_press_holds_left_ctrl_and_releases_it_on_release() {
        let sender = RecordingSender::default();
        let events = sender.events.clone();
        let mut state = KeyState::new(Box::new(sender));
        let mut actions = BTreeMap::new();
        actions.insert(MouseButton::Forward, ButtonAction::parse("LeftCtrl").unwrap());
        state.set_actions(actions);

        let forward = ButtonMask(MouseButton::Forward.bit());
        state.handle_diff(&ButtonMask::diff(ButtonMask(0), forward)).unwrap();
        state.handle_diff(&ButtonMask::diff(forward, ButtonMask(0))).unwrap();
        assert_eq!(
            *events.lock().unwrap(),
            vec![(ScanCode { code: 0x1D, extended: false }, true), (ScanCode { code: 0x1D, extended: false }, false)]
        );
    }

    #[test]
    fn switching_a_profile_releases_every_key_that_is_still_held() {
        let sender = RecordingSender::default();
        let events = sender.events.clone();
        let mut state = KeyState::new(Box::new(sender));
        let mut actions = BTreeMap::new();
        actions.insert(MouseButton::Forward, ButtonAction::parse("LeftCtrl").unwrap());
        state.set_actions(actions);
        let forward = ButtonMask(MouseButton::Forward.bit());
        state.handle_diff(&ButtonMask::diff(ButtonMask(0), forward)).unwrap();
        state.set_actions(BTreeMap::new());
        let got = events.lock().unwrap().clone();
        assert_eq!(got.len(), 2);
        assert!(got[0].1);
        assert_eq!(got[1], (ScanCode { code: 0x1D, extended: false }, false));
    }
}
