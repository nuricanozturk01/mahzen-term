//! Workspace model: `Window -> Tab -> PaneTree`, plus reserved floating layer and docks.
//!
//! Everything here is pure data and pure operations (no I/O, no UI), serializable with serde so session
//! restore can persist the exact same structure.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Smallest and largest split ratio a node may hold.
pub const MIN_RATIO: f32 = 0.1;
pub const MAX_RATIO: f32 = 0.9;

/// Stable pane identifier, unique within a tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PaneId(pub u64);

/// Stable tab identifier, unique within a window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct TabId(pub u64);

/// How a split lays out its two children.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Axis {
    /// Children sit side by side (left | right).
    Horizontal,
    /// Children are stacked (top / bottom).
    Vertical,
}

/// Direction for keyboard focus movement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

/// What a pane shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PaneKind {
    /// A shell session. `None` fields mean "use the default".
    Terminal {
        cwd: Option<PathBuf>,
        shell: Option<String>,
        /// Arguments for `shell` (a pane that runs one program, such as the file viewer).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        args: Vec<String>,
    },
    /// A module-provided panel.
    Panel { module: String, panel: String },
}

impl PaneKind {
    /// A terminal with default shell and cwd.
    pub fn terminal() -> Self {
        Self::Terminal {
            cwd: None,
            shell: None,
            args: Vec::new(),
        }
    }
}

/// A leaf of the pane tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pane {
    pub id: PaneId,
    pub kind: PaneKind,
    /// User-assigned title; `None` falls back to the process title.
    pub title: Option<String>,
}

/// Pane tree node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Node {
    Leaf(Pane),
    Split {
        axis: Axis,
        /// Share of the space given to `a`, always within `MIN_RATIO..=MAX_RATIO`.
        ratio: f32,
        a: Box<Node>,
        b: Box<Node>,
    },
}

/// Rectangle in normalized tab coordinates (`0.0..=1.0`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    /// The whole tab area.
    pub const FULL: Rect = Rect {
        x: 0.0,
        y: 0.0,
        w: 1.0,
        h: 1.0,
    };

    fn split(self, axis: Axis, ratio: f32) -> (Rect, Rect) {
        match axis {
            Axis::Horizontal => {
                let wa = self.w * ratio;
                (
                    Rect { w: wa, ..self },
                    Rect {
                        x: self.x + wa,
                        w: self.w - wa,
                        ..self
                    },
                )
            }
            Axis::Vertical => {
                let ha = self.h * ratio;
                (
                    Rect { h: ha, ..self },
                    Rect {
                        y: self.y + ha,
                        h: self.h - ha,
                        ..self
                    },
                )
            }
        }
    }

    fn center(self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
}

/// A split of the pane tree as seen by a UI that draws draggable separators.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SplitInfo {
    /// First leaf of the `a` child and of the `b` child; together they identify the split uniquely.
    pub a_first: PaneId,
    pub b_first: PaneId,
    pub axis: Axis,
    pub ratio: f32,
    /// Area covered by the whole split (both children).
    pub rect: Rect,
}

/// A pane floating above the tree (layout reserved; rendering arrives later).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FloatingPane {
    pub pane: Pane,
    pub rect: Rect,
}

/// Edge a dock is attached to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum DockSide {
    Left,
    Right,
    Bottom,
}

/// Reference to a module panel hosted in a dock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PanelRef {
    pub module: String,
    pub panel: String,
}

/// A dock: an edge strip hosting module panels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Dock {
    pub panels: Vec<PanelRef>,
    /// Fraction of the window the dock takes when visible.
    pub size: f32,
    pub visible: bool,
}

impl Default for Dock {
    fn default() -> Self {
        Self {
            panels: Vec::new(),
            size: 0.25,
            visible: false,
        }
    }
}

/// Workspace operation errors.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum WorkspaceError {
    #[error("pane {0:?} does not exist; pick an existing pane")]
    NoSuchPane(PaneId),
    #[error("tab {0:?} does not exist")]
    NoSuchTab(TabId),
    #[error("cannot close the last pane of a tab; close the tab instead")]
    LastPane,
    #[error("cannot close the last tab")]
    LastTab,
    #[error("workspace {0} does not exist; there are only {1}")]
    NoSuchWorkspace(usize, usize),
    #[error("cannot close the last workspace")]
    LastWorkspace,
    #[error("a workspace keeps at least one tab; open another tab first or close the tab instead")]
    LastTabOfWorkspace,
}

/// One tab: a pane tree plus optional floating panes and docks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tab {
    pub id: TabId,
    pub name: Option<String>,
    pub root: Node,
    pub focus: PaneId,
    pub zoomed: Option<PaneId>,
    #[serde(default)]
    pub floating: Vec<FloatingPane>,
    #[serde(default)]
    pub docks: BTreeMap<DockSide, Dock>,
    next_pane: u64,
}

impl Tab {
    /// A tab with a single pane of `kind`.
    pub fn new(id: TabId, kind: PaneKind) -> Self {
        let pane = Pane {
            id: PaneId(0),
            kind,
            title: None,
        };
        Self {
            id,
            name: None,
            root: Node::Leaf(pane),
            focus: PaneId(0),
            zoomed: None,
            floating: Vec::new(),
            docks: BTreeMap::new(),
            next_pane: 1,
        }
    }

    /// Ids of all tree panes in layout order (left/top first).
    pub fn pane_ids(&self) -> Vec<PaneId> {
        let mut out = Vec::new();
        collect_ids(&self.root, &mut out);
        out
    }

    /// Look up a tree pane.
    pub fn pane(&self, id: PaneId) -> Option<&Pane> {
        find_pane(&self.root, id)
    }

    /// Mutable lookup of a tree pane.
    pub fn pane_mut(&mut self, id: PaneId) -> Option<&mut Pane> {
        find_pane_mut(&mut self.root, id)
    }

    /// Normalized rectangle of every tree pane. A zoomed pane fills the tab alone.
    pub fn layout(&self) -> Vec<(PaneId, Rect)> {
        if let Some(z) = self.zoomed {
            return vec![(z, Rect::FULL)];
        }
        let mut out = Vec::new();
        layout_node(&self.root, Rect::FULL, &mut out);
        out
    }

    /// All splits with their areas, parents before children. Empty while a pane is zoomed.
    pub fn splits(&self) -> Vec<SplitInfo> {
        let mut out = Vec::new();
        if self.zoomed.is_none() {
            splits_node(&self.root, Rect::FULL, &mut out);
        }
        out
    }

    /// Set the ratio of the split identified by `(a_first, b_first)` (see [`SplitInfo`]); clamped.
    /// Returns false when no such split exists.
    pub fn set_split_ratio(&mut self, a_first: PaneId, b_first: PaneId, ratio: f32) -> bool {
        set_ratio_node(&mut self.root, a_first, b_first, ratio)
    }

    /// Split `target` along `axis`, placing a new pane of `kind` second. The new pane gets focus.
    pub fn split(
        &mut self,
        target: PaneId,
        axis: Axis,
        kind: PaneKind,
    ) -> Result<PaneId, WorkspaceError> {
        if self.pane(target).is_none() {
            return Err(WorkspaceError::NoSuchPane(target));
        }
        let new_id = PaneId(self.next_pane);
        self.next_pane += 1;
        let new_pane = Pane {
            id: new_id,
            kind,
            title: None,
        };
        split_node(&mut self.root, target, axis, new_pane);
        self.zoomed = None;
        self.focus = new_id;
        Ok(new_id)
    }

    /// Close a tree pane; its sibling takes the space. Focus moves to the sibling's first pane.
    pub fn close(&mut self, target: PaneId) -> Result<(), WorkspaceError> {
        if self.pane(target).is_none() {
            return Err(WorkspaceError::NoSuchPane(target));
        }
        if matches!(self.root, Node::Leaf(_)) {
            return Err(WorkspaceError::LastPane);
        }
        let root = std::mem::replace(&mut self.root, Node::Leaf(dummy_pane()));
        let (new_root, sibling_first) = remove_node(root, target);
        self.root = new_root.unwrap_or_else(|| Node::Leaf(dummy_pane()));
        if self.focus == target {
            if let Some(first) = sibling_first {
                self.focus = first;
            }
        }
        if self.zoomed == Some(target) {
            self.zoomed = None;
        }
        Ok(())
    }

    /// Move focus to the nearest pane in `dir`. Returns the new focus, or `None` if nothing lies that way.
    pub fn focus_dir(&mut self, dir: Direction) -> Option<PaneId> {
        let mut rects = Vec::new();
        layout_node(&self.root, Rect::FULL, &mut rects);
        let cur = rects.iter().find(|(id, _)| *id == self.focus)?.1;
        let (cx, cy) = cur.center();
        const EPS: f32 = 1e-4;
        let best = rects
            .iter()
            .filter(|(id, _)| *id != self.focus)
            .filter_map(|(id, r)| {
                let (rx, ry) = r.center();
                let overlap = match dir {
                    Direction::Left | Direction::Right => {
                        r.y < cur.y + cur.h - EPS && r.y + r.h > cur.y + EPS
                    }
                    Direction::Up | Direction::Down => {
                        r.x < cur.x + cur.w - EPS && r.x + r.w > cur.x + EPS
                    }
                };
                let ahead = match dir {
                    Direction::Left => rx < cx - EPS,
                    Direction::Right => rx > cx + EPS,
                    Direction::Up => ry < cy - EPS,
                    Direction::Down => ry > cy + EPS,
                };
                (overlap && ahead).then(|| {
                    let dist = (rx - cx).abs() + (ry - cy).abs();
                    (*id, dist)
                })
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))?;
        self.focus = best.0;
        self.zoomed = None;
        Some(best.0)
    }

    /// Grow (`delta > 0`) or shrink the pane inside its nearest ancestor split on `axis`.
    /// `delta` is a ratio change; the result is clamped.
    pub fn resize(&mut self, target: PaneId, axis: Axis, delta: f32) -> Result<(), WorkspaceError> {
        if self.pane(target).is_none() {
            return Err(WorkspaceError::NoSuchPane(target));
        }
        resize_node(&mut self.root, target, axis, delta, true);
        Ok(())
    }

    /// Move the nearest border of `target` on `axis` by `delta` of the split's size: positive moves it
    /// right/down, negative left/up, whichever side of the border the pane is on. Result is clamped.
    pub fn move_border(
        &mut self,
        target: PaneId,
        axis: Axis,
        delta: f32,
    ) -> Result<(), WorkspaceError> {
        if self.pane(target).is_none() {
            return Err(WorkspaceError::NoSuchPane(target));
        }
        resize_node(&mut self.root, target, axis, delta, false);
        Ok(())
    }

    /// Toggle zoom on `target` (zoomed pane fills the tab).
    pub fn toggle_zoom(&mut self, target: PaneId) -> Result<(), WorkspaceError> {
        if self.pane(target).is_none() {
            return Err(WorkspaceError::NoSuchPane(target));
        }
        self.zoomed = if self.zoomed == Some(target) {
            None
        } else {
            self.focus = target;
            Some(target)
        };
        Ok(())
    }

    /// Swap the positions of two tree panes (ids stay attached to their content).
    pub fn swap(&mut self, a: PaneId, b: PaneId) -> Result<(), WorkspaceError> {
        for id in [a, b] {
            if self.pane(id).is_none() {
                return Err(WorkspaceError::NoSuchPane(id));
            }
        }
        if a == b {
            return Ok(());
        }
        let (Some(pa), Some(pb)) = (self.pane(a).cloned(), self.pane(b).cloned()) else {
            return Ok(());
        };
        // Park slot `a` under a sentinel id so the two lookups below never see duplicate ids.
        let sentinel = PaneId(u64::MAX);
        if let Some(slot) = self.pane_mut(a) {
            slot.id = sentinel;
        }
        if let Some(slot) = self.pane_mut(b) {
            *slot = pa;
        }
        if let Some(slot) = self.pane_mut(sentinel) {
            *slot = pb;
        }
        Ok(())
    }
}

fn dummy_pane() -> Pane {
    Pane {
        id: PaneId(u64::MAX),
        kind: PaneKind::terminal(),
        title: None,
    }
}

fn collect_ids(n: &Node, out: &mut Vec<PaneId>) {
    match n {
        Node::Leaf(p) => out.push(p.id),
        Node::Split { a, b, .. } => {
            collect_ids(a, out);
            collect_ids(b, out);
        }
    }
}

fn find_pane(n: &Node, id: PaneId) -> Option<&Pane> {
    match n {
        Node::Leaf(p) => (p.id == id).then_some(p),
        Node::Split { a, b, .. } => find_pane(a, id).or_else(|| find_pane(b, id)),
    }
}

fn find_pane_mut(n: &mut Node, id: PaneId) -> Option<&mut Pane> {
    match n {
        Node::Leaf(p) => (p.id == id).then_some(p),
        Node::Split { a, b, .. } => find_pane_mut(a, id).or_else(|| find_pane_mut(b, id)),
    }
}

fn layout_node(n: &Node, r: Rect, out: &mut Vec<(PaneId, Rect)>) {
    match n {
        Node::Leaf(p) => out.push((p.id, r)),
        Node::Split { axis, ratio, a, b } => {
            let (ra, rb) = r.split(*axis, *ratio);
            layout_node(a, ra, out);
            layout_node(b, rb, out);
        }
    }
}

fn splits_node(n: &Node, r: Rect, out: &mut Vec<SplitInfo>) {
    if let Node::Split { axis, ratio, a, b } = n {
        out.push(SplitInfo {
            a_first: first_id(a),
            b_first: first_id(b),
            axis: *axis,
            ratio: *ratio,
            rect: r,
        });
        let (ra, rb) = r.split(*axis, *ratio);
        splits_node(a, ra, out);
        splits_node(b, rb, out);
    }
}

fn set_ratio_node(n: &mut Node, a_first: PaneId, b_first: PaneId, new: f32) -> bool {
    let Node::Split { ratio, a, b, .. } = n else {
        return false;
    };
    if first_id(a) == a_first && first_id(b) == b_first {
        *ratio = new.clamp(MIN_RATIO, MAX_RATIO);
        return true;
    }
    set_ratio_node(a, a_first, b_first, new) || set_ratio_node(b, a_first, b_first, new)
}

fn contains(n: &Node, id: PaneId) -> bool {
    find_pane(n, id).is_some()
}

fn split_node(n: &mut Node, target: PaneId, axis: Axis, new_pane: Pane) -> bool {
    match n {
        Node::Leaf(p) if p.id == target => {
            let old = std::mem::replace(n, Node::Leaf(dummy_pane()));
            *n = Node::Split {
                axis,
                ratio: 0.5,
                a: Box::new(old),
                b: Box::new(Node::Leaf(new_pane)),
            };
            true
        }
        Node::Leaf(_) => false,
        Node::Split { a, b, .. } => {
            if contains(a, target) {
                split_node(a, target, axis, new_pane)
            } else {
                split_node(b, target, axis, new_pane)
            }
        }
    }
}

/// Remove `target`; returns the remaining node and the first pane id of the promoted sibling.
fn remove_node(n: Node, target: PaneId) -> (Option<Node>, Option<PaneId>) {
    match n {
        Node::Leaf(p) if p.id == target => (None, None),
        leaf @ Node::Leaf(_) => (Some(leaf), None),
        Node::Split { axis, ratio, a, b } => {
            if matches!(&*a, Node::Leaf(p) if p.id == target) {
                let first = first_id(&b);
                return (Some(*b), Some(first));
            }
            if matches!(&*b, Node::Leaf(p) if p.id == target) {
                let first = first_id(&a);
                return (Some(*a), Some(first));
            }
            if contains(&a, target) {
                let (na, f) = remove_node(*a, target);
                let a = na.map_or_else(|| Box::new(Node::Leaf(dummy_pane())), Box::new);
                (Some(Node::Split { axis, ratio, a, b }), f)
            } else {
                let (nb, f) = remove_node(*b, target);
                let b = nb.map_or_else(|| Box::new(Node::Leaf(dummy_pane())), Box::new);
                (Some(Node::Split { axis, ratio, a, b }), f)
            }
        }
    }
}

fn first_id(n: &Node) -> PaneId {
    match n {
        Node::Leaf(p) => p.id,
        Node::Split { a, .. } => first_id(a),
    }
}

/// Returns true once the adjustment was applied.
fn resize_node(n: &mut Node, target: PaneId, axis: Axis, delta: f32, relative: bool) -> bool {
    let Node::Split {
        axis: ax,
        ratio,
        a,
        b,
    } = n
    else {
        return false;
    };
    let in_a = contains(a, target);
    let child = if in_a { a } else { b };
    // Prefer the deepest matching ancestor.
    if resize_node(child, target, axis, delta, relative) {
        return true;
    }
    if *ax == axis {
        let signed = if relative && !in_a { -delta } else { delta };
        *ratio = (*ratio + signed).clamp(MIN_RATIO, MAX_RATIO);
        return true;
    }
    false
}

/// Tab ids of one workspace start this far apart from the next workspace's, so ids stay unique when a tab moves.
const TAB_ID_STRIDE: u64 = 1 << 20;

/// A window: ordered tabs and the active one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Window {
    pub tabs: Vec<Tab>,
    pub active: TabId,
    next_tab: u64,
}

impl Window {
    /// A window with one tab holding one terminal pane.
    pub fn new() -> Self {
        let tab = Tab::new(TabId(0), PaneKind::terminal());
        Self {
            active: tab.id,
            tabs: vec![tab],
            next_tab: 1,
        }
    }

    /// A window with one terminal tab whose id (and every later one) starts at `base`.
    pub fn with_tab_base(base: u64) -> Self {
        let tab = Tab::new(TabId(base), PaneKind::terminal());
        Self {
            active: tab.id,
            tabs: vec![tab],
            next_tab: base + 1,
        }
    }

    /// Take a tab that came from another window and make it the active one.
    ///
    /// The window's own counter is left alone: ids are handed out from a range of their own per workspace, so a tab
    /// that arrives with an id from another range cannot meet a new id made here (bumping the counter would
    /// let two workspaces hand out the same id).
    pub fn adopt_tab(&mut self, tab: Tab) {
        self.active = tab.id;
        self.tabs.push(tab);
    }

    /// Take a tab out (for another window). The last tab stays: a window is never empty.
    pub fn take_tab(&mut self, id: TabId) -> Result<Tab, WorkspaceError> {
        let idx = self.index_of(id).ok_or(WorkspaceError::NoSuchTab(id))?;
        if self.tabs.len() == 1 {
            return Err(WorkspaceError::LastTabOfWorkspace);
        }
        let tab = self.tabs.remove(idx);
        if self.active == id {
            self.active = self.tabs[idx.min(self.tabs.len() - 1)].id;
        }
        Ok(tab)
    }

    /// Open a new tab after the active one and activate it.
    pub fn new_tab(&mut self, kind: PaneKind) -> TabId {
        let id = TabId(self.next_tab);
        self.next_tab += 1;
        let at = self
            .index_of(self.active)
            .map_or(self.tabs.len(), |i| i + 1);
        self.tabs.insert(at, Tab::new(id, kind));
        self.active = id;
        id
    }

    /// Close a tab; the neighbour becomes active. The last tab cannot be closed.
    pub fn close_tab(&mut self, id: TabId) -> Result<(), WorkspaceError> {
        let idx = self.index_of(id).ok_or(WorkspaceError::NoSuchTab(id))?;
        if self.tabs.len() == 1 {
            return Err(WorkspaceError::LastTab);
        }
        self.tabs.remove(idx);
        if self.active == id {
            self.active = self.tabs[idx.min(self.tabs.len() - 1)].id;
        }
        Ok(())
    }

    /// Activate a tab.
    pub fn activate(&mut self, id: TabId) -> Result<(), WorkspaceError> {
        self.index_of(id).ok_or(WorkspaceError::NoSuchTab(id))?;
        self.active = id;
        Ok(())
    }

    /// Activate the next (`step = 1`) or previous (`step = -1`) tab, wrapping.
    pub fn cycle(&mut self, step: i32) {
        let len = self.tabs.len() as i32;
        if let Some(i) = self.index_of(self.active) {
            let n = (i as i32 + step).rem_euclid(len) as usize;
            self.active = self.tabs[n].id;
        }
    }

    /// Move a tab to position `to` (clamped).
    pub fn move_tab(&mut self, id: TabId, to: usize) -> Result<(), WorkspaceError> {
        let idx = self.index_of(id).ok_or(WorkspaceError::NoSuchTab(id))?;
        let tab = self.tabs.remove(idx);
        self.tabs.insert(to.min(self.tabs.len()), tab);
        Ok(())
    }

    /// The active tab.
    pub fn active_tab(&self) -> &Tab {
        let i = self.index_of(self.active).unwrap_or(0);
        &self.tabs[i]
    }

    /// The active tab, mutably.
    pub fn active_tab_mut(&mut self) -> &mut Tab {
        let i = self.index_of(self.active).unwrap_or(0);
        &mut self.tabs[i]
    }

    fn index_of(&self, id: TabId) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }
}

impl Window {
    /// Check the structural invariants a restored (possibly hand-edited or corrupt) window must satisfy:
    /// at least one tab, unique tab ids, a valid active tab, and per tab: unique pane ids, a focused pane that
    /// exists, a zoomed pane that exists, split ratios in range. Returns a description of the first problem.
    pub fn validate(&self) -> Result<(), String> {
        self.validate_structure()?;
        if self.tabs.iter().any(|t| t.id.0 >= self.next_tab) {
            return Err("a tab id is beyond the window counter".into());
        }
        Ok(())
    }

    /// Like [`Window::validate`] without the tab-id counter check: a window of a workspace set may hold a tab that
    /// came from another workspace, whose id lies in that workspace's id range (uniqueness is checked by the set).
    pub fn validate_structure(&self) -> Result<(), String> {
        if self.tabs.is_empty() {
            return Err("window has no tabs".into());
        }
        let mut tab_ids: Vec<TabId> = self.tabs.iter().map(|t| t.id).collect();
        tab_ids.sort();
        tab_ids.dedup();
        if tab_ids.len() != self.tabs.len() {
            return Err("duplicate tab ids".into());
        }
        if self.index_of(self.active).is_none() {
            return Err("active tab does not exist".into());
        }
        for t in &self.tabs {
            let ids = t.pane_ids();
            let mut sorted = ids.clone();
            sorted.sort();
            sorted.dedup();
            if sorted.len() != ids.len() {
                return Err(format!("tab {:?} has duplicate pane ids", t.id));
            }
            if !ids.contains(&t.focus) {
                return Err(format!("tab {:?} focuses a missing pane", t.id));
            }
            if t.zoomed.is_some_and(|z| !ids.contains(&z)) {
                return Err(format!("tab {:?} zooms a missing pane", t.id));
            }
            if !ratios_in_range(&t.root) {
                return Err(format!(
                    "tab {:?} has a split ratio outside {MIN_RATIO}..{MAX_RATIO}",
                    t.id
                ));
            }
            if ids.iter().any(|p| p.0 >= t.next_pane) {
                return Err(format!("tab {:?} has a pane id beyond its counter", t.id));
            }
        }
        Ok(())
    }
}

fn ratios_in_range(n: &Node) -> bool {
    match n {
        Node::Leaf(_) => true,
        Node::Split { ratio, a, b, .. } => {
            (MIN_RATIO..=MAX_RATIO).contains(ratio) && ratios_in_range(a) && ratios_in_range(b)
        }
    }
}

impl Default for Window {
    fn default() -> Self {
        Self::new()
    }
}

/// Named groups of tabs: one is shown (it lives in the caller's [`Window`]), the others wait here with their
/// terminals still running. Switching swaps windows; tab ids stay unique across all of them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "WorkspacesSaved", into = "WorkspacesSaved")]
pub struct Workspaces {
    /// Stable ids, one per workspace: a window remembers which workspace it shows by id, and positions change.
    ids: Vec<u64>,
    next_id: u64,
    names: Vec<String>,
    /// The windows of every workspace except the current one (`None` at the current index).
    parked: Vec<Option<Window>>,
    current: usize,
    next_base: u64,
}

/// The file form of [`Workspaces`]: TOML has no `None` inside arrays, so the parked windows are listed without a gap
/// at the current index.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct WorkspacesSaved {
    #[serde(default)]
    ids: Vec<u64>,
    #[serde(default)]
    next_id: u64,
    names: Vec<String>,
    current: usize,
    next_base: u64,
    parked: Vec<Window>,
}

impl From<Workspaces> for WorkspacesSaved {
    fn from(w: Workspaces) -> Self {
        Self {
            ids: w.ids,
            next_id: w.next_id,
            names: w.names,
            current: w.current,
            next_base: w.next_base,
            parked: w.parked.into_iter().flatten().collect(),
        }
    }
}

impl From<WorkspacesSaved> for Workspaces {
    fn from(s: WorkspacesSaved) -> Self {
        let mut windows = s.parked.into_iter();
        let parked = (0..s.names.len())
            .map(|i| if i == s.current { None } else { windows.next() })
            .collect();
        // Files from before ids existed get them from the order.
        let (ids, next_id) = if s.ids.len() == s.names.len() {
            (s.ids, s.next_id)
        } else {
            ((0..s.names.len() as u64).collect(), s.names.len() as u64)
        };
        Self {
            ids,
            next_id,
            names: s.names,
            parked,
            current: s.current,
            next_base: s.next_base,
        }
    }
}

impl Default for Workspaces {
    fn default() -> Self {
        Self::new()
    }
}

impl Workspaces {
    /// One workspace, "1". Its window is the one the caller already has (ids from 0).
    pub fn new() -> Self {
        Self {
            ids: vec![0],
            next_id: 1,
            names: vec!["1".into()],
            parked: vec![None],
            current: 0,
            next_base: TAB_ID_STRIDE,
        }
    }

    pub fn len(&self) -> usize {
        self.names.len()
    }

    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    pub fn current(&self) -> usize {
        self.current
    }

    /// The stable id of the workspace at `index`.
    pub fn id(&self, index: usize) -> Option<u64> {
        self.ids.get(index).copied()
    }

    /// Where the workspace with this id is now.
    pub fn index_of(&self, id: u64) -> Option<usize> {
        self.ids.iter().position(|i| *i == id)
    }

    /// The workspace that holds `tab` (`shown` is the window of the current one).
    pub fn locate_tab(&self, shown: &Window, tab: TabId) -> Option<usize> {
        if shown.tabs.iter().any(|t| t.id == tab) {
            return Some(self.current);
        }
        self.parked.iter().position(|w| {
            w.as_ref()
                .is_some_and(|w| w.tabs.iter().any(|t| t.id == tab))
        })
    }

    /// Close workspace `index`, which must not be the shown one; its window is returned.
    pub fn close_parked(&mut self, index: usize) -> Result<Window, WorkspaceError> {
        self.check(index)?;
        if self.names.len() == 1 {
            return Err(WorkspaceError::LastWorkspace);
        }
        let Some(window) = self.parked[index].take() else {
            return Err(WorkspaceError::NoSuchWorkspace(index, self.names.len()));
        };
        self.names.remove(index);
        self.parked.remove(index);
        self.ids.remove(index);
        if index < self.current {
            self.current -= 1;
        }
        Ok(window)
    }

    pub fn name(&self, index: usize) -> Option<&str> {
        self.names.get(index).map(String::as_str)
    }

    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// The window of workspace `index` when it is parked (not the current one).
    pub fn parked(&self, index: usize) -> Option<&Window> {
        self.parked.get(index).and_then(Option::as_ref)
    }

    /// Every parked window, for work that must see all tabs (which terminals to keep running, unsaved files).
    pub fn parked_windows(&self) -> impl Iterator<Item = &Window> {
        self.parked.iter().flatten()
    }

    /// Parked windows, mutably (cleaning restored data).
    pub fn parked_windows_mut(&mut self) -> impl Iterator<Item = &mut Window> {
        self.parked.iter_mut().flatten()
    }

    fn check(&self, index: usize) -> Result<(), WorkspaceError> {
        if index < self.names.len() {
            Ok(())
        } else {
            Err(WorkspaceError::NoSuchWorkspace(index, self.names.len()))
        }
    }

    /// Open a new workspace after the current one, with a fresh terminal tab, and show it.
    pub fn create(&mut self, shown: &mut Window, name: Option<&str>) -> usize {
        let at = self.current + 1;
        let base = self.next_base;
        self.next_base += TAB_ID_STRIDE;
        let fresh = Window::with_tab_base(base);
        let label = name
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map_or_else(|| self.unused_number(), |n| n.chars().take(40).collect());
        let old = std::mem::replace(shown, fresh);
        self.parked[self.current] = Some(old);
        self.names.insert(at, label);
        self.parked.insert(at, None);
        self.ids.insert(at, self.next_id);
        self.next_id += 1;
        self.current = at;
        at
    }

    fn unused_number(&self) -> String {
        (1..)
            .map(|n: usize| n.to_string())
            .find(|n| !self.names.contains(n))
            .unwrap_or_default()
    }

    /// Show workspace `index`: the shown window goes away and the parked one takes its place.
    pub fn switch(&mut self, shown: &mut Window, index: usize) -> Result<(), WorkspaceError> {
        self.check(index)?;
        if index == self.current {
            return Ok(());
        }
        let Some(target) = self.parked[index].take() else {
            return Err(WorkspaceError::NoSuchWorkspace(index, self.names.len()));
        };
        let old = std::mem::replace(shown, target);
        self.parked[self.current] = Some(old);
        self.current = index;
        Ok(())
    }

    /// Next (`step` 1) or previous (-1) workspace, wrapping.
    pub fn cycle(&mut self, shown: &mut Window, step: isize) -> Result<usize, WorkspaceError> {
        let n = self.names.len() as isize;
        let to = (self.current as isize + step).rem_euclid(n) as usize;
        self.switch(shown, to)?;
        Ok(to)
    }

    /// Send tab `id` of the shown window to workspace `index` (it becomes that workspace's active tab).
    /// The shown window keeps at least one tab. Returns the index; the caller decides whether to follow.
    pub fn move_tab(
        &mut self,
        shown: &mut Window,
        id: TabId,
        index: usize,
    ) -> Result<(), WorkspaceError> {
        self.check(index)?;
        if index == self.current {
            return Ok(());
        }
        let tab = shown.take_tab(id)?;
        match self.parked[index].as_mut() {
            Some(w) => w.adopt_tab(tab),
            None => unreachable!("only the current workspace has no parked window"),
        }
        Ok(())
    }

    /// Rename the current or another workspace (empty names are refused by keeping the old one).
    pub fn rename(&mut self, index: usize, name: &str) -> Result<(), WorkspaceError> {
        self.check(index)?;
        let name: String = name.trim().chars().take(40).collect();
        if !name.is_empty() {
            self.names[index] = name;
        }
        Ok(())
    }

    /// Close the current workspace: its tabs are returned (the caller stops their terminals) and the neighbour is
    /// shown. The last workspace cannot be closed.
    pub fn close_current(&mut self, shown: &mut Window) -> Result<Window, WorkspaceError> {
        if self.names.len() == 1 {
            return Err(WorkspaceError::LastWorkspace);
        }
        let at = self.current;
        let to = if at + 1 < self.names.len() {
            at + 1
        } else {
            at - 1
        };
        let Some(next) = self.parked[to].take() else {
            return Err(WorkspaceError::NoSuchWorkspace(to, self.names.len()));
        };
        let closed = std::mem::replace(shown, next);
        self.names.remove(at);
        self.parked.remove(at);
        self.ids.remove(at);
        self.current = if to > at { to - 1 } else { to };
        Ok(closed)
    }

    /// Check what a restored (hand-edited or corrupt) set must satisfy.
    pub fn validate(&self, shown: &Window) -> Result<(), String> {
        if self.names.is_empty()
            || self.names.len() != self.parked.len()
            || self.names.len() != self.ids.len()
        {
            return Err("workspace list is inconsistent".into());
        }
        if self.current >= self.names.len() || self.parked[self.current].is_some() {
            return Err("current workspace is wrong".into());
        }
        let mut ids = std::collections::BTreeSet::new();
        let mut add = |w: &Window| -> Result<(), String> {
            w.validate_structure()?;
            for t in &w.tabs {
                if !ids.insert(t.id) {
                    return Err("a tab id is used by two workspaces".into());
                }
            }
            Ok(())
        };
        add(shown)?;
        for (i, p) in self.parked.iter().enumerate() {
            match (i == self.current, p) {
                (true, None) => {}
                (false, Some(w)) => add(w)?,
                _ => return Err("a parked workspace has no window".into()),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn t() -> Tab {
        Tab::new(TabId(0), PaneKind::terminal())
    }

    fn ratios_ok(n: &Node) -> bool {
        match n {
            Node::Leaf(_) => true,
            Node::Split { ratio, a, b, .. } => {
                (MIN_RATIO..=MAX_RATIO).contains(ratio) && ratios_ok(a) && ratios_ok(b)
            }
        }
    }

    #[test]
    fn split_adds_pane_and_focuses_it() {
        let mut tab = t();
        let new = tab
            .split(PaneId(0), Axis::Horizontal, PaneKind::terminal())
            .unwrap();
        assert_eq!(tab.pane_ids(), vec![PaneId(0), new]);
        assert_eq!(tab.focus, new);
    }

    #[test]
    fn split_unknown_pane_errors() {
        let mut tab = t();
        assert_eq!(
            tab.split(PaneId(9), Axis::Vertical, PaneKind::terminal()),
            Err(WorkspaceError::NoSuchPane(PaneId(9)))
        );
    }

    #[test]
    fn close_promotes_sibling_and_moves_focus() {
        let mut tab = t();
        let b = tab
            .split(PaneId(0), Axis::Horizontal, PaneKind::terminal())
            .unwrap();
        tab.close(b).unwrap();
        assert_eq!(tab.pane_ids(), vec![PaneId(0)]);
        assert_eq!(tab.focus, PaneId(0));
    }

    #[test]
    fn close_last_pane_is_refused() {
        let mut tab = t();
        assert_eq!(tab.close(PaneId(0)), Err(WorkspaceError::LastPane));
    }

    #[test]
    fn layout_halves_space() {
        let mut tab = t();
        let b = tab
            .split(PaneId(0), Axis::Horizontal, PaneKind::terminal())
            .unwrap();
        let l = tab.layout();
        assert_eq!(
            l[0],
            (
                PaneId(0),
                Rect {
                    x: 0.0,
                    y: 0.0,
                    w: 0.5,
                    h: 1.0
                }
            )
        );
        assert_eq!(
            l[1],
            (
                b,
                Rect {
                    x: 0.5,
                    y: 0.0,
                    w: 0.5,
                    h: 1.0
                }
            )
        );
    }

    #[test]
    fn focus_moves_across_grid() {
        // 0 | 1 on top, 2 under 1
        let mut tab = t();
        let b = tab
            .split(PaneId(0), Axis::Horizontal, PaneKind::terminal())
            .unwrap();
        let c = tab.split(b, Axis::Vertical, PaneKind::terminal()).unwrap();
        tab.focus = c;
        assert_eq!(tab.focus_dir(Direction::Up), Some(b));
        assert_eq!(tab.focus_dir(Direction::Left), Some(PaneId(0)));
        assert_eq!(tab.focus_dir(Direction::Left), None);
        assert_eq!(tab.focus_dir(Direction::Right), Some(b));
    }

    #[test]
    fn resize_clamps() {
        let mut tab = t();
        tab.split(PaneId(0), Axis::Horizontal, PaneKind::terminal())
            .unwrap();
        tab.resize(PaneId(0), Axis::Horizontal, 5.0).unwrap();
        let Node::Split { ratio, .. } = tab.root else {
            panic!("split expected")
        };
        assert_eq!(ratio, MAX_RATIO);
    }

    #[test]
    fn resize_second_child_inverts_delta() {
        let mut tab = t();
        let b = tab
            .split(PaneId(0), Axis::Horizontal, PaneKind::terminal())
            .unwrap();
        tab.resize(b, Axis::Horizontal, 0.1).unwrap();
        let Node::Split { ratio, .. } = tab.root else {
            panic!("split expected")
        };
        assert!((ratio - 0.4).abs() < 1e-6);
    }

    #[test]
    fn splits_expose_areas_and_ratio_can_be_set() {
        let mut tab = t();
        let b = tab
            .split(PaneId(0), Axis::Horizontal, PaneKind::terminal())
            .unwrap();
        let c = tab.split(b, Axis::Vertical, PaneKind::terminal()).unwrap();
        let sp = tab.splits();
        assert_eq!(sp.len(), 2);
        assert_eq!((sp[0].a_first, sp[0].b_first), (PaneId(0), b));
        assert_eq!(
            sp[1].rect,
            Rect {
                x: 0.5,
                y: 0.0,
                w: 0.5,
                h: 1.0
            }
        );
        assert!(tab.set_split_ratio(b, c, 2.0));
        assert_eq!(tab.splits()[1].ratio, MAX_RATIO);
        assert!(tab.set_split_ratio(PaneId(0), b, 0.3));
        assert_eq!(tab.splits()[0].ratio, 0.3);
        assert!(!tab.set_split_ratio(c, b, 0.5));
        tab.toggle_zoom(b).unwrap();
        assert!(tab.splits().is_empty());
    }

    #[test]
    fn move_border_moves_the_same_way_from_either_side() {
        let mut tab = t();
        let b = tab
            .split(PaneId(0), Axis::Horizontal, PaneKind::terminal())
            .unwrap();
        tab.move_border(PaneId(0), Axis::Horizontal, 0.1).unwrap();
        assert!((tab.splits()[0].ratio - 0.6).abs() < 1e-6);
        tab.move_border(b, Axis::Horizontal, 0.1).unwrap();
        assert!((tab.splits()[0].ratio - 0.7).abs() < 1e-6);
        tab.move_border(b, Axis::Horizontal, -0.4).unwrap();
        assert!((tab.splits()[0].ratio - 0.3).abs() < 1e-6);
    }

    #[test]
    fn zoom_toggles_and_fills() {
        let mut tab = t();
        let b = tab
            .split(PaneId(0), Axis::Horizontal, PaneKind::terminal())
            .unwrap();
        tab.toggle_zoom(b).unwrap();
        assert_eq!(tab.layout(), vec![(b, Rect::FULL)]);
        tab.toggle_zoom(b).unwrap();
        assert_eq!(tab.layout().len(), 2);
    }

    #[test]
    fn swap_exchanges_content() {
        let mut tab = t();
        let b = tab
            .split(
                PaneId(0),
                Axis::Horizontal,
                PaneKind::Panel {
                    module: "m".into(),
                    panel: "p".into(),
                },
            )
            .unwrap();
        tab.swap(PaneId(0), b).unwrap();
        assert!(matches!(tab.pane_ids().first(), Some(&id) if id == b));
    }

    #[test]
    fn window_tab_lifecycle() {
        let mut w = Window::new();
        let t1 = w.new_tab(PaneKind::terminal());
        assert_eq!(w.active, t1);
        assert_eq!(w.tabs.len(), 2);
        w.cycle(1);
        assert_eq!(w.active, TabId(0));
        w.cycle(-1);
        assert_eq!(w.active, t1);
        w.close_tab(t1).unwrap();
        assert_eq!(w.active, TabId(0));
        assert_eq!(w.close_tab(TabId(0)), Err(WorkspaceError::LastTab));
    }

    #[test]
    fn validate_accepts_normal_windows_and_rejects_corrupt_ones() {
        let mut w = Window::new();
        w.new_tab(PaneKind::terminal());
        let b = w.active_tab().focus;
        w.active_tab_mut()
            .split(b, Axis::Horizontal, PaneKind::terminal())
            .unwrap();
        assert_eq!(w.validate(), Ok(()));

        let mut bad = w.clone();
        bad.tabs.clear();
        assert!(bad.validate().is_err());
        let mut bad = w.clone();
        bad.active = TabId(99);
        assert!(bad.validate().unwrap_err().contains("active"));
        let mut bad = w.clone();
        bad.active_tab_mut().focus = PaneId(77);
        assert!(bad.validate().unwrap_err().contains("focuses"));
        let mut bad = w.clone();
        bad.active_tab_mut().zoomed = Some(PaneId(77));
        assert!(bad.validate().unwrap_err().contains("zooms"));
        let mut bad = w.clone();
        let tab = bad.active_tab_mut();
        let ids = tab.pane_ids();
        tab.set_split_ratio(ids[0], ids[1], 0.5);
        if let Node::Split { ratio, .. } = &mut tab.root {
            *ratio = 5.0;
        }
        assert!(bad.validate().unwrap_err().contains("ratio"));
        let mut bad = w.clone();
        bad.tabs[1] = bad.tabs[0].clone();
        assert!(bad.validate().unwrap_err().contains("duplicate"));
    }

    #[test]
    fn restored_window_keeps_working_after_a_round_trip() {
        let mut w = Window::new();
        let id = w.active_tab().focus;
        w.active_tab_mut()
            .split(id, Axis::Vertical, PaneKind::terminal())
            .unwrap();
        let text = toml::to_string(&w).unwrap();
        let mut back: Window = toml::from_str(&text).unwrap();
        assert_eq!(back.validate(), Ok(()));
        // The id counters survived: a new pane never reuses an existing id.
        let new = back
            .active_tab_mut()
            .split(id, Axis::Horizontal, PaneKind::terminal())
            .unwrap();
        assert_eq!(
            back.active_tab()
                .pane_ids()
                .iter()
                .filter(|p| **p == new)
                .count(),
            1
        );
        assert_eq!(back.validate(), Ok(()));
    }

    #[test]
    fn move_tab_reorders() {
        let mut w = Window::new();
        let t1 = w.new_tab(PaneKind::terminal());
        w.move_tab(t1, 0).unwrap();
        assert_eq!(w.tabs[0].id, t1);
    }

    #[test]
    fn serde_round_trip_keeps_reserved_layers() {
        let mut w = Window::new();
        let tab = w.active_tab_mut();
        tab.docks.insert(
            DockSide::Left,
            Dock {
                panels: vec![PanelRef {
                    module: "explorer".into(),
                    panel: "tree".into(),
                }],
                size: 0.2,
                visible: true,
            },
        );
        tab.floating.push(FloatingPane {
            pane: Pane {
                id: PaneId(50),
                kind: PaneKind::terminal(),
                title: Some("hud".into()),
            },
            rect: Rect {
                x: 0.2,
                y: 0.2,
                w: 0.5,
                h: 0.5,
            },
        });
        let s = toml::to_string(&w).unwrap();
        let back: Window = toml::from_str(&s).unwrap();
        assert_eq!(w, back);
    }

    #[derive(Debug, Clone)]
    enum Op {
        Split(usize, bool),
        Close(usize),
        Resize(usize, bool, i8),
        Zoom(usize),
        Focus(u8),
    }

    fn op() -> impl Strategy<Value = Op> {
        prop_oneof![
            (0..8usize, any::<bool>()).prop_map(|(i, h)| Op::Split(i, h)),
            (0..8usize).prop_map(Op::Close),
            (0..8usize, any::<bool>(), any::<i8>()).prop_map(|(i, h, d)| Op::Resize(i, h, d)),
            (0..8usize).prop_map(Op::Zoom),
            (0..4u8).prop_map(Op::Focus),
        ]
    }

    proptest! {
        #[test]
        fn tree_invariants_hold(ops in proptest::collection::vec(op(), 0..60)) {
            let mut tab = t();
            for o in ops {
                let ids = tab.pane_ids();
                let pick = |i: usize| ids[i % ids.len()];
                match o {
                    Op::Split(i, h) => {
                        let axis = if h { Axis::Horizontal } else { Axis::Vertical };
                        tab.split(pick(i), axis, PaneKind::terminal()).unwrap();
                    }
                    Op::Close(i) => { let _ = tab.close(pick(i)); }
                    Op::Resize(i, h, d) => {
                        let axis = if h { Axis::Horizontal } else { Axis::Vertical };
                        tab.resize(pick(i), axis, f32::from(d) / 50.0).unwrap();
                    }
                    Op::Zoom(i) => tab.toggle_zoom(pick(i)).unwrap(),
                    Op::Focus(d) => {
                        let dir = [Direction::Left, Direction::Right, Direction::Up, Direction::Down][d as usize];
                        tab.focus_dir(dir);
                    }
                }
                let ids = tab.pane_ids();
                prop_assert!(!ids.is_empty());
                prop_assert!(ids.contains(&tab.focus));
                prop_assert!(ratios_ok(&tab.root));
                let mut sorted = ids.clone();
                sorted.sort();
                sorted.dedup();
                prop_assert_eq!(sorted.len(), ids.len());
                // Unzoomed layout tiles the full area.
                let mut copy = tab.clone();
                copy.zoomed = None;
                let area: f32 = copy.layout().iter().map(|(_, r)| r.w * r.h).sum();
                prop_assert!((area - 1.0).abs() < 1e-3);
            }
        }
    }
}

#[cfg(test)]
mod workspaces_tests {
    use super::*;
    use proptest::prelude::*;

    fn tab_ids(w: &Window) -> Vec<u64> {
        w.tabs.iter().map(|t| t.id.0).collect()
    }

    #[test]
    fn a_new_workspace_is_shown_and_the_old_one_waits_with_its_tabs() {
        let mut w = Window::new();
        w.new_tab(PaneKind::terminal());
        let before = tab_ids(&w);
        let mut ws = Workspaces::new();
        let at = ws.create(&mut w, Some("api"));
        assert_eq!((at, ws.current(), ws.len()), (1, 1, 2));
        assert_eq!(ws.name(1), Some("api"));
        assert_eq!(w.tabs.len(), 1, "a fresh workspace has one tab");
        assert_eq!(
            tab_ids(ws.parked(0).unwrap()),
            before,
            "nothing of the old one is lost"
        );
        ws.switch(&mut w, 0).unwrap();
        assert_eq!(tab_ids(&w), before);
        assert_eq!(ws.current(), 0);
        assert!(ws.validate(&w).is_ok());
    }

    #[test]
    fn tab_ids_stay_unique_when_a_tab_moves_between_workspaces() {
        let mut w = Window::new();
        let mut ws = Workspaces::new();
        w.new_tab(PaneKind::terminal());
        let moving = w.active;
        ws.create(&mut w, None);
        w.new_tab(PaneKind::terminal());
        ws.switch(&mut w, 0).unwrap();
        ws.move_tab(&mut w, moving, 1).unwrap();
        assert!(!tab_ids(&w).contains(&moving.0));
        assert!(tab_ids(ws.parked(1).unwrap()).contains(&moving.0));
        // The moved tab is the active one over there, and new tabs there never reuse its id.
        ws.switch(&mut w, 1).unwrap();
        assert_eq!(w.active, moving);
        let fresh = w.new_tab(PaneKind::terminal());
        assert_ne!(fresh, moving);
        assert!(ws.validate(&w).is_ok());
    }

    #[test]
    fn the_last_tab_and_the_last_workspace_stay() {
        let mut w = Window::new();
        let mut ws = Workspaces::new();
        ws.create(&mut w, None);
        let only = w.active;
        assert_eq!(
            ws.move_tab(&mut w, only, 0),
            Err(WorkspaceError::LastTabOfWorkspace)
        );
        assert_eq!(w.tabs.len(), 1);
        assert_eq!(
            ws.move_tab(&mut w, only, 9),
            Err(WorkspaceError::NoSuchWorkspace(9, 2))
        );
        assert!(ws.switch(&mut w, 5).is_err());
        let closed = ws.close_current(&mut w).unwrap();
        assert_eq!(closed.tabs.len(), 1);
        assert_eq!((ws.len(), ws.current()), (1, 0));
        assert_eq!(ws.close_current(&mut w), Err(WorkspaceError::LastWorkspace));
        assert!(ws.validate(&w).is_ok());
    }

    #[test]
    fn cycling_wraps_and_names_are_cleaned() {
        let mut w = Window::new();
        let mut ws = Workspaces::new();
        ws.create(&mut w, Some("  "));
        ws.create(&mut w, Some(&"x".repeat(100)));
        assert_eq!(ws.name(1), Some("2"), "a blank name becomes a free number");
        assert_eq!(ws.name(2).unwrap().chars().count(), 40);
        assert_eq!(ws.cycle(&mut w, 1).unwrap(), 0, "wraps forward");
        assert_eq!(ws.cycle(&mut w, -1).unwrap(), 2, "wraps back");
        ws.rename(0, "").unwrap();
        assert_eq!(ws.name(0), Some("1"), "an empty rename keeps the old name");
        ws.rename(0, "home").unwrap();
        assert_eq!(ws.name(0), Some("home"));
    }

    #[test]
    fn ids_stay_with_their_workspace_when_positions_change() {
        let mut w = Window::new();
        let mut ws = Workspaces::new();
        let first = ws.id(0).unwrap();
        ws.create(&mut w, Some("b"));
        let second = ws.id(1).unwrap();
        ws.create(&mut w, Some("c"));
        let third = ws.id(2).unwrap();
        assert_eq!((first, second, third), (0, 1, 2));
        // A workspace opened in the middle gets a new id; the others keep theirs.
        ws.switch(&mut w, 0).unwrap();
        ws.create(&mut w, Some("mid"));
        assert_eq!(ws.index_of(second), Some(2));
        assert_eq!(ws.index_of(third), Some(3));
        // Closing a parked workspace keeps the shown one shown.
        let shown_id = ws.id(ws.current()).unwrap();
        let _ = ws.close_parked(3).unwrap();
        assert_eq!(ws.id(ws.current()), Some(shown_id));
        assert_eq!(ws.index_of(third), None);
        assert!(ws.validate(&w).is_ok());
        // A tab is found in the workspace that holds it.
        let tab = w.active;
        assert_eq!(ws.locate_tab(&w, tab), Some(ws.current()));
        assert_eq!(ws.locate_tab(&w, TabId(999_999_999)), None);
    }

    #[test]
    fn restored_sets_are_checked() {
        let w = Window::new();
        let mut ws = Workspaces::new();
        assert!(ws.validate(&w).is_ok());
        ws.names.push("x".into());
        assert!(ws.validate(&w).is_err(), "names and windows must match");
        ws.parked.push(Some(Window::new()));
        assert!(
            ws.validate(&w).is_err(),
            "two workspaces may not share tab id 0"
        );
    }

    #[derive(Debug, Clone)]
    enum Op {
        Create,
        Switch(usize),
        Cycle(bool),
        NewTab,
        CloseTab,
        MoveTab(usize),
        CloseWorkspace,
    }

    fn op() -> impl Strategy<Value = Op> {
        prop_oneof![
            Just(Op::Create),
            (0usize..6).prop_map(Op::Switch),
            any::<bool>().prop_map(Op::Cycle),
            Just(Op::NewTab),
            Just(Op::CloseTab),
            (0usize..6).prop_map(Op::MoveTab),
            Just(Op::CloseWorkspace),
        ]
    }

    proptest! {
        #[test]
        fn whatever_is_done_the_set_stays_valid_and_no_tab_is_lost_or_doubled(ops in proptest::collection::vec(op(), 0..60)) {
            let mut w = Window::new();
            let mut ws = Workspaces::new();
            for o in ops {
                match o {
                    Op::Create => { ws.create(&mut w, None); }
                    Op::Switch(i) => { let _ = ws.switch(&mut w, i); }
                    Op::Cycle(f) => { let _ = ws.cycle(&mut w, if f { 1 } else { -1 }); }
                    Op::NewTab => { w.new_tab(PaneKind::terminal()); }
                    Op::CloseTab => { let id = w.active; let _ = w.close_tab(id); }
                    Op::MoveTab(i) => { let id = w.active; let _ = ws.move_tab(&mut w, id, i); }
                    Op::CloseWorkspace => { let _ = ws.close_current(&mut w); }
                }
                prop_assert!(ws.validate(&w).is_ok(), "{:?}", ws.validate(&w));
                prop_assert!(!w.tabs.is_empty());
            }
        }
    }
}
