// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! The inventory's search box (G, then `Topbar.Search.TextBox`). The inventory draws only about 54 of its
//! thousands of stacks, so an item is found by typing its name into the box and reading the tiles that are left.
//!
//! Hard rule: nothing is typed, and no Ctrl+A or Backspace is sent, unless memory shows the box has the keyboard focus at
//! that moment. The box's own text is read back after typing, so a name that went elsewhere is caught.
//!
//! The machines here only say what to do next; the run that owns them makes the clicks and keys, so each run
//! keeps its own click timing and checks.

use std::time::{Duration, Instant};

use crate::input::Key;
use crate::instance::Rect;

/// How long a click on the box may take to give it the focus before it is clicked again.
const FOCUS_WAIT: Duration = Duration::from_millis(700);
/// How often the box is clicked before the run gives up on it.
const FOCUS_TRIES: u32 = 3;
/// The gap between two clearing keys (Ctrl+A, then Backspaces), so each one shows in the box's text before the next.
const KEY_GAP: Duration = Duration::from_millis(100);
/// How long the box and the grid may take to show the typed name (typing takes 100 ms a letter).
pub const RESULT_WAIT: Duration = Duration::from_millis(4000);
/// After the box shows the name, the grid is given this long to drop the tiles that do not match.
const SETTLE: Duration = Duration::from_millis(400);
/// The most Backspaces one clear sends, should Ctrl+A not select the text: more than any name the macro types.
const MAX_CLEAR: usize = 40;

/// What the game shows of the search box and the tiles.
pub trait SearchGame {
    /// The search box, in GUI pixels, only while it shows in full inside the game's viewport.
    fn search_box(&mut self) -> Option<Rect>;
    /// The text in the search box. None when it cannot be read.
    fn search_text(&mut self) -> Option<String>;
    /// Whether the search box has the keyboard focus. None when that cannot be read, which counts as no.
    fn search_focused(&mut self) -> Option<bool>;
    /// The box's raw CursorPosition: -1 after it lost the focus, 0 on a box never focused and on a focused empty
    /// box, 1 or more on a focused box with text. None when it cannot be read.
    fn search_cursor(&mut self) -> Option<i32> {
        None
    }
    /// The names on the inventory tiles that show in the window.
    fn shown_items(&mut self) -> Vec<String>;
    /// The inventory's X button. It closes the window even while the box has the focus, where G would be typed.
    fn close_button(&mut self) -> Option<Rect>;
    /// A plain label beside the box (no button) whose click takes the focus off the box. None when there is none.
    fn blur_spot(&mut self) -> Option<Rect> {
        None
    }
}

/// The next thing a search wants done.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Nothing this tick.
    Wait,
    /// Click this rectangle (the search box) at `point`, in GUI pixels.
    Click(Rect, (f32, f32)),
    Key(Key),
    /// Press Ctrl+A in the box, which has the focus: selects its text so one Backspace empties it.
    SelectAll,
    Type(String),
    /// The box shows `query` and the grid has settled: these tiles show.
    Found(Vec<String>),
    /// The box is empty again and still has the focus: close the inventory with its X, not G.
    Cleared,
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Stage {
    Click { tries: u32 },
    Focus { clicked_at: Instant, tries: u32 },
    /// The label beside the box was clicked so the box reads -1; the box is clicked again after `until`.
    Blur { until: Instant, tries: u32 },
    /// `selected`: Ctrl+A was sent; Backspaces follow until the box is empty.
    Clear { sent: usize, next_at: Instant, selected: bool },
    Type,
    Typed { since: Instant, shown_since: Option<Instant> },
    Done,
}

/// Types `query` into the box, or (with an empty query) empties it.
#[derive(Debug, Clone)]
pub struct Search {
    query: String,
    stage: Stage,
    /// The box read -1 (unfocused) just before the machine clicked it, so a 0 after the click means it has the
    /// focus and is empty (clicking clears it), not that it was never focused.
    zero_is_focus: bool,
    /// The label beside the box was clicked once already.
    blurred: bool,
}

/// The name as it can be typed: lower case, and only up to the first character that cannot be typed, such as
/// the apostrophe in "Poseidon's Wrath Totem".
pub fn search_words(name: &str) -> String {
    let lower = name.trim().to_lowercase();
    let typed: String = lower.chars().take_while(|&c| crate::input::letter_scan_code(c).is_some()).collect();
    typed.trim().to_string()
}

impl Search {
    /// Whether the box has the focus: a cursor of 1 or more, or 0 once the machine's own click turned a -1 into
    /// it. Without a cursor reading the game's own answer is used.
    fn focused(&self, game: &mut dyn SearchGame) -> bool {
        match game.search_cursor() {
            Some(cursor) if cursor >= 1 => true,
            Some(0) => self.zero_is_focus,
            Some(_) => false,
            None => game.search_focused() == Some(true),
        }
    }

    /// A search for `name`, typed as `search_words` makes it.
    pub fn new(name: &str) -> Self {
        Self { query: search_words(name), stage: Stage::Click { tries: 0 }, zero_is_focus: false, blurred: false }
    }

    /// Empties the box, for when the run is done with it.
    pub fn clear() -> Self {
        Self { query: String::new(), stage: Stage::Click { tries: 0 }, zero_is_focus: false, blurred: false }
    }

    pub fn step(&mut self, now: Instant, game: &mut dyn SearchGame) -> Action {
        match self.stage {
            Stage::Done => Action::Wait,
            Stage::Click { tries } => {
                if tries >= FOCUS_TRIES {
                    return self.fail("the search box did not take the focus");
                }
                let Some(rect) = game.search_box() else {
                    return self.fail("the search box is not on screen");
                };
                self.zero_is_focus = game.search_cursor() == Some(-1);
                self.stage = Stage::Focus { clicked_at: now, tries: tries + 1 };
                // The middle: other buttons lie at both ends. Old text is selected whole before it is
                // deleted, so where the caret lands does not matter.
                Action::Click(rect, (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0))
            }
            Stage::Focus { clicked_at, tries } => {
                // A clear is done once the box is empty: the click that focuses a box empties it.
                let emptied = self.query.is_empty() && game.search_text().is_some_and(|text| text.is_empty());
                if emptied || self.focused(game) {
                    self.stage = Stage::Clear { sent: 0, next_at: now, selected: false };
                    return Action::Wait;
                }
                if now.saturating_duration_since(clicked_at) >= FOCUS_WAIT {
                    // A box that read 0 before and after the click may have the focus or may never have had it
                    // (its first use after Roblox started): one click on the plain label beside it takes any
                    // focus off, so the next click on the box turns a -1 into a 0 that can be trusted.
                    if !self.blurred
                        && !self.zero_is_focus
                        && game.search_cursor() == Some(0)
                        && let Some(spot) = game.blur_spot()
                    {
                        self.blurred = true;
                        self.stage = Stage::Blur { until: now + FOCUS_WAIT, tries };
                        return Action::Click(spot, (spot.x + spot.w / 2.0, spot.y + spot.h / 2.0));
                    }
                    self.stage = Stage::Click { tries };
                }
                Action::Wait
            }
            Stage::Blur { until, tries } => {
                if now >= until {
                    self.stage = Stage::Click { tries };
                }
                Action::Wait
            }
            Stage::Clear { sent, next_at, selected } => {
                let Some(text) = game.search_text() else {
                    return self.fail("the search box's text cannot be read");
                };
                // An empty box is what this step wants, whatever its cursor reads: the game empties a box when a
                // click gives it the focus, and its cursor then reads 0 like a box that never had it.
                if !text.is_empty() && !self.focused(game) {
                    return self.fail("the search box lost the focus");
                }
                if text.is_empty() {
                    if self.query.is_empty() {
                        self.stage = Stage::Done;
                        return Action::Cleared;
                    }
                    self.stage = Stage::Type;
                    return Action::Wait;
                }
                if now < next_at {
                    return Action::Wait;
                }
                if sent >= MAX_CLEAR {
                    return self.fail("the search box would not empty");
                }
                if !selected {
                    self.stage = Stage::Clear { sent, next_at: now + KEY_GAP, selected: true };
                    return Action::SelectAll;
                }
                self.stage = Stage::Clear { sent: sent + 1, next_at: now + KEY_GAP, selected };
                Action::Key(Key::Backspace)
            }
            Stage::Type => {
                if !self.focused(game) {
                    return self.fail("the search box lost the focus");
                }
                self.stage = Stage::Typed { since: now, shown_since: None };
                Action::Type(self.query.clone())
            }
            Stage::Typed { since, shown_since } => {
                let text = game.search_text().unwrap_or_default();
                let waited = now.saturating_duration_since(since);
                if text != self.query {
                    if waited >= RESULT_WAIT {
                        return self.fail("the search box did not take the name");
                    }
                    return Action::Wait;
                }
                let shown_since = shown_since.unwrap_or(now);
                self.stage = Stage::Typed { since, shown_since: Some(shown_since) };
                let shown = game.shown_items();
                // The grid follows the box: every tile left has the name in it, or none is left.
                let filtered = shown.iter().all(|item| item.to_lowercase().contains(&self.query));
                let settled = now.saturating_duration_since(shown_since) >= SETTLE;
                if (filtered && settled) || waited >= RESULT_WAIT {
                    self.stage = Stage::Done;
                    return Action::Found(shown);
                }
                Action::Wait
            }
        }
    }

    fn fail(&mut self, reason: &str) -> Action {
        self.stage = Stage::Done;
        Action::Failed(reason.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A search box and a bag of items: the grid shows the items that match the box's text.
    #[derive(Default)]
    struct FakeBox {
        pub text: String,
        pub focused: bool,
        /// A click on the box does not give it the focus.
        pub dead: bool,
        /// The focus cannot be read.
        pub blind: bool,
        pub hidden: bool,
        pub bag: Vec<String>,
        pub typed: Vec<String>,
        pub keys: Vec<Key>,
        pub clicks: u32,
        /// Reads the cursor like the game: -1 after losing the focus, 0 never focused or focused and empty.
        pub game_cursor: bool,
        pub ever_focused: bool,
        /// The plain label beside the box shows; a click on it takes the focus off the box.
        pub label: bool,
        pub label_clicks: u32,
        /// Ctrl+A selected the text, so the next Backspace empties the box.
        pub selected: bool,
        /// Ctrl+A does nothing in this box.
        pub no_select: bool,
    }

    impl FakeBox {
        pub fn with(bag: &[&str]) -> Self {
            Self { bag: bag.iter().map(|s| s.to_string()).collect(), ..Self::default() }
        }

        pub fn click(&mut self) {
            self.clicks += 1;
            self.focused = !self.dead;
            if self.focused && self.game_cursor {
                // The game's boxes clear their text when they take the focus.
                self.text.clear();
                self.ever_focused = true;
            }
        }

        pub fn blur(&mut self) {
            self.label_clicks += 1;
            self.focused = false;
        }

        pub fn key(&mut self, key: Key) {
            self.keys.push(key);
            if key == Key::Backspace && self.focused {
                if std::mem::take(&mut self.selected) {
                    self.text.clear();
                } else {
                    self.text.pop();
                }
            }
        }

        pub fn select_all(&mut self) {
            self.keys.push(Key::A);
            self.selected = self.focused && !self.no_select;
        }

        pub fn type_text(&mut self, text: &str) {
            self.typed.push(text.to_string());
            if self.focused {
                self.text.push_str(text);
            }
        }

        pub fn shown(&self) -> Vec<String> {
            let needle = self.text.to_lowercase();
            self.bag.iter().filter(|item| item.to_lowercase().contains(&needle)).take(54).cloned().collect()
        }
    }

    impl SearchGame for FakeBox {
        fn search_box(&mut self) -> Option<Rect> {
            (!self.hidden).then_some(Rect { x: 500.0, y: 100.0, w: 200.0, h: 20.0 })
        }
        fn search_text(&mut self) -> Option<String> {
            Some(self.text.clone())
        }
        fn search_focused(&mut self) -> Option<bool> {
            (!self.blind).then_some(self.focused)
        }
        fn shown_items(&mut self) -> Vec<String> {
            self.shown()
        }
        fn close_button(&mut self) -> Option<Rect> {
            None
        }
        fn blur_spot(&mut self) -> Option<Rect> {
            self.label.then_some(LABEL)
        }
        fn search_cursor(&mut self) -> Option<i32> {
            if !self.game_cursor {
                return None;
            }
            Some(if self.focused { self.text.chars().count() as i32 } else if self.ever_focused { -1 } else { 0 })
        }
    }

    const LABEL: Rect = Rect { x: 200.0, y: 100.0, w: 250.0, h: 20.0 };

    fn drive(search: &mut Search, game: &mut FakeBox) -> Action {
        let mut now = Instant::now();
        for _ in 0..2000 {
            match search.step(now, game) {
                Action::Wait => {}
                Action::Click(rect, _) if rect == LABEL => game.blur(),
                Action::Click(..) => game.click(),
                Action::Key(key) => game.key(key),
                Action::SelectAll => game.select_all(),
                Action::Type(text) => game.type_text(&text),
                done => return done,
            }
            now += Duration::from_millis(10);
        }
        panic!("the search never ended");
    }

    #[test]
    fn the_name_is_typed_only_after_the_box_has_the_focus_and_old_text_is_cleared_first() {
        let mut game = FakeBox::with(&["Enchant Relic", "Aurora Totem", "Shiny Enchant Relic"]);
        game.text = "tot".into();
        let found = drive(&mut Search::new("Enchant Relic"), &mut game);
        assert_eq!(found, Action::Found(vec!["Enchant Relic".into(), "Shiny Enchant Relic".into()]));
        assert_eq!(game.typed, ["enchant relic"]);
        assert_eq!(game.keys, [Key::A, Key::Backspace], "Ctrl+A, then one Backspace clears the old text");
    }

    #[test]
    fn the_box_is_clicked_in_its_middle() {
        // The Equipment Bag's box as read live 2026-12-22: a click near its right end went wrong.
        let mut game = FakeBox::with(&[]);
        let click = Search::new("Noiseform").step(Instant::now(), &mut game);
        assert!(matches!(click, Action::Click(rect, (x, y)) if x == rect.x + rect.w / 2.0 && y == rect.y + rect.h / 2.0));
    }

    #[test]
    fn backspaces_finish_a_clear_when_ctrl_a_selects_nothing() {
        let mut game = FakeBox::with(&["Enchant Relic", "Aurora Totem"]);
        game.text = "tot".into();
        game.no_select = true;
        let found = drive(&mut Search::new("Enchant Relic"), &mut game);
        assert_eq!(found, Action::Found(vec!["Enchant Relic".into()]));
        assert_eq!(game.keys, [Key::A, Key::Backspace, Key::Backspace, Key::Backspace]);
    }

    #[test]
    fn nothing_is_typed_or_cleared_when_the_box_never_takes_the_focus() {
        let mut game = FakeBox::with(&["Enchant Relic"]);
        game.dead = true;
        game.text = "x".into();
        let failed = drive(&mut Search::new("Enchant Relic"), &mut game);
        assert_eq!(failed, Action::Failed("the search box did not take the focus".into()));
        assert!(game.typed.is_empty() && game.keys.is_empty());
        assert_eq!(game.clicks, FOCUS_TRIES);
    }

    #[test]
    fn an_empty_focused_box_reading_zero_is_typed_into_after_the_click() {
        // Read live 2026-12-20: the bag's box reads -1 unfocused; a click clears it and it reads 0 while focused.
        let mut game = FakeBox::with(&["Noiseform", "Castbound"]);
        game.game_cursor = true;
        game.ever_focused = true;
        game.text = "noise".into();
        let found = drive(&mut Search::new("Noiseform"), &mut game);
        assert_eq!(found, Action::Found(vec!["Noiseform".into()]));
        assert_eq!(game.typed, ["noiseform"]);
    }

    #[test]
    fn a_never_focused_box_reading_zero_is_not_taken_for_focused() {
        let mut game = FakeBox::with(&["Noiseform"]);
        game.game_cursor = true;
        game.dead = true;
        let failed = drive(&mut Search::new("Noiseform"), &mut game);
        assert_eq!(failed, Action::Failed("the search box did not take the focus".into()));
        assert!(game.typed.is_empty() && game.keys.is_empty());
    }

    #[test]
    fn a_box_reading_zero_on_its_first_use_is_blurred_once_then_typed_into() {
        // Read live 2026-12-21: after Roblox starts the bag's box reads 0 before and after the click, so the
        // label beside it is clicked once to make it read -1, and the next click turns that into a trusted 0.
        let mut game = FakeBox::with(&["Enchant Relic", "Castbound"]);
        game.game_cursor = true;
        game.label = true;
        let found = drive(&mut Search::new("Enchant Relic"), &mut game);
        assert_eq!(found, Action::Found(vec!["Enchant Relic".into()]));
        assert_eq!(game.typed, ["enchant relic"]);
        assert_eq!((game.clicks, game.label_clicks), (2, 1));
    }

    #[test]
    fn a_dead_box_gets_one_label_click_and_nothing_typed() {
        let mut game = FakeBox::with(&["Enchant Relic"]);
        game.game_cursor = true;
        game.label = true;
        game.dead = true;
        let failed = drive(&mut Search::new("Enchant Relic"), &mut game);
        assert_eq!(failed, Action::Failed("the search box did not take the focus".into()));
        assert!(game.typed.is_empty() && game.keys.is_empty());
        assert_eq!(game.label_clicks, 1);
    }

    #[test]
    fn a_box_the_click_empties_counts_as_cleared() {
        // Read live 2026-12-21: after a search the box still had the focus and its text; the click to clear it
        // emptied it and its cursor read 0, which the clear took for a lost focus.
        let mut game = FakeBox::with(&["Enchant Relic"]);
        game.game_cursor = true;
        game.ever_focused = true;
        game.focused = true;
        game.text = "enchant relic".into();
        assert_eq!(drive(&mut Search::clear(), &mut game), Action::Cleared);
        assert!(game.text.is_empty() && game.typed.is_empty());
    }

    #[test]
    fn nothing_is_typed_when_the_focus_cannot_be_read() {
        let mut game = FakeBox::with(&["Enchant Relic"]);
        game.blind = true;
        assert!(matches!(drive(&mut Search::new("Enchant Relic"), &mut game), Action::Failed(_)));
        assert!(game.typed.is_empty() && game.keys.is_empty());
    }

    #[test]
    fn a_hidden_box_is_never_clicked() {
        let mut game = FakeBox::with(&["Enchant Relic"]);
        game.hidden = true;
        assert_eq!(drive(&mut Search::new("Enchant Relic"), &mut game), Action::Failed("the search box is not on screen".into()));
        assert_eq!(game.clicks, 0);
    }

    #[test]
    fn a_name_that_is_in_no_tile_is_found_empty() {
        let mut game = FakeBox::with(&["Aurora Totem"]);
        assert_eq!(drive(&mut Search::new("Enchant Relic"), &mut game), Action::Found(Vec::new()));
    }

    #[test]
    fn clear_empties_the_box_and_types_nothing() {
        let mut game = FakeBox::with(&["Enchant Relic"]);
        game.text = "enchant relic".into();
        assert_eq!(drive(&mut Search::clear(), &mut game), Action::Cleared);
        assert_eq!(game.text, "");
        assert!(game.typed.is_empty());
    }

    #[test]
    fn names_are_typed_up_to_the_first_character_that_cannot_be_typed() {
        assert_eq!(search_words("Poseidon's Wrath Totem"), "poseidon");
        assert_eq!(search_words(" Enchant Relic "), "enchant relic");
    }
}
