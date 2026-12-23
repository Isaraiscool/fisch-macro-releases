// fisch-macro
// Copyright (C) 2026 Isara
// SPDX-License-Identifier: GPL-3.0-only

//! Model for the memory explorer: a lazy tree, search and text export. Reads only.

use crate::instance::Game;
use crate::settings;
#[cfg(feature = "dev-tools")]
use std::collections::VecDeque;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

/// Most instances one search or export visits.
const NODE_CAP: usize = 20_000;
#[cfg(feature = "dev-tools")]
/// Most hits one search returns, so the result list stays short.
const RESULT_CAP: usize = 500;
/// Longest label or timestamp part of a dump file name.
const FILE_PART_CAP: usize = 48;
pub const DUMPS_DIR: &str = "dumps";

/// One instance as the explorer shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub addr: usize,
    pub name: String,
    pub class: String,
    pub child_count: usize,
}

fn read_node(game: &Game, addr: usize, child_count: usize) -> Node {
    Node { addr, name: game.name(addr), class: game.class(addr), child_count }
}

#[cfg(feature = "dev-tools")]
/// The instance at `addr`, read once.
pub fn describe(game: &Game, addr: usize) -> Node {
    read_node(game, addr, game.children(addr).len())
}

#[cfg(feature = "dev-tools")]
/// The children of `addr`, each with its own child count. Empty when unreadable.
pub fn load_children(game: &Game, addr: usize) -> Vec<Node> {
    game.children(addr).into_iter().map(|child| describe(game, child)).collect()
}

#[cfg(any(test, feature = "dev-tools"))]
/// A tree row. Its children are read only the first time it is opened, then kept.
#[derive(Debug)]
pub struct Branch {
    pub node: Node,
    pub open: bool,
    children: Option<Vec<Branch>>,
}

#[cfg(any(test, feature = "dev-tools"))]
impl Branch {
    pub fn new(node: Node) -> Self {
        Self { node, open: false, children: None }
    }

    /// The loaded children. Empty until the first open.
    pub fn children_mut(&mut self) -> &mut [Branch] {
        match self.children.as_mut() {
            Some(children) => children.as_mut_slice(),
            None => &mut [],
        }
    }

    /// Opens or closes the row. The first open calls `load` with this row's address.
    pub fn toggle<F: FnMut(usize) -> Vec<Node>>(&mut self, mut load: F) {
        self.open = !self.open;
        if self.open && self.children.is_none() {
            self.children = Some(load(self.node.addr).into_iter().map(Branch::new).collect());
        }
    }
}

#[cfg(any(test, feature = "dev-tools"))]
/// Case-insensitive substring test. An empty query matches every line.
pub fn matches(node_line: &str, query: &str) -> bool {
    node_line.to_lowercase().contains(&query.to_lowercase())
}

#[cfg(feature = "dev-tools")]
fn node_line(node: &Node) -> String {
    format!("{} [{}]", node.name, node.class)
}

#[cfg(feature = "dev-tools")]
/// Breadth-first search below `root`. Each hit comes with its dotted path from `root`.
pub fn search(game: &Game, root: usize, query: &str) -> Vec<(String, Node)> {
    let mut hits = Vec::new();
    let mut queue = VecDeque::from([(game.name(root), root)]);
    let mut visited = 0;
    while let Some((path, addr)) = queue.pop_front() {
        visited += 1;
        if visited > NODE_CAP || hits.len() >= RESULT_CAP {
            break;
        }
        let children = game.children(addr);
        let node = read_node(game, addr, children.len());
        if matches(&node_line(&node), query) {
            hits.push((path.clone(), node));
        }
        for child in children {
            queue.push_back((format!("{path}.{}", game.name(child)), child));
        }
    }
    hits
}

/// One export line: indent, then "Name [Class] 0x<addr>", then the details when there are any.
pub fn format_line(depth: usize, node: &Node, details: &str) -> String {
    let head = format!("{}{} [{}] 0x{:X}", "  ".repeat(depth), node.name, node.class, node.addr);
    if details.is_empty() { head } else { format!("{head}  {details}") }
}

/// Indented text of `root` and everything below it, depth first, capped at `NODE_CAP` lines.
pub fn export_subtree(game: &Game, root: usize) -> String {
    let mut out = String::new();
    let mut stack = vec![(root, 0usize)];
    let mut written = 0;
    while let Some((addr, depth)) = stack.pop() {
        if written == NODE_CAP {
            let _ = writeln!(out, "... stopped at {NODE_CAP} instances");
            break;
        }
        written += 1;
        let children = game.children(addr);
        let node = read_node(game, addr, children.len());
        let details = game.details(addr, &node.class);
        let _ = writeln!(out, "{}", format_line(depth, &node, &details));
        stack.extend(children.into_iter().rev().map(|child| (child, depth + 1)));
    }
    out
}

/// Each watched path in turn, under a "== path" heading. A path that does not resolve says so.
pub fn export_watched(game: &Game, paths: &[String]) -> String {
    let mut out = String::new();
    for path in paths {
        let _ = writeln!(out, "== {path}");
        match game.resolve(path) {
            Some(addr) => out.push_str(&export_subtree(game, addr)),
            None => out.push_str("not found\n"),
        }
        out.push('\n');
    }
    out
}

/// "<label>_<timestamp>.txt" with only letters, digits and dashes; every other character becomes "_".
pub fn dump_file_name(label: &str, timestamp: &str) -> String {
    format!("{}_{}.txt", safe_part(label), safe_part(timestamp))
}

fn safe_part(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .take(FILE_PART_CAP)
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' })
        .collect();
    if cleaned.is_empty() { "untitled".into() } else { cleaned }
}

/// Folder for exports: `%APPDATA%\fisch-macro\dumps`.
pub fn dumps_dir() -> PathBuf {
    settings::default_dir().join(DUMPS_DIR)
}

/// Writes `text` to a file in the dumps folder and returns its path.
pub fn write_dump(file_name: &str, text: &str) -> std::io::Result<PathBuf> {
    let dir = dumps_dir();
    fs::create_dir_all(&dir)?;
    let path = dir.join(file_name);
    fs::write(&path, text)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn node(addr: usize, name: &str, class: &str) -> Node {
        Node { addr, name: name.into(), class: class.into(), child_count: 0 }
    }

    #[test]
    fn matches_ignores_case_and_accepts_an_empty_query() {
        let line = "PlayerGui [ScreenGui]";
        assert!(matches(line, "playergui"));
        assert!(matches(line, "SCREEN"));
        assert!(matches(line, ""));
        assert!(!matches(line, "reel"));
    }

    #[test]
    fn format_line_indents_and_adds_details_only_when_present() {
        let reel = node(0x1F00, "reel", "ScreenGui");
        assert_eq!(format_line(2, &reel, ""), "    reel [ScreenGui] 0x1F00");
        assert_eq!(format_line(0, &reel, "visible=true"), "reel [ScreenGui] 0x1F00  visible=true");
    }

    #[test]
    fn dump_file_name_keeps_only_safe_characters() {
        assert_eq!(dump_file_name("a/b:c*d", "2026-12-17 15:30:00.123"), "a_b_c_d_2026-12-17_15_30_00_123.txt");
        assert_eq!(dump_file_name("", ""), "untitled_untitled.txt");
        assert_eq!(dump_file_name("..", "t"), "___t.txt");
    }

    #[test]
    fn branch_reads_its_children_once_on_first_open() {
        let reads = Cell::new(0);
        let load = |addr: usize| {
            reads.set(reads.get() + 1);
            assert_eq!(addr, 0x10);
            vec![node(0x20, "Part", "Part"), node(0x30, "Model", "Model")]
        };
        let mut root = Branch::new(node(0x10, "Workspace", "Workspace"));
        assert!(root.children_mut().is_empty());
        root.toggle(load);
        assert!(root.open);
        assert_eq!(root.children_mut().len(), 2);
        root.toggle(load);
        assert!(!root.open);
        root.toggle(load);
        assert_eq!(reads.get(), 1);
        assert_eq!(root.children_mut()[1].node.name, "Model");
    }
}
