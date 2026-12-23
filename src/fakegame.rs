// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only
// New test code, written for the fake game the tests read. Not from any earlier build.

//! A Roblox instance tree written into plain bytes, for tests. The layout is made up; only `offsets`
//! describes it, and `Game` reads it through the same code that reads the real game.

use std::cell::RefCell;
use std::rc::Rc;

use crate::instance::{Game, Rect};
use crate::offsets::Offsets;
use crate::process::Process;
use crate::session::FISCH_UNIVERSE_ID;

/// Where the fake memory starts. High enough to count as a user pointer.
const START: usize = 0x1000_0000;
const INSTANCE_SIZE: usize = 0xC0;
/// A string object: 16 bytes of text or a pointer to the text, then the length.
const STRING_SIZE: usize = 0x20;
const STRING_LENGTH: usize = 0x10;
const INLINE_MAX: usize = 15;
const CHILD_ENTRY: usize = 16;
pub const PLAYER_NAME: &str = "Tester";

const NAME: usize = 0x08;
const CLASS: usize = 0x10;
const CLASS_NAME: usize = 0x08;
const CHILDREN: usize = 0x18;
const PARENT: usize = 0x20;
const VISIBLE: usize = 0x28;
const ENABLED: usize = 0x29;
const SOUND_PLAYING: usize = 0x2A;
const TEXT_TRANSPARENCY: usize = 0x2C;
const POSITION: usize = 0x30;
const SIZE: usize = 0x38;
const TEXT: usize = 0x40;
const IMAGE: usize = 0x60;
const UDIM_SIZE: usize = 0x80;
const LOCAL_PLAYER: usize = 0x90;
const GAME_ID: usize = 0x98;
/// A StringValue's string object or a BoolValue's byte. It ends where the instance ends.
const VALUE: usize = 0xA0;
const DATA_MODEL_POINTER: usize = 0x10;
const ENGINE_POINTER: usize = 0x18;
const WRAPPER_TO_DATA_MODEL: usize = 0x08;
const VIEWPORT: usize = 0x10;

fn offsets() -> Offsets {
    let table = [
        ("FakeDataModelPointer", DATA_MODEL_POINTER),
        ("FakeDataModelToDataModel", WRAPPER_TO_DATA_MODEL),
        ("VisualEnginePointer", ENGINE_POINTER),
        ("ViewportDimensions", VIEWPORT),
        ("GameId", GAME_ID),
        ("LocalPlayer", LOCAL_PLAYER),
        ("Name", NAME),
        ("ClassDescriptor", CLASS),
        ("ClassDescriptorToClassName", CLASS_NAME),
        ("Children", CHILDREN),
        ("Parent", PARENT),
        ("StringLength", STRING_LENGTH),
        ("Text", TEXT),
        ("Image", IMAGE),
        ("Visible", VISIBLE),
        ("Size", UDIM_SIZE),
        ("ScreenGuiEnabled", ENABLED),
        ("AbsolutePosition", POSITION),
        ("AbsoluteSize", SIZE),
        ("Value", VALUE),
        ("SoundIsPlaying", SOUND_PLAYING),
        ("TextTransparency", TEXT_TRANSPARENCY),
    ];
    table.into_iter().map(|(key, offset)| (key.to_string(), offset)).collect()
}

/// One instance to be written. A new one is visible, enabled and has a sane rectangle.
pub struct Spec {
    class: String,
    name: String,
    parent: Option<usize>,
    pub visible: bool,
    pub enabled: bool,
    pub rect: Rect,
    pub text: String,
    /// The Y scale of `Size`, which is what the power bar is read from.
    pub y_scale: f32,
    /// The text of a StringValue.
    pub value: String,
    /// The state of a BoolValue.
    pub flag: bool,
    /// Floats at raw byte offsets into the instance, for fields the offsets table does not list. The instance
    /// is made big enough to hold them.
    pub raw: Vec<(usize, f32)>,
}

impl Spec {
    fn size(&self) -> usize {
        self.raw.iter().map(|&(offset, _)| offset + 4).fold(INSTANCE_SIZE, usize::max)
    }
}

/// The instances of a fake game, by index. Index 0 is the DataModel.
pub struct Tree {
    specs: Vec<Spec>,
    pub game_id: i64,
    pub viewport: (f32, f32),
    local_player: Option<usize>,
    pub workspace: usize,
    pub player_gui: usize,
}

impl Tree {
    /// A joined Fisch game: Workspace, Players, the local player and an empty PlayerGui. No character.
    pub fn fisch() -> Self {
        let mut tree = Self { specs: Vec::new(), game_id: FISCH_UNIVERSE_ID, viewport: (1000.0, 500.0), local_player: None, workspace: 0, player_gui: 0 };
        let data_model = tree.push(None, "DataModel", "Game");
        tree.workspace = tree.add(data_model, "Workspace", "Workspace");
        let players = tree.add(data_model, "Players", "Players");
        let player = tree.add(players, "Player", PLAYER_NAME);
        tree.local_player = Some(player);
        tree.player_gui = tree.add(player, "PlayerGui", "PlayerGui");
        tree
    }

    fn push(&mut self, parent: Option<usize>, class: &str, name: &str) -> usize {
        let rect = Rect { x: 0.0, y: 0.0, w: 100.0, h: 50.0 };
        self.specs.push(Spec { class: class.into(), name: name.into(), parent, visible: true, enabled: true, rect, text: String::new(), y_scale: 0.0, value: String::new(), flag: false, raw: Vec::new() });
        self.specs.len() - 1
    }

    pub fn add(&mut self, parent: usize, class: &str, name: &str) -> usize {
        self.push(Some(parent), class, name)
    }

    /// Adds a chain of Frames below `parent`, one per name, and returns the last.
    pub fn frames(&mut self, parent: usize, names: &[&str]) -> usize {
        names.iter().fold(parent, |above, name| self.add(above, "Frame", name))
    }

    /// Adds a StringValue holding `value`.
    pub fn add_string_value(&mut self, parent: usize, name: &str, value: &str) -> usize {
        let node = self.add(parent, "StringValue", name);
        self.specs[node].value = value.into();
        node
    }

    /// Adds a BoolValue holding `flag`.
    pub fn add_bool_value(&mut self, parent: usize, name: &str, flag: bool) -> usize {
        let node = self.add(parent, "BoolValue", name);
        self.specs[node].flag = flag;
        node
    }

    /// The player's character with a Humanoid, and nothing in hand.
    pub fn add_character(&mut self) -> usize {
        let character = self.add(self.workspace, "Model", PLAYER_NAME);
        self.add(character, "Humanoid", "Humanoid");
        character
    }

    pub fn spec(&mut self, node: usize) -> &mut Spec {
        &mut self.specs[node]
    }

    pub fn bake(&self) -> (Game, Baked) {
        self.bake_without(&[])
    }

    /// Writes the tree into fake memory. The offsets table lacks `missing_keys`, so those fields are unreadable.
    pub fn bake_without(&self, missing_keys: &[&str]) -> (Game, Baked) {
        let mut memory = Writer { bytes: vec![0; 0x40] };
        let addresses: Vec<usize> = self.specs.iter().map(|spec| memory.alloc(spec.size())).collect();
        for (node, spec) in self.specs.iter().enumerate() {
            let children: Vec<usize> = (0..self.specs.len()).filter(|&other| self.specs[other].parent == Some(node)).map(|other| addresses[other]).collect();
            memory.instance(addresses[node], spec, spec.parent.map(|parent| addresses[parent]), &children);
        }
        if let Some(player) = self.local_player {
            let players = self.specs[player].parent.map_or(0, |parent| addresses[parent]);
            memory.pointer(players + LOCAL_PLAYER, addresses[player]);
        }
        memory.put(addresses[0] + GAME_ID, &self.game_id.to_le_bytes());
        let wrapper = memory.alloc(0x10);
        memory.pointer(wrapper + WRAPPER_TO_DATA_MODEL, addresses[0]);
        memory.pointer(START + DATA_MODEL_POINTER, wrapper);
        let engine = memory.alloc(0x20);
        memory.floats(engine + VIEWPORT, [self.viewport.0, self.viewport.1]);
        memory.pointer(START + ENGINE_POINTER, engine);
        let bytes = Rc::new(RefCell::new(memory.bytes));
        let mut table = offsets();
        table.retain(|key, _| !missing_keys.contains(&key.as_str()));
        let game = Game { process: Process::fake(START, Rc::clone(&bytes)), offsets: table };
        (game, Baked { addresses, bytes })
    }
}

/// A written tree: where each instance is, and the bytes to change it afterwards.
pub struct Baked {
    addresses: Vec<usize>,
    bytes: Rc<RefCell<Vec<u8>>>,
}

impl Baked {
    pub fn address(&self, node: usize) -> usize {
        self.addresses[node]
    }

    pub fn set_visible(&self, node: usize, visible: bool) {
        self.bytes.borrow_mut()[self.addresses[node] + VISIBLE - START] = u8::from(visible);
    }

    /// Turns a ScreenGui on or off.
    pub fn set_enabled(&self, node: usize, enabled: bool) {
        self.bytes.borrow_mut()[self.addresses[node] + ENABLED - START] = u8::from(enabled);
    }

    /// Starts or stops a Sound.
    pub fn set_playing(&self, node: usize, playing: bool) {
        self.bytes.borrow_mut()[self.addresses[node] + SOUND_PLAYING - START] = u8::from(playing);
    }

    /// Changes a text object's TextTransparency.
    pub fn set_text_transparency(&self, node: usize, transparency: f32) {
        self.set_f32(node, TEXT_TRANSPARENCY, transparency);
    }

    /// Changes a float at a raw offset. The offset must be inside the instance, as `Spec::raw` sized it.
    pub fn set_f32(&self, node: usize, offset: usize, value: f32) {
        let at = self.addresses[node] + offset - START;
        self.bytes.borrow_mut()[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }

    /// Moves and sizes an instance on screen.
    pub fn set_rect(&self, node: usize, rect: Rect) {
        let mut bytes = self.bytes.borrow_mut();
        for (offset, value) in [(POSITION, rect.x), (POSITION + 4, rect.y), (SIZE, rect.w), (SIZE + 4, rect.h)] {
            let at = self.addresses[node] + offset - START;
            bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
    }

    pub fn set_y_scale(&self, node: usize, y_scale: f32) {
        let at = self.addresses[node] + UDIM_SIZE + 8 - START;
        self.bytes.borrow_mut()[at..at + 4].copy_from_slice(&y_scale.to_le_bytes());
    }
}

struct Writer {
    bytes: Vec<u8>,
}

impl Writer {
    fn alloc(&mut self, size: usize) -> usize {
        let address = START + self.bytes.len();
        self.bytes.resize(self.bytes.len() + size.next_multiple_of(8), 0);
        address
    }

    fn put(&mut self, address: usize, data: &[u8]) {
        let at = address - START;
        self.bytes[at..at + data.len()].copy_from_slice(data);
    }

    fn pointer(&mut self, address: usize, target: usize) {
        self.put(address, &target.to_le_bytes());
    }

    fn floats(&mut self, address: usize, values: [f32; 2]) {
        self.put(address, &values[0].to_le_bytes());
        self.put(address + 4, &values[1].to_le_bytes());
    }

    /// Writes a string object at `address`: short text inside it, long text behind a pointer.
    fn string_at(&mut self, address: usize, text: &str) {
        if text.len() > INLINE_MAX {
            let data = self.alloc(text.len());
            self.put(data, text.as_bytes());
            self.pointer(address, data);
        } else {
            self.put(address, text.as_bytes());
        }
        self.put(address + STRING_LENGTH, &(text.len() as i32).to_le_bytes());
    }

    fn string(&mut self, text: &str) -> usize {
        let address = self.alloc(STRING_SIZE);
        self.string_at(address, text);
        address
    }

    fn instance(&mut self, address: usize, spec: &Spec, parent: Option<usize>, children: &[usize]) {
        let name = self.string(&spec.name);
        self.pointer(address + NAME, name);
        let class_name = self.string(&spec.class);
        let descriptor = self.alloc(0x10);
        self.pointer(descriptor + CLASS_NAME, class_name);
        self.pointer(address + CLASS, descriptor);
        self.pointer(address + PARENT, parent.unwrap_or(0));
        self.put(address + VISIBLE, &[u8::from(spec.visible), u8::from(spec.enabled)]);
        self.floats(address + POSITION, [spec.rect.x, spec.rect.y]);
        self.floats(address + SIZE, [spec.rect.w, spec.rect.h]);
        self.string_at(address + TEXT, &spec.text);
        self.put(address + UDIM_SIZE + 8, &spec.y_scale.to_le_bytes());
        for &(offset, value) in &spec.raw {
            self.put(address + offset, &value.to_le_bytes());
        }
        if spec.class == "BoolValue" {
            self.put(address + VALUE, &[u8::from(spec.flag)]);
        } else {
            self.string_at(address + VALUE, &spec.value);
        }
        if !children.is_empty() {
            let entries = self.alloc(children.len() * CHILD_ENTRY);
            for (index, child) in children.iter().enumerate() {
                self.pointer(entries + index * CHILD_ENTRY, *child);
            }
            let list = self.alloc(0x10);
            self.pointer(list, entries);
            self.pointer(list + 8, entries + children.len() * CHILD_ENTRY);
            self.pointer(address + CHILDREN, list);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::Session;

    #[test]
    fn a_baked_tree_reads_back_through_the_game() {
        let mut tree = Tree::fisch();
        let gui = tree.add(tree.player_gui, "ScreenGui", "PersonalAquariumGui");
        let label = tree.add(gui, "TextLabel", "Title");
        tree.spec(label).text = "A text longer than fifteen bytes".into();
        tree.spec(label).rect = Rect { x: 5.0, y: 6.0, w: 70.0, h: 8.0 };
        let (game, baked) = tree.bake();
        assert_eq!(game.probe(), Ok(()));
        assert_eq!(game.probe_gui(), Ok(true));
        assert!(Session::is_in_fisch(&game));
        assert_eq!(game.viewport_size(), Some((1000.0, 500.0)));
        let found = game.resolve("LocalPlayer.PlayerGui.PersonalAquariumGui.Title").expect("the label");
        assert_eq!(found, baked.address(label));
        assert_eq!((game.name(found), game.class(found)), ("Title".to_string(), "TextLabel".to_string()));
        assert_eq!(game.text(found), "A text longer than fifteen bytes");
        assert_eq!(game.abs_rect(found), Some(Rect { x: 5.0, y: 6.0, w: 70.0, h: 8.0 }));
        assert_eq!(game.parent(found), Some(baked.address(gui)));
        baked.set_visible(label, false);
        assert_eq!(game.visible(found), Some(false));
        assert_eq!(game.abs_rect(found), None);
    }

    #[test]
    fn a_missing_key_makes_its_field_unreadable() {
        let tree = Tree::fisch();
        let (game, baked) = tree.bake_without(&["Visible"]);
        assert_eq!(game.visible(baked.address(tree.player_gui)), None);
    }
}
