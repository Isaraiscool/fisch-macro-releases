// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only
// New code written from docs/REWRITE_SPEC.md.

use std::collections::VecDeque;

use crate::offsets::Offsets;
use crate::process::{Process, is_user_pointer};

pub const UNREADABLE_NAME: &str = "<null>";
const UNKNOWN_CLASS: &str = "<unknown>";

/// Longest C++ string that is stored inside the string object itself.
const INLINE_STRING_MAX: usize = 15;
/// A longer string is taken for a garbage read.
const STRING_MAX: usize = 1000;
/// The furthest the length of a string object may sit from its start for the string to be read in one go.
const STRING_HEAD_MAX: usize = 0x40;
/// One entry of a children list: the child's address, then 8 more bytes.
const CHILD_ENTRY_SIZE: usize = 16;
/// Offset of the end pointer in a children list header. The begin pointer is at 0.
const CHILD_LIST_END: usize = 8;
/// More children than this is taken for a garbage read.
const CHILDREN_MAX: usize = 5000;
/// Most instances a search by name visits before it gives up.
const SEARCH_MAX: usize = 5000;
/// Largest absolute pixel value a GUI rectangle can have.
const RECT_LIMIT: f32 = 100_000.0;
/// A GUI rectangle must be wider and taller than this to count.
const RECT_MIN_SIDE: f32 = 1.0;
const PART_CLASSES: [&str; 4] = ["Part", "MeshPart", "UnionOperation", "WedgePart"];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UDim2 {
    pub x_scale: f32,
    pub x_offset: i32,
    pub y_scale: f32,
    pub y_offset: i32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

fn four_bytes(bytes: &[u8], index: usize) -> [u8; 4] {
    let start = index * 4;
    [bytes[start], bytes[start + 1], bytes[start + 2], bytes[start + 3]]
}

pub fn decode_udim2(bytes: &[u8; 16]) -> UDim2 {
    UDim2 {
        x_scale: f32::from_le_bytes(four_bytes(bytes, 0)),
        x_offset: i32::from_le_bytes(four_bytes(bytes, 1)),
        y_scale: f32::from_le_bytes(four_bytes(bytes, 2)),
        y_offset: i32::from_le_bytes(four_bytes(bytes, 3)),
    }
}

/// The rectangle when it can be a real one on screen. NaN fails every comparison, so it is refused.
pub fn valid_rect(rect: Rect) -> Option<Rect> {
    let in_range = [rect.x, rect.y, rect.w, rect.h].iter().all(|value| value.abs() <= RECT_LIMIT);
    (in_range && rect.w > RECT_MIN_SIDE && rect.h > RECT_MIN_SIDE).then_some(rect)
}

pub fn valid_color(rgb: [f32; 3]) -> Option<[f32; 3]> {
    rgb.iter().all(|channel| (0.0..=1.0).contains(channel)).then_some(rgb)
}

pub(crate) fn valid_viewport(size: (f32, f32)) -> Option<(f32, f32)> {
    let usable = |side: f32| side.is_finite() && side > 0.0;
    (usable(size.0) && usable(size.1)).then_some(size)
}

fn is_2d_gui(class: &str) -> bool {
    ["Label", "Button", "Frame"].iter().any(|ending| class.ends_with(ending))
        || class == "TextBox"
        || class.starts_with("Image")
        || class == "ViewportFrame"
}

/// A read-only view of the Roblox instance tree. An instance is the address of a Roblox object.
pub struct Game {
    pub process: Process,
    pub offsets: Offsets,
}

impl Game {
    fn offset(&self, key: &str) -> Option<usize> {
        self.offsets.get(key).copied()
    }

    /// The address of the field `key` inside the object at `base`.
    fn field(&self, base: usize, key: &str) -> Option<usize> {
        Some(base.wrapping_add(self.offset(key)?))
    }

    /// The pointer stored in field `key`, when it is not null.
    fn pointer(&self, base: usize, key: &str) -> Option<usize> {
        let value = self.process.read_ptr(self.field(base, key)?);
        (value != 0).then_some(value)
    }

    /// The pointer stored in field `key`, when it points into user memory.
    fn user_pointer(&self, base: usize, key: &str) -> Option<usize> {
        self.pointer(base, key).filter(|&value| is_user_pointer(value))
    }

    /// `N` floats side by side, taken in one read.
    fn floats<const N: usize>(&self, address: usize) -> Option<[f32; N]> {
        let mut bytes = [[0u8; 4]; N];
        if !self.process.read_bytes(address, bytes.as_flattened_mut()) {
            return None;
        }
        Some(bytes.map(f32::from_le_bytes))
    }

    fn flag(&self, instance: usize, key: &str) -> Option<bool> {
        self.process.read_u8(self.field(instance, key)?).map(|byte| byte != 0)
    }

    /// The C++ string at `address`. Empty when it cannot be read or its length makes no sense.
    pub fn read_string(&self, address: usize) -> String {
        self.try_read_string(address).unwrap_or_default()
    }

    /// The length and the first bytes of the string object come in one read; a short string is in them already,
    /// a longer one costs one more read for its bytes.
    fn try_read_string(&self, address: usize) -> Option<String> {
        let length_at = self.offset("StringLength")?;
        let mut buffer = [0u8; STRING_HEAD_MAX + 4];
        let fits = (size_of::<usize>()..=STRING_HEAD_MAX).contains(&length_at);
        let head = (fits && self.process.read_bytes(address, &mut buffer[..length_at + 4])).then_some(&buffer[..length_at + 4]);
        let length = match head {
            Some(head) => i32::from_le_bytes(head[length_at..].try_into().ok()?),
            None => self.process.read_i32(address.wrapping_add(length_at))?,
        };
        let length = usize::try_from(length).ok()?;
        if !(1..=STRING_MAX).contains(&length) {
            return None;
        }
        if length <= INLINE_STRING_MAX
            && length <= length_at
            && let Some(head) = head
        {
            return Some(String::from_utf8_lossy(&head[..length]).into_owned());
        }
        let bytes_at = match head {
            _ if length <= INLINE_STRING_MAX => address,
            Some(head) => usize::from_le_bytes(head[..size_of::<usize>()].try_into().ok()?),
            None => self.process.read_ptr(address),
        };
        let mut bytes = vec![0u8; length];
        self.process.read_bytes(bytes_at, &mut bytes).then(|| String::from_utf8_lossy(&bytes).into_owned())
    }

    /// A string property that is stored in the object, or on some builds behind a pointer there.
    fn string_property(&self, instance: usize, key: &str) -> String {
        let Some(address) = self.field(instance, key) else {
            return String::new();
        };
        let inline = self.read_string(address);
        if !inline.is_empty() {
            return inline;
        }
        let behind = self.process.read_ptr(address);
        if is_user_pointer(behind) { self.read_string(behind) } else { String::new() }
    }

    pub fn name(&self, instance: usize) -> String {
        let held = self.held_name(instance).unwrap_or_default();
        if !held.is_empty() {
            return held;
        }
        self.pointer(instance, "Name").map_or_else(|| UNREADABLE_NAME.to_string(), |name| self.read_string(name))
    }

    /// The name on builds that keep it in a holder object.
    fn held_name(&self, instance: usize) -> Option<String> {
        let holder = self.pointer(instance, "NameContainer")?;
        Some(self.read_string(self.field(holder, "Name")?))
    }

    #[cfg(feature = "dev-tools")]
    /// The address of the instance's class descriptor, which every instance of one class shares.
    pub fn class_descriptor(&self, instance: usize) -> Option<usize> {
        self.pointer(instance, "ClassDescriptor")
    }

    #[cfg(feature = "dev-tools")]
    /// The name of the class whose descriptor is at `descriptor`.
    pub fn class_name_of(&self, descriptor: usize) -> String {
        self.pointer(descriptor, "ClassDescriptorToClassName").map_or_else(|| UNKNOWN_CLASS.to_string(), |name| self.read_string(name))
    }

    pub fn class(&self, instance: usize) -> String {
        self.pointer(instance, "ClassDescriptor")
            .and_then(|descriptor| self.pointer(descriptor, "ClassDescriptorToClassName"))
            .map_or_else(|| UNKNOWN_CLASS.to_string(), |name| self.read_string(name))
    }

    /// The children in memory order. Empty when the list is missing or reads as garbage.
    pub fn children(&self, instance: usize) -> Vec<usize> {
        self.try_children(instance).unwrap_or_default()
    }

    fn try_children(&self, instance: usize) -> Option<Vec<usize>> {
        let list = self.pointer(instance, "Children")?;
        let begin = self.process.read_ptr(list);
        let end = self.process.read_ptr(list.wrapping_add(CHILD_LIST_END));
        if begin == 0 || end <= begin {
            return None;
        }
        let count = (end - begin) / CHILD_ENTRY_SIZE;
        if count > CHILDREN_MAX {
            return None;
        }
        let mut entries = vec![0u8; count * CHILD_ENTRY_SIZE];
        if !self.process.read_bytes(begin, &mut entries) {
            return None;
        }
        Some(entries.as_chunks::<CHILD_ENTRY_SIZE>().0.iter().map(child_address).filter(|&child| is_user_pointer(child)).collect())
    }

    pub fn child_named(&self, instance: usize, name: &str) -> Option<usize> {
        self.children(instance).into_iter().find(|&child| self.name(child) == name)
    }

    pub fn child_of_class(&self, instance: usize, class: &str) -> Option<usize> {
        self.children(instance).into_iter().find(|&child| self.class(child) == class)
    }

    pub fn parent(&self, instance: usize) -> Option<usize> {
        self.user_pointer(instance, "Parent")
    }

    /// True when `cached` still sits under `root` along `names`, the last name being its own.
    pub fn is_path(&self, cached: usize, root: usize, names: &[&str]) -> bool {
        if cached == 0 || root == 0 {
            return false;
        }
        let mut current = cached;
        for name in names.iter().rev() {
            if self.name(current) != *name {
                return false;
            }
            match self.parent(current) {
                Some(parent) => current = parent,
                None => return false,
            }
        }
        current == root
    }

    pub fn data_model(&self) -> Option<usize> {
        self.data_model_by_wrapper().or_else(|| self.data_model_by_render_engine())
    }

    fn data_model_by_wrapper(&self) -> Option<usize> {
        let wrapper = self.user_pointer(self.process.base, "FakeDataModelPointer")?;
        self.user_pointer(wrapper, "FakeDataModelToDataModel")
    }

    fn data_model_by_render_engine(&self) -> Option<usize> {
        let wrapper = self.user_pointer(self.render_engine()?, "VisualEngineToDataModel1")?;
        self.user_pointer(wrapper, "VisualEngineToDataModel2")
    }

    fn render_engine(&self) -> Option<usize> {
        self.user_pointer(self.process.base, "VisualEnginePointer")
    }

    pub fn data_model_id(&self, key: &str) -> Option<i64> {
        self.process.read_i64(self.field(self.data_model()?, key)?)
    }

    pub fn local_player(&self) -> Option<usize> {
        self.local_player_of(self.child_of_class(self.data_model()?, "Players")?)
    }

    pub fn local_player_of(&self, players: usize) -> Option<usize> {
        self.user_pointer(players, "LocalPlayer")
    }

    /// Checks that the offsets read a sane tree.
    pub fn probe(&self) -> Result<(), String> {
        let data_model = self.data_model().ok_or("DataModel not found")?;
        let class = self.class(data_model);
        if class != "DataModel" {
            return Err(format!("DataModel class reads '{class}'"));
        }
        let children = self.children(data_model);
        let has_service = |service: &str| children.iter().any(|&child| self.class(child) == service && self.name(child) == service);
        if !has_service("Workspace") || !has_service("Players") {
            return Err("Workspace/Players not found under DataModel".into());
        }
        self.probe_gui().map(|_| ())
    }

    /// Checks the GUI offsets against the ScreenGuis under PlayerGui. Ok(false) when there are none yet.
    pub fn probe_gui(&self) -> Result<bool, String> {
        let Some(player_gui) = self.local_player().and_then(|player| self.child_of_class(player, "PlayerGui")) else {
            return Ok(false);
        };
        let mut screen_guis = self.children(player_gui).into_iter().filter(|&child| self.class(child) == "ScreenGui").peekable();
        if screen_guis.peek().is_none() {
            return Ok(false);
        }
        if screen_guis.any(|gui| self.enabled(gui).is_some() && self.rect(gui).and_then(valid_rect).is_some()) {
            Ok(true)
        } else {
            Err("the GUI under PlayerGui reads as garbage".into())
        }
    }

    /// Walks a dotted path from the DataModel. Shortcuts: `LocalPlayer`, `Character`.
    pub fn resolve(&self, path: &str) -> Option<usize> {
        let data_model = self.data_model()?;
        path.split('.').filter(|part| !part.is_empty()).try_fold(data_model, |current, part| match part {
            "game" | "DataModel" => Some(current),
            "LocalPlayer" => self.local_player(),
            "Character" => self.character(data_model),
            _ => self.child_named(current, part).or_else(|| self.child_of_class(current, part)),
        })
    }

    fn character(&self, data_model: usize) -> Option<usize> {
        let workspace = self.child_of_class(data_model, "Workspace")?;
        self.child_named(workspace, &self.name(self.local_player()?))
    }

    pub fn viewport_size(&self) -> Option<(f32, f32)> {
        let [width, height] = self.floats(self.field(self.render_engine()?, "ViewportDimensions")?)?;
        valid_viewport((width, height))
    }

    /// The camera's 4x4 view-projection matrix, row by row, as the renderer keeps it.
    pub fn view_matrix(&self) -> Option<[f32; 16]> {
        self.floats(self.field(self.render_engine()?, "ViewMatrix")?)
    }

    pub fn udim2(&self, instance: usize, key: &str) -> Option<UDim2> {
        let mut bytes = [0u8; 16];
        self.process.read_bytes(self.field(instance, key)?, &mut bytes).then(|| decode_udim2(&bytes))
    }

    /// The absolute rectangle as stored, not checked for sense. Position and size are taken in one read when
    /// the size sits right after the position, as it does on every build seen so far.
    fn rect(&self, instance: usize) -> Option<Rect> {
        let position = self.field(instance, "AbsolutePosition")?;
        let size = self.field(instance, "AbsoluteSize")?;
        if size == position.wrapping_add(8) {
            let [x, y, w, h] = self.floats(position)?;
            return Some(Rect { x, y, w, h });
        }
        let [x, y] = self.floats(position)?;
        let [w, h] = self.floats(size)?;
        Some(Rect { x, y, w, h })
    }

    /// The on-screen rectangle. An object that reads as not visible has none.
    pub fn abs_rect(&self, instance: usize) -> Option<Rect> {
        if self.visible(instance) == Some(false) {
            return None;
        }
        self.sane_rect(instance)
    }

    /// The rectangle when it makes sense, for a caller that has read `visible` itself already.
    pub fn sane_rect(&self, instance: usize) -> Option<Rect> {
        self.rect(instance).and_then(valid_rect)
    }

    pub fn visible(&self, instance: usize) -> Option<bool> {
        self.flag(instance, "Visible")
    }

    pub fn enabled(&self, screen_gui: usize) -> Option<bool> {
        self.flag(screen_gui, "ScreenGuiEnabled")
    }

    /// A ScrollingFrame's canvas on screen: its top and bottom edges, in GUI pixels. The canvas moves up as the
    /// frame scrolls down, so the frame is at its end once the canvas bottom reaches the frame's bottom. Read live
    /// 2026-12-19 on the inventory's scroll frame: four floats (left, top, right, bottom) at 0xA3C. The offsets feed
    /// may name it ("ScrollingFrameCanvasRect"). None unless the edges make a canvas at least as tall as the frame.
    pub fn scroll_canvas(&self, frame: usize) -> Option<(f32, f32)> {
        let at = self.offset("ScrollingFrameCanvasRect").unwrap_or(0xA3C);
        let [left, top, right, bottom] = self.floats::<4>(frame.wrapping_add(at))?;
        let sane = [left, top, right, bottom].iter().all(|value| value.is_finite() && value.abs() < 10_000_000.0);
        let size = self.abs_rect(frame)?;
        (sane && right > left && bottom - top + 1.0 >= size.h).then_some((top, bottom))
    }

    /// A TextBox's own Text and CursorPosition. A TextBox lays its Text out 8 bytes before a TextLabel's (read
    /// live 2026-12-19: Text 2608 against the TextLabel's 2616, PlaceholderText 0x40 after Text, CursorPosition
    /// 0xF4 after Text). CursorPosition is 1 or more only while the box has the keyboard focus: -1 after it lost
    /// it, 0 on a box never focused. The offsets feed may name both ("TextBoxText", "TextBoxCursorPosition").
    /// None unless the layout checks out: a sane string length, a PlaceholderText, and a cursor inside the text.
    pub fn textbox_state(&self, instance: usize) -> Option<(String, i32)> {
        let text_at = self.offset("TextBoxText").or_else(|| self.offset("Text")?.checked_sub(8))?;
        let cursor_at = self.offset("TextBoxCursorPosition").unwrap_or(text_at + 0xF4);
        let field = instance.wrapping_add(text_at);
        let length = usize::try_from(self.process.read_i32(field.wrapping_add(self.offset("StringLength")?))?).ok()?;
        if length > STRING_MAX {
            return None;
        }
        let text = if length == 0 { String::new() } else { self.try_read_string(field)? };
        if self.read_string(field.wrapping_add(0x40)).is_empty() {
            return None;
        }
        let cursor = self.process.read_i32(instance.wrapping_add(cursor_at))?;
        let chars = i32::try_from(text.chars().count()).ok()?;
        (-1..=chars + 1).contains(&cursor).then_some((text, cursor))
    }

    /// A Sound's IsPlaying flag. None when the offsets do not list it or the byte is neither 0 nor 1 (an offset
    /// that moved).
    pub fn sound_playing(&self, sound: usize) -> Option<bool> {
        match self.process.read_u8(self.field(sound, "SoundIsPlaying")?)? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }

    /// A text object's TextTransparency, 0 to 1. None when the offsets do not list it or it is no such number.
    pub fn text_transparency(&self, instance: usize) -> Option<f32> {
        self.process.read_f32(self.field(instance, "TextTransparency")?).filter(|value| (0.0..=1.0).contains(value))
    }

    pub fn text(&self, instance: usize) -> String {
        self.string_property(instance, "Text")
    }

    pub fn text_color(&self, instance: usize) -> Option<[f32; 3]> {
        self.floats(self.field(instance, "TextColor3")?).and_then(valid_color)
    }

    /// Three colour floats (red, green, blue) at a fixed byte offset inside an instance, for a property the
    /// offsets feed does not list. None unless every channel is a number from 0 to 1.
    pub fn color_at(&self, instance: usize, offset: usize) -> Option<[f32; 3]> {
        self.floats(instance.wrapping_add(offset)).and_then(valid_color)
    }

    pub fn image(&self, instance: usize) -> String {
        self.string_property(instance, "Image")
    }

    /// The text of a StringValue. Empty when it cannot be read.
    pub fn string_value(&self, instance: usize) -> String {
        self.field(instance, "Value").map_or_else(String::new, |address| self.read_string(address))
    }

    /// The state of a BoolValue: one byte that is 0 or 1. Any other byte is taken for a garbage read.
    pub fn bool_value(&self, instance: usize) -> Option<bool> {
        match self.process.read_u8(self.field(instance, "Value")?)? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }

    pub fn part_position(&self, part: usize) -> Option<[f32; 3]> {
        let primitive = self.user_pointer(part, "PartPrimitive")?;
        self.floats(self.field(primitive, "PrimitivePosition")?)
    }

    /// The first Frame called `name` at or below `root`, searched level by level.
    pub fn descendant_frame_named(&self, root: usize, name: &str) -> Option<usize> {
        let mut queue = VecDeque::from([root]);
        let mut visited = 0;
        while let Some(instance) = queue.pop_front() {
            if visited == SEARCH_MAX {
                return None;
            }
            visited += 1;
            if self.class(instance) == "Frame" && self.name(instance) == name {
                return Some(instance);
            }
            queue.extend(self.children(instance));
        }
        None
    }

    /// One line about an instance for the explorer and for dump files.
    pub fn details(&self, instance: usize, class: &str) -> String {
        let mut parts = Vec::new();
        parts.extend(self.text_detail(instance, class));
        parts.extend(self.image_detail(instance, class));
        if is_2d_gui(class) {
            parts.extend(self.visible(instance).map(|visible| format!("visible={visible}")));
            parts.extend(self.rect(instance).map(|r| format!("abs=({:.0},{:.0}) size=({:.0},{:.0})", r.x, r.y, r.w, r.h)));
        }
        parts.extend(self.value_detail(instance, class));
        parts.extend(self.position_detail(instance, class));
        parts.join(" ")
    }

    fn text_detail(&self, instance: usize, class: &str) -> Option<String> {
        let text = class.starts_with("Text").then(|| self.text(instance))?;
        (!text.is_empty()).then(|| format!("text={text:?}"))
    }

    fn image_detail(&self, instance: usize, class: &str) -> Option<String> {
        let image = class.starts_with("Image").then(|| self.image(instance))?;
        (!image.is_empty()).then(|| format!("image={image}"))
    }

    fn value_detail(&self, instance: usize, class: &str) -> Option<String> {
        let address = class.ends_with("Value").then(|| self.field(instance, "Value"))??;
        if class == "StringValue" {
            return Some(format!("value={:?}", self.read_string(address)));
        }
        let float = self.process.read_f32(address).unwrap_or(0.0);
        let integer = self.process.read_i64(address).unwrap_or(0);
        Some(format!("value=f32={float} i64={integer}"))
    }

    fn position_detail(&self, instance: usize, class: &str) -> Option<String> {
        let [x, y, z] = PART_CLASSES.contains(&class).then(|| self.part_position(instance))??;
        Some(format!("pos=({x:.1},{y:.1},{z:.1})"))
    }
}

/// The child's address at the start of one children list entry.
fn child_address(entry: &[u8; CHILD_ENTRY_SIZE]) -> usize {
    let mut address = [0u8; 8];
    address.copy_from_slice(&entry[..8]);
    usize::from_le_bytes(address)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NORMAL: Rect = Rect { x: 100.0, y: 50.0, w: 400.0, h: 30.0 };

    #[test]
    fn valid_color_wants_every_channel_between_zero_and_one() {
        assert_eq!(valid_color([0.0, 0.5, 1.0]), Some([0.0, 0.5, 1.0]));
        assert_eq!(valid_color([0.2, 1.5, 0.2]), None);
        assert_eq!(valid_color([f32::NAN, 0.0, 0.0]), None);
    }

    #[test]
    fn decode_udim2_reads_scale_then_offset_for_each_axis() {
        let mut bytes = [0u8; 16];
        bytes[0..4].copy_from_slice(&0.5f32.to_le_bytes());
        bytes[4..8].copy_from_slice(&(-12i32).to_le_bytes());
        bytes[8..12].copy_from_slice(&1.0f32.to_le_bytes());
        bytes[12..16].copy_from_slice(&30i32.to_le_bytes());
        assert_eq!(decode_udim2(&bytes), UDim2 { x_scale: 0.5, x_offset: -12, y_scale: 1.0, y_offset: 30 });
    }

    #[test]
    fn valid_rect_keeps_a_normal_rectangle() {
        assert_eq!(valid_rect(NORMAL), Some(NORMAL));
    }

    #[test]
    fn valid_rect_refuses_nonsense() {
        assert_eq!(valid_rect(Rect { x: f32::NAN, ..NORMAL }), None);
        assert_eq!(valid_rect(Rect { x: 100_001.0, ..NORMAL }), None);
        assert_eq!(valid_rect(Rect { y: -100_001.0, ..NORMAL }), None);
        assert_eq!(valid_rect(Rect { w: 1.0, ..NORMAL }), None);
        assert_eq!(valid_rect(Rect { h: 0.5, ..NORMAL }), None);
        assert_eq!(valid_rect(Rect { w: f32::NAN, ..NORMAL }), None);
        assert_eq!(valid_rect(Rect { h: f32::INFINITY, ..NORMAL }), None);
    }

    #[test]
    fn valid_viewport_wants_two_finite_positive_sides() {
        assert_eq!(valid_viewport((2560.0, 1440.0)), Some((2560.0, 1440.0)));
        assert_eq!(valid_viewport((0.0, 1440.0)), None);
        assert_eq!(valid_viewport((f32::NAN, 1440.0)), None);
        assert_eq!(valid_viewport((f32::INFINITY, 1440.0)), None);
    }

    #[test]
    fn two_d_gui_classes_are_recognised() {
        for class in ["TextLabel", "ImageButton", "Frame", "ScrollingFrame", "TextBox", "ImageLabel", "ViewportFrame"] {
            assert!(is_2d_gui(class), "{class}");
        }
        for class in ["ScreenGui", "Part", "StringValue", "UIListLayout"] {
            assert!(!is_2d_gui(class), "{class}");
        }
    }

    #[test]
    fn child_address_is_the_first_eight_bytes_of_an_entry() {
        let mut entry = [0xAAu8; CHILD_ENTRY_SIZE];
        entry[..8].copy_from_slice(&0x1_2345_6789usize.to_le_bytes());
        assert_eq!(child_address(&entry), 0x1_2345_6789);
    }
}
