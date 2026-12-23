// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only
// New code written from docs/REWRITE_SPEC.md.

use crate::error::ReadFault;
use crate::instance::{Game, UNREADABLE_NAME};

pub const FISCH_UNIVERSE_ID: i64 = 5_750_914_919;

/// The instances every tick needs. A remembered address is 0 when there is none,
/// and is used only after the game confirms it is still in its place.
#[derive(Debug, Default)]
pub struct Session {
    players: usize,
    player_gui: usize,
    workspace: usize,
    character: usize,
}

/// Where a remembered instance must still be: a child of `parent` called `name`.
struct Place<'a> {
    game: &'a Game,
    parent: usize,
    name: &'a str,
}

impl Place<'_> {
    /// Keeps `slot` when it is still in this place, otherwise replaces it with what `find` gives.
    fn keep_or(&self, slot: &mut usize, find: impl FnOnce() -> Option<usize>) -> Option<usize> {
        if !self.game.is_path(*slot, self.parent, &[self.name]) {
            *slot = find().unwrap_or(0);
        }
        (*slot != 0).then_some(*slot)
    }
}

impl Session {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_in_fisch(game: &Game) -> bool {
        game.data_model_id("GameId") == Some(FISCH_UNIVERSE_ID)
    }

    fn players(&mut self, game: &Game) -> Option<usize> {
        let data_model = game.data_model()?;
        let place = Place { game, parent: data_model, name: "Players" };
        place.keep_or(&mut self.players, || game.child_of_class(data_model, "Players"))
    }

    /// Read fresh on every call, never remembered.
    pub fn local_player(&mut self, game: &Game) -> Option<usize> {
        let players = self.players(game)?;
        game.local_player_of(players)
    }

    pub fn player_gui(&mut self, game: &Game) -> Option<usize> {
        let player = self.local_player(game)?;
        let place = Place { game, parent: player, name: "PlayerGui" };
        place.keep_or(&mut self.player_gui, || game.child_of_class(player, "PlayerGui"))
    }

    pub fn workspace(&mut self, game: &Game) -> Option<usize> {
        let data_model = game.data_model()?;
        let place = Place { game, parent: data_model, name: "Workspace" };
        place.keep_or(&mut self.workspace, || find_workspace(game, data_model))
    }

    /// The model in the Workspace that carries the local player's name.
    pub fn character(&mut self, game: &Game) -> Option<usize> {
        let player = self.local_player(game)?;
        let name = game.name(player);
        if name.is_empty() || name == UNREADABLE_NAME {
            return None;
        }
        let workspace = self.workspace(game)?;
        let place = Place { game, parent: workspace, name: &name };
        place.keep_or(&mut self.character, || game.child_named(workspace, &name))
    }

    #[cfg(feature = "dev-tools")]
    /// Confirms the game is Fisch and the player's GUI can be reached. Returns the first failure.
    pub fn check(&mut self, game: &Game) -> Result<(), ReadFault> {
        self.checked_player_gui(game).map(|_| ())
    }

    /// `check`, giving the PlayerGui it reached, so a caller need not look it up again.
    pub fn checked_player_gui(&mut self, game: &Game) -> Result<usize, ReadFault> {
        game.data_model().ok_or(ReadFault::Gone("the DataModel"))?;
        if !Self::is_in_fisch(game) {
            return Err(ReadFault::NotInFisch);
        }
        self.local_player(game).ok_or(ReadFault::Gone("LocalPlayer"))?;
        self.player_gui(game).ok_or(ReadFault::Gone("PlayerGui"))
    }
}

fn find_workspace(game: &Game, data_model: usize) -> Option<usize> {
    game.children(data_model).into_iter().find(|&child| game.name(child) == "Workspace" || game.class(child) == "Workspace")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fisch_universe_id_is_the_known_one() {
        assert_eq!(FISCH_UNIVERSE_ID, 5_750_914_919);
    }

    #[test]
    fn a_new_session_remembers_nothing() {
        let session = Session::new();
        assert_eq!((session.players, session.player_gui, session.workspace, session.character), (0, 0, 0, 0));
    }
}
