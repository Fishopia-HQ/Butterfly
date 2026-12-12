//! Butterfly core: a UIKit-style view tree, layout, input handling, and a
//! backend trait that draws the tree somewhere.

use std::error::Error;
use std::fmt;

/// Height of one table row, in points.
pub const TABLE_ROW_HEIGHT: f32 = 44.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ViewId(pub u32);

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// The small icon drawn at the right edge of a table row, like UITableViewCell.accessoryType.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Accessory {
    #[default]
    None,
    /// A ">" chevron that shows the row leads somewhere.
    Disclosure,
    /// A check mark, for the current choice in a list.
    Checkmark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StackAxis {
    #[default]
    Vertical,
    Horizontal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutAttribute {
    Leading,
    Trailing,
    Top,
    Bottom,
    CenterX,
    CenterY,
    Width,
    Height,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct LayoutConstraints {
    pub leading: Option<f32>,
    pub trailing: Option<f32>,
    pub top: Option<f32>,
    pub bottom: Option<f32>,
    pub center_x: Option<f32>,
    pub center_y: Option<f32>,
    pub width: Option<f32>,
    pub height: Option<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RelativeConstraint {
    pub attribute: LayoutAttribute,
    pub related_view: ViewId,
    pub related_attribute: LayoutAttribute,
    pub constant: f32,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub enum WebPage {
    #[default]
    Blank,
    Url(String),
    Html {
        html: String,
        base_url: Option<String>,
    },
}

/// One row of a table.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TableRow {
    /// Main text, drawn on the left.
    pub title: String,
    /// Secondary text, drawn in grey on the right. Empty for none.
    pub detail: String,
    /// Section headers are drawn as grey bands and cannot be selected.
    pub is_header: bool,
    pub accessory: Accessory,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ViewKind {
    /// Plain container, like UIView.
    Container,
    /// Text label, like UILabel.
    Label { text: String },
    /// Tappable button, like UIButton.
    Button { title: String },
    /// Scrolling list of rows, like a UITableView.
    ///
    /// A table takes all the vertical space its parent has left below it, and
    /// scrolls when its rows do not fit.
    Table {
        rows: Vec<TableRow>,
        selected: Option<usize>,
    },
    /// Arranges child views along one axis.
    Stack { axis: StackAxis, spacing: f32 },
    /// Web content rendered by the platform WebKit backend.
    WebView { page: WebPage },
    /// A pixel surface the app draws into each frame, like a game canvas.
    /// `pixels` holds RGBA bytes, row by row, `width * height * 4` long.
    /// The canvas fills the vertical space left in its parent and scales its pixels to fit.
    Canvas {
        width: u32,
        height: u32,
        pixels: Vec<u8>,
    },
}

#[derive(Debug, Clone)]
pub struct View {
    pub id: ViewId,
    pub kind: ViewKind,
    pub frame: Rect,
    pub children: Vec<ViewId>,
    pub parent: Option<ViewId>,
    pub constraints: LayoutConstraints,
    pub relative_constraints: Vec<RelativeConstraint>,
    /// Scroll offset in points. Only tables use it.
    pub scroll_y: f32,
}

/// Events delivered to the app.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Event {
    /// The user asked to close the window.
    Quit,
    /// A button was tapped.
    Tap(ViewId),
    /// A table row was tapped.
    Select { view: ViewId, row: usize },
    /// A key was pressed (`down` true) or released. `code` is one of the `key` constants.
    Key { code: u32, down: bool },
    /// A character was typed into the focused text input.
    Text(char),
}

/// Key codes delivered with `Event::Key`. Other keys are not reported.
pub mod key {
    pub const LEFT: u32 = 1;
    pub const RIGHT: u32 = 2;
    pub const UP: u32 = 3;
    pub const DOWN: u32 = 4;
    pub const SPACE: u32 = 5;
    pub const ESCAPE: u32 = 6;
    pub const ENTER: u32 = 7;
    pub const W: u32 = 8;
    pub const A: u32 = 9;
    pub const S: u32 = 10;
    pub const D: u32 = 11;
    pub const BACKSPACE: u32 = 12;
}

/// Owns every view. Views refer to each other by `ViewId`.
#[derive(Default)]
pub struct ViewTree {
    views: Vec<View>,
    root: Option<ViewId>,
}

#[derive(Debug, PartialEq)]
pub enum TreeError {
    NoSuchView(ViewId),
    NoRoot,
    /// The view is not the kind the operation needs (for example, not a table).
    WrongKind(ViewId),
    /// The table has no row with that index.
    NoSuchRow(ViewId, usize),
    /// The row exists but is a section header, which cannot be selected.
    NotSelectable(ViewId, usize),
    /// Stack spacing must be finite and non-negative.
    InvalidStackSpacing,
    /// Layout constraint constants must be finite; dimensions cannot be negative.
    InvalidConstraint,
    /// Constraint target must be the parent or a sibling view with a compatible anchor.
    InvalidConstraintReference,
    /// Relative layout constraints contain a dependency cycle.
    ConstraintCycle,
    /// A canvas pixel buffer does not match its width and height (RGBA, 4 bytes per pixel).
    InvalidCanvas,
}

impl fmt::Display for TreeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TreeError::NoSuchView(id) => write!(f, "no view with id {}", id.0),
            TreeError::NoRoot => write!(f, "tree has no root view"),
            TreeError::WrongKind(id) => write!(f, "view {} is not the right kind for this", id.0),
            TreeError::NoSuchRow(id, row) => write!(f, "table {} has no row {}", id.0, row),
            TreeError::NotSelectable(id, row) => {
                write!(
                    f,
                    "table {} row {} is a header and cannot be selected",
                    id.0, row
                )
            }
            TreeError::InvalidStackSpacing => {
                write!(f, "stack spacing must be finite and non-negative")
            }
            TreeError::InvalidConstraint => write!(f, "invalid layout constraint"),
            TreeError::InvalidConstraintReference => {
                write!(f, "invalid layout constraint reference")
            }
            TreeError::ConstraintCycle => write!(f, "layout constraints contain a cycle"),
            TreeError::InvalidCanvas => write!(f, "canvas pixels must be width * height * 4 bytes"),
        }
    }
}

impl Error for TreeError {}

fn compatible_attributes(first: LayoutAttribute, second: LayoutAttribute) -> bool {
    match first {
        LayoutAttribute::Leading | LayoutAttribute::Trailing | LayoutAttribute::CenterX => {
            matches!(
                second,
                LayoutAttribute::Leading | LayoutAttribute::Trailing | LayoutAttribute::CenterX
            )
        }
        LayoutAttribute::Top | LayoutAttribute::Bottom | LayoutAttribute::CenterY => {
            matches!(
                second,
                LayoutAttribute::Top | LayoutAttribute::Bottom | LayoutAttribute::CenterY
            )
        }
        LayoutAttribute::Width => second == LayoutAttribute::Width,
        LayoutAttribute::Height => second == LayoutAttribute::Height,
    }
}

/// Approximate width of one character in the window's 18-point text, in points.
const LABEL_CHAR_WIDTH: f32 = 10.0;
/// Height of one line of label text, in points.
const LABEL_LINE_HEIGHT: f32 = 24.0;

/// Estimates how many lines a label needs at `width`. The renderer wraps with real font
/// metrics; this estimate keeps the layout from overlapping the lines below.
pub fn estimate_label_lines(text: &str, width: f32) -> usize {
    let chars_per_line = (width / LABEL_CHAR_WIDTH).floor().max(1.0) as usize;
    let mut lines = 0usize;
    let mut current = 0usize;
    for word in text.split_whitespace() {
        let len = word.chars().count();
        if current == 0 {
            current = len;
            lines = lines.max(1);
        } else if current + 1 + len <= chars_per_line {
            current += 1 + len;
        } else {
            lines += 1;
            current = len;
        }
    }
    lines.max(1)
}

fn default_height(kind: &ViewKind, width: f32) -> f32 {
    match kind {
        ViewKind::Container => 0.0,
        ViewKind::Label { text } => estimate_label_lines(text, width) as f32 * LABEL_LINE_HEIGHT,
        ViewKind::Button { .. } => 44.0,
        // Tables are sized by `layout` to fill the space left in their parent.
        ViewKind::Table { .. } => 0.0,
        ViewKind::Stack { .. } => 0.0,
        ViewKind::WebView { .. } => 0.0,
        // Canvases, like tables, are sized by `layout` to fill the space left in their parent.
        ViewKind::Canvas { .. } => 0.0,
    }
}

impl ViewTree {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn create(&mut self, kind: ViewKind) -> ViewId {
        let id = ViewId(self.views.len() as u32);
        self.views.push(View {
            id,
            kind,
            frame: Rect::default(),
            children: Vec::new(),
            parent: None,
            constraints: LayoutConstraints::default(),
            relative_constraints: Vec::new(),
            scroll_y: 0.0,
        });
        id
    }

    pub fn set_root(&mut self, id: ViewId) -> Result<(), TreeError> {
        self.get(id)?;
        self.root = Some(id);
        Ok(())
    }

    pub fn root(&self) -> Option<ViewId> {
        self.root
    }

    pub fn get(&self, id: ViewId) -> Result<&View, TreeError> {
        self.views
            .get(id.0 as usize)
            .ok_or(TreeError::NoSuchView(id))
    }

    fn get_mut(&mut self, id: ViewId) -> Result<&mut View, TreeError> {
        self.views
            .get_mut(id.0 as usize)
            .ok_or(TreeError::NoSuchView(id))
    }

    /// Adds `child` under `parent`, detaching it from any previous parent.
    pub fn add_subview(&mut self, parent: ViewId, child: ViewId) -> Result<(), TreeError> {
        self.get(parent)?;
        self.get(child)?;
        if let Some(old) = self.get(child)?.parent {
            self.get_mut(old)?.children.retain(|c| *c != child);
        }
        self.get_mut(child)?.parent = Some(parent);
        self.get_mut(parent)?.children.push(child);
        Ok(())
    }

    pub fn set_frame(&mut self, id: ViewId, frame: Rect) -> Result<(), TreeError> {
        self.get_mut(id)?.frame = frame;
        Ok(())
    }

    pub fn set_text(&mut self, id: ViewId, text: &str) -> Result<(), TreeError> {
        match &mut self.get_mut(id)?.kind {
            ViewKind::Label { text: t } => *t = text.to_string(),
            ViewKind::Button { title } => *title = text.to_string(),
            ViewKind::Container
            | ViewKind::Table { .. }
            | ViewKind::Stack { .. }
            | ViewKind::WebView { .. }
            | ViewKind::Canvas { .. } => {}
        }
        Ok(())
    }

    /// Replaces a canvas's pixels. `pixels` must hold `width * height * 4` RGBA bytes.
    pub fn set_canvas_pixels(
        &mut self,
        id: ViewId,
        width: u32,
        height: u32,
        pixels: Vec<u8>,
    ) -> Result<(), TreeError> {
        let expected = width as usize * height as usize * 4;
        if pixels.len() != expected || width == 0 || height == 0 {
            return Err(TreeError::InvalidCanvas);
        }
        match &mut self.get_mut(id)?.kind {
            ViewKind::Canvas {
                width: w,
                height: h,
                pixels: current,
            } => {
                *w = width;
                *h = height;
                *current = pixels;
                Ok(())
            }
            _ => Err(TreeError::WrongKind(id)),
        }
    }

    pub fn set_webview_page(&mut self, id: ViewId, page: WebPage) -> Result<(), TreeError> {
        match &mut self.get_mut(id)?.kind {
            ViewKind::WebView { page: current } => {
                *current = page;
                Ok(())
            }
            _ => Err(TreeError::WrongKind(id)),
        }
    }

    pub fn set_stack_config(
        &mut self,
        id: ViewId,
        axis: StackAxis,
        spacing: f32,
    ) -> Result<(), TreeError> {
        if !spacing.is_finite() || spacing < 0.0 {
            return Err(TreeError::InvalidStackSpacing);
        }
        match &mut self.get_mut(id)?.kind {
            ViewKind::Stack {
                axis: current_axis,
                spacing: current_spacing,
            } => {
                *current_axis = axis;
                *current_spacing = spacing;
                Ok(())
            }
            _ => Err(TreeError::WrongKind(id)),
        }
    }

    pub fn set_constraint(
        &mut self,
        id: ViewId,
        attribute: LayoutAttribute,
        constant: f32,
    ) -> Result<(), TreeError> {
        if !constant.is_finite()
            || (matches!(attribute, LayoutAttribute::Width | LayoutAttribute::Height)
                && constant < 0.0)
        {
            return Err(TreeError::InvalidConstraint);
        }
        let constraints = &mut self.get_mut(id)?.constraints;
        match attribute {
            LayoutAttribute::Leading => constraints.leading = Some(constant),
            LayoutAttribute::Trailing => constraints.trailing = Some(constant),
            LayoutAttribute::Top => constraints.top = Some(constant),
            LayoutAttribute::Bottom => constraints.bottom = Some(constant),
            LayoutAttribute::CenterX => constraints.center_x = Some(constant),
            LayoutAttribute::CenterY => constraints.center_y = Some(constant),
            LayoutAttribute::Width => constraints.width = Some(constant),
            LayoutAttribute::Height => constraints.height = Some(constant),
        }
        Ok(())
    }

    pub fn set_relative_constraint(
        &mut self,
        id: ViewId,
        attribute: LayoutAttribute,
        related_view: ViewId,
        related_attribute: LayoutAttribute,
        constant: f32,
    ) -> Result<(), TreeError> {
        if !constant.is_finite() || !compatible_attributes(attribute, related_attribute) {
            return Err(TreeError::InvalidConstraint);
        }
        let parent = self
            .get(id)?
            .parent
            .ok_or(TreeError::InvalidConstraintReference)?;
        let related = self.get(related_view)?;
        if related_view != parent && related.parent != Some(parent) {
            return Err(TreeError::InvalidConstraintReference);
        }
        if related_view == id {
            return Err(TreeError::InvalidConstraintReference);
        }
        let constraints = &mut self.get_mut(id)?.relative_constraints;
        if let Some(existing) = constraints
            .iter_mut()
            .find(|constraint| constraint.attribute == attribute)
        {
            *existing = RelativeConstraint {
                attribute,
                related_view,
                related_attribute,
                constant,
            };
        } else {
            constraints.push(RelativeConstraint {
                attribute,
                related_view,
                related_attribute,
                constant,
            });
        }
        Ok(())
    }

    /// Removes every row from a table, clears the selection, and scrolls to the top.
    pub fn clear_table_rows(&mut self, id: ViewId) -> Result<(), TreeError> {
        let view = self.get_mut(id)?;
        match &mut view.kind {
            ViewKind::Table { rows, selected } => {
                rows.clear();
                *selected = None;
            }
            _ => return Err(TreeError::WrongKind(id)),
        }
        view.scroll_y = 0.0;
        Ok(())
    }

    /// Adds a row to the end of a table.
    pub fn append_table_row(&mut self, id: ViewId, row: TableRow) -> Result<(), TreeError> {
        match &mut self.get_mut(id)?.kind {
            ViewKind::Table { rows, .. } => {
                rows.push(row);
                Ok(())
            }
            _ => Err(TreeError::WrongKind(id)),
        }
    }

    /// Marks one row as selected. Section headers cannot be selected.
    pub fn select_row(&mut self, id: ViewId, row: usize) -> Result<(), TreeError> {
        match &mut self.get_mut(id)?.kind {
            ViewKind::Table { rows, selected } => {
                let Some(target) = rows.get(row) else {
                    return Err(TreeError::NoSuchRow(id, row));
                };
                if target.is_header {
                    return Err(TreeError::NotSelectable(id, row));
                }
                *selected = Some(row);
                Ok(())
            }
            _ => Err(TreeError::WrongKind(id)),
        }
    }

    /// Scrolls a table by `dy` points (positive moves the content up), clamped to its content.
    pub fn scroll_by(&mut self, id: ViewId, dy: f32) -> Result<(), TreeError> {
        let view = self.get_mut(id)?;
        let content = match &view.kind {
            ViewKind::Table { rows, .. } => rows.len() as f32 * TABLE_ROW_HEIGHT,
            _ => return Err(TreeError::WrongKind(id)),
        };
        let max = (content - view.frame.height).max(0.0);
        view.scroll_y = (view.scroll_y + dy).clamp(0.0, max);
        Ok(())
    }

    /// Returns the row of table `id` under vertical position `y`, taking scrolling into account.
    pub fn table_row_at(&self, id: ViewId, y: f32) -> Option<usize> {
        let view = self.get(id).ok()?;
        let ViewKind::Table { rows, .. } = &view.kind else {
            return None;
        };
        let offset = y - view.frame.y + view.scroll_y;
        if offset < 0.0 {
            return None;
        }
        let row = (offset / TABLE_ROW_HEIGHT) as usize;
        (row < rows.len()).then_some(row)
    }

    /// Returns the topmost view containing (x, y), or None.
    /// Children are drawn after their parent, so later siblings win.
    pub fn hit_test(&self, x: f32, y: f32) -> Option<ViewId> {
        let root = self.root?;
        self.hit_in(root, x, y)
    }

    fn hit_in(&self, id: ViewId, x: f32, y: f32) -> Option<ViewId> {
        let view = self.get(id).ok()?;
        let f = view.frame;
        let inside = x >= f.x && x < f.x + f.width && y >= f.y && y < f.y + f.height;
        if !inside {
            return None;
        }
        for child in view.children.iter().rev() {
            if let Some(hit) = self.hit_in(*child, x, y) {
                return Some(hit);
            }
        }
        Some(id)
    }

    /// Handles a pointer release at (x, y). Returns the event to deliver, if any.
    pub fn pointer_up(&mut self, x: f32, y: f32) -> Option<Event> {
        let id = self.hit_test(x, y)?;
        let kind = self.get(id).ok()?.kind.clone();
        match kind {
            ViewKind::Button { .. } => Some(Event::Tap(id)),
            ViewKind::Table { .. } => {
                let row = self.table_row_at(id, y)?;
                // Taps on section headers and empty space do nothing.
                self.select_row(id, row).ok()?;
                Some(Event::Select { view: id, row })
            }
            ViewKind::Container
            | ViewKind::Label { .. }
            | ViewKind::Stack { .. }
            | ViewKind::WebView { .. }
            | ViewKind::Canvas { .. } => None,
        }
    }

    /// Handles a scroll-wheel step at (x, y). Returns true if a table scrolled.
    pub fn scroll_at(&mut self, x: f32, y: f32, dy: f32) -> bool {
        let Some(id) = self.hit_test(x, y) else {
            return false;
        };
        let is_table = matches!(self.get(id).map(|v| &v.kind), Ok(ViewKind::Table { .. }));
        is_table && self.scroll_by(id, dy).is_ok()
    }

    /// Lays out ordinary containers vertically and stack views along their configured axis.
    /// Tables fill remaining vertical space in their parent.
    pub fn layout(&mut self, bounds: Rect) -> Result<(), TreeError> {
        let root = self.root.ok_or(TreeError::NoRoot)?;
        self.set_frame(root, bounds)?;
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            let view = self.get(id)?.clone();
            match view.kind {
                ViewKind::Stack {
                    axis: StackAxis::Horizontal,
                    spacing,
                } => {
                    let count = view.children.len();
                    if count == 0 {
                        continue;
                    }
                    let gaps = spacing * count.saturating_sub(1) as f32;
                    let child_width = ((view.frame.width - gaps) / count as f32).max(0.0);
                    for (index, child) in view.children.iter().enumerate() {
                        self.set_frame(
                            *child,
                            Rect {
                                x: view.frame.x + index as f32 * (child_width + spacing),
                                y: view.frame.y,
                                width: child_width,
                                height: view.frame.height,
                            },
                        )?;
                        stack.push(*child);
                    }
                    self.apply_relative_constraints(&view)?;
                }
                ViewKind::Stack {
                    axis: StackAxis::Vertical,
                    spacing,
                } => {
                    self.layout_vertical_children(&view, spacing, &mut stack)?;
                    self.apply_relative_constraints(&view)?;
                }
                _ => {
                    self.layout_vertical_children(&view, 0.0, &mut stack)?;
                    self.apply_relative_constraints(&view)?;
                }
            }
        }
        Ok(())
    }

    fn apply_relative_constraints(&mut self, parent: &View) -> Result<(), TreeError> {
        let mut pending = Vec::new();
        let mut resolved: Vec<ViewId> = parent
            .children
            .iter()
            .copied()
            .filter(|child| self.views[child.0 as usize].relative_constraints.is_empty())
            .collect();
        for child in &parent.children {
            if !self.views[child.0 as usize].relative_constraints.is_empty() {
                pending.push(*child);
            }
        }
        while !pending.is_empty() {
            let before = pending.len();
            let mut index = 0;
            while index < pending.len() {
                let child = pending[index];
                let dependencies_resolved = self.views[child.0 as usize]
                    .relative_constraints
                    .iter()
                    .all(|constraint| {
                        constraint.related_view == parent.id
                            || resolved.contains(&constraint.related_view)
                    });
                if dependencies_resolved {
                    self.solve_relative_constraints(child)?;
                    resolved.push(child);
                    pending.remove(index);
                } else {
                    index += 1;
                }
            }
            if pending.len() == before {
                return Err(TreeError::ConstraintCycle);
            }
        }
        Ok(())
    }

    fn solve_relative_constraints(&mut self, id: ViewId) -> Result<(), TreeError> {
        let constraints = self.get(id)?.relative_constraints.clone();
        let mut frame = self.get(id)?.frame;
        let relation_value =
            |constraint: &RelativeConstraint, tree: &Self| -> Result<f32, TreeError> {
                let target = tree.get(constraint.related_view)?.frame;
                let value = match constraint.related_attribute {
                    LayoutAttribute::Leading => target.x,
                    LayoutAttribute::Trailing => target.x + target.width,
                    LayoutAttribute::Top => target.y,
                    LayoutAttribute::Bottom => target.y + target.height,
                    LayoutAttribute::CenterX => target.x + target.width / 2.0,
                    LayoutAttribute::CenterY => target.y + target.height / 2.0,
                    LayoutAttribute::Width => target.width,
                    LayoutAttribute::Height => target.height,
                };
                Ok(value + constraint.constant)
            };
        let relation = |attribute: LayoutAttribute| {
            constraints
                .iter()
                .find(|constraint| constraint.attribute == attribute)
        };

        if let Some(constraint) = relation(LayoutAttribute::Width) {
            frame.width = relation_value(constraint, self)?.max(0.0);
        } else if let (Some(leading), Some(trailing)) = (
            relation(LayoutAttribute::Leading),
            relation(LayoutAttribute::Trailing),
        ) {
            frame.width =
                (relation_value(trailing, self)? - relation_value(leading, self)?).max(0.0);
        }
        if let Some(constraint) = relation(LayoutAttribute::Height) {
            frame.height = relation_value(constraint, self)?.max(0.0);
        } else if let (Some(top), Some(bottom)) = (
            relation(LayoutAttribute::Top),
            relation(LayoutAttribute::Bottom),
        ) {
            frame.height = (relation_value(bottom, self)? - relation_value(top, self)?).max(0.0);
        }

        if let Some(constraint) = relation(LayoutAttribute::Leading) {
            frame.x = relation_value(constraint, self)?;
        } else if let Some(constraint) = relation(LayoutAttribute::Trailing) {
            frame.x = relation_value(constraint, self)? - frame.width;
        } else if let Some(constraint) = relation(LayoutAttribute::CenterX) {
            frame.x = relation_value(constraint, self)? - frame.width / 2.0;
        }
        if let Some(constraint) = relation(LayoutAttribute::Top) {
            frame.y = relation_value(constraint, self)?;
        } else if let Some(constraint) = relation(LayoutAttribute::Bottom) {
            frame.y = relation_value(constraint, self)? - frame.height;
        } else if let Some(constraint) = relation(LayoutAttribute::CenterY) {
            frame.y = relation_value(constraint, self)? - frame.height / 2.0;
        }
        self.set_frame(id, frame)
    }

    fn layout_vertical_children(
        &mut self,
        parent: &View,
        spacing: f32,
        pending: &mut Vec<ViewId>,
    ) -> Result<(), TreeError> {
        let count = parent.children.len();
        if count == 0 {
            return Ok(());
        }
        let gaps = spacing * count.saturating_sub(1) as f32;
        let mut fixed_height = 0.0;
        let mut flexible_tables = 0usize;
        for child in &parent.children {
            if self.contains_table(*child)? {
                flexible_tables += 1;
            }
            fixed_height += self.constrained_height(*child, parent.frame.height)?;
        }
        let flexible_height =
            ((parent.frame.height - gaps - fixed_height).max(0.0)) / flexible_tables.max(1) as f32;
        let mut y = parent.frame.y;
        for child in &parent.children {
            let intrinsic_height = self.constrained_height(*child, parent.frame.height)?;
            let height = intrinsic_height
                + if self.contains_table(*child)? {
                    flexible_height
                } else {
                    0.0
                };
            let constraints = self.get(*child)?.constraints;
            let width = constraints
                .width
                .or_else(|| {
                    constraints
                        .leading
                        .zip(constraints.trailing)
                        .map(|(leading, trailing)| {
                            (parent.frame.width + trailing - leading).max(0.0)
                        })
                })
                .unwrap_or(parent.frame.width);
            let x = constraints
                .leading
                .map(|leading| parent.frame.x + leading)
                .or_else(|| {
                    constraints
                        .trailing
                        .map(|trailing| parent.frame.x + parent.frame.width + trailing - width)
                })
                .or_else(|| {
                    constraints
                        .center_x
                        .map(|center| parent.frame.x + (parent.frame.width - width) / 2.0 + center)
                })
                .unwrap_or(parent.frame.x);
            let height = constraints
                .height
                .or_else(|| {
                    constraints
                        .top
                        .zip(constraints.bottom)
                        .map(|(top, bottom)| (parent.frame.height + bottom - top).max(0.0))
                })
                .unwrap_or(height);
            let child_y = constraints
                .top
                .map(|top| parent.frame.y + top)
                .or_else(|| {
                    constraints
                        .bottom
                        .map(|bottom| parent.frame.y + parent.frame.height + bottom - height)
                })
                .or_else(|| {
                    constraints.center_y.map(|center| {
                        parent.frame.y + (parent.frame.height - height) / 2.0 + center
                    })
                })
                .unwrap_or(y);
            self.set_frame(
                *child,
                Rect {
                    x,
                    y: child_y,
                    width,
                    height,
                },
            )?;
            y += height + spacing;
            pending.push(*child);
        }
        Ok(())
    }

    fn constrained_height(&self, id: ViewId, parent_height: f32) -> Result<f32, TreeError> {
        let view = self.get(id)?;
        let c = view.constraints;
        Ok(c.height
            .or_else(|| {
                c.top
                    .zip(c.bottom)
                    .map(|(top, bottom)| (parent_height + bottom - top).max(0.0))
            })
            .unwrap_or(self.intrinsic_height(id)?))
    }

    fn contains_table(&self, id: ViewId) -> Result<bool, TreeError> {
        let view = self.get(id)?;
        if matches!(&view.kind, ViewKind::Table { .. } | ViewKind::Canvas { .. }) {
            return Ok(true);
        }
        for child in &view.children {
            if self.contains_table(*child)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn intrinsic_height(&self, id: ViewId) -> Result<f32, TreeError> {
        let view = self.get(id)?;
        let height = match &view.kind {
            ViewKind::Container => {
                let mut total = 0.0;
                for child in &view.children {
                    total += self.intrinsic_height(*child)?;
                }
                total
            }
            ViewKind::Stack {
                axis: StackAxis::Vertical,
                spacing,
            } => {
                let children = view.children.len();
                view.children
                    .iter()
                    .try_fold(spacing * children.saturating_sub(1) as f32, |sum, child| {
                        Ok::<_, TreeError>(sum + self.intrinsic_height(*child)?)
                    })?
            }
            ViewKind::Stack {
                axis: StackAxis::Horizontal,
                ..
            } => {
                let mut max_height: f32 = 0.0;
                for child in &view.children {
                    max_height = max_height.max(self.intrinsic_height(*child)?);
                }
                max_height
            }
            kind => default_height(kind, view.frame.width),
        };
        Ok(height)
    }

    /// Depth-first walk, calling `f` with each view and its depth.
    pub fn walk<F: FnMut(&View, usize)>(&self, mut f: F) -> Result<(), TreeError> {
        let Some(root) = self.root else {
            return Ok(());
        };
        let mut stack = vec![(root, 0usize)];
        while let Some((id, depth)) = stack.pop() {
            let view = self.get(id)?;
            f(view, depth);
            for child in view.children.iter().rev() {
                stack.push((*child, depth + 1));
            }
        }
        Ok(())
    }
}

/// Anything that can draw a view tree: SDL2, a terminal, a test recorder.
pub trait Backend {
    fn present(&mut self, tree: &ViewTree) -> Result<(), Box<dyn Error>>;

    /// Reads pending input and returns the events it produced. A backend translates
    /// raw input into calls such as `pointer_up` and `scroll_at`.
    fn poll_events(&mut self, _tree: &mut ViewTree) -> Vec<Event> {
        Vec::new()
    }
}

/// Backend that prints the tree as text. Used for tests and headless runs.
#[derive(Default)]
pub struct TextBackend {
    pub output: String,
}

impl Backend for TextBackend {
    fn present(&mut self, tree: &ViewTree) -> Result<(), Box<dyn Error>> {
        self.output.clear();
        tree.walk(|view, depth| {
            let indent = "  ".repeat(depth);
            let label = match &view.kind {
                ViewKind::Container => "View".to_string(),
                ViewKind::Label { text } => format!("Label {:?}", text),
                ViewKind::Button { title } => format!("Button {:?}", title),
                ViewKind::Stack { axis, spacing } => format!("Stack {axis:?}, spacing {spacing}"),
                ViewKind::Canvas { width, height, .. } => format!("Canvas {width}x{height}"),
                ViewKind::WebView { page } => match page {
                    WebPage::Blank => "WebView blank".to_string(),
                    WebPage::Url(url) => format!("WebView {url:?}"),
                    WebPage::Html { .. } => "WebView HTML".to_string(),
                },
                ViewKind::Table { rows, selected } => {
                    let headers = rows.iter().filter(|r| r.is_header).count();
                    match selected {
                        Some(sel) => format!(
                            "Table {} rows, {} headers, selected {}",
                            rows.len(),
                            headers,
                            sel
                        ),
                        None => format!("Table {} rows, {} headers", rows.len(), headers),
                    }
                }
            };
            let f = view.frame;
            self.output.push_str(&format!(
                "{indent}{label} @ ({:.0},{:.0}) {:.0}x{:.0}\n",
                f.x, f.y, f.width, f.height
            ));
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen() -> Rect {
        Rect {
            x: 0.0,
            y: 0.0,
            width: 320.0,
            height: 568.0,
        }
    }

    fn plain(title: &str) -> TableRow {
        TableRow {
            title: title.into(),
            ..TableRow::default()
        }
    }

    fn header(title: &str) -> TableRow {
        TableRow {
            title: title.into(),
            is_header: true,
            ..TableRow::default()
        }
    }

    /// Creates a table with `n` plain rows named "row 0", "row 1", and so on.
    fn table(tree: &mut ViewTree, n: usize) -> ViewId {
        let rows = (0..n).map(|i| plain(&format!("row {i}"))).collect();
        tree.create(ViewKind::Table {
            rows,
            selected: None,
        })
    }

    #[test]
    fn layout_stacks_children_vertically() {
        let mut tree = ViewTree::new();
        let root = tree.create(ViewKind::Container);
        let label = tree.create(ViewKind::Label { text: "Hi".into() });
        let button = tree.create(ViewKind::Button {
            title: "Tap".into(),
        });
        tree.add_subview(root, label).unwrap();
        tree.add_subview(root, button).unwrap();
        tree.set_root(root).unwrap();
        tree.layout(screen()).unwrap();

        assert_eq!(tree.get(label).unwrap().frame.y, 0.0);
        assert_eq!(tree.get(button).unwrap().frame.y, 24.0);
        assert_eq!(tree.get(button).unwrap().frame.height, 44.0);
    }

    #[test]
    fn vertical_stack_applies_spacing_and_intrinsic_heights() {
        let mut tree = ViewTree::new();
        let root = tree.create(ViewKind::Stack {
            axis: StackAxis::Vertical,
            spacing: 8.0,
        });
        let first = tree.create(ViewKind::Label {
            text: "First".into(),
        });
        let second = tree.create(ViewKind::Button {
            title: "Second".into(),
        });
        tree.add_subview(root, first).unwrap();
        tree.add_subview(root, second).unwrap();
        tree.set_root(root).unwrap();
        tree.layout(screen()).unwrap();

        assert_eq!(
            tree.get(first).unwrap().frame,
            Rect {
                x: 0.0,
                y: 0.0,
                width: 320.0,
                height: 24.0
            }
        );
        assert_eq!(
            tree.get(second).unwrap().frame,
            Rect {
                x: 0.0,
                y: 32.0,
                width: 320.0,
                height: 44.0
            }
        );
    }

    #[test]
    fn horizontal_stack_divides_width_and_applies_spacing() {
        let mut tree = ViewTree::new();
        let root = tree.create(ViewKind::Stack {
            axis: StackAxis::Horizontal,
            spacing: 12.0,
        });
        let first = tree.create(ViewKind::Label {
            text: "First".into(),
        });
        let second = tree.create(ViewKind::Button {
            title: "Second".into(),
        });
        tree.add_subview(root, first).unwrap();
        tree.add_subview(root, second).unwrap();
        tree.set_root(root).unwrap();
        tree.layout(screen()).unwrap();

        assert_eq!(
            tree.get(first).unwrap().frame,
            Rect {
                x: 0.0,
                y: 0.0,
                width: 154.0,
                height: 568.0
            }
        );
        assert_eq!(
            tree.get(second).unwrap().frame,
            Rect {
                x: 166.0,
                y: 0.0,
                width: 154.0,
                height: 568.0
            }
        );
    }

    #[test]
    fn nested_table_fills_remaining_height_inside_stack() {
        let mut tree = ViewTree::new();
        let root = tree.create(ViewKind::Container);
        let stack = tree.create(ViewKind::Stack {
            axis: StackAxis::Vertical,
            spacing: 4.0,
        });
        let label = tree.create(ViewKind::Label {
            text: "Items".into(),
        });
        let list = table(&mut tree, 10);
        tree.add_subview(root, stack).unwrap();
        tree.add_subview(stack, label).unwrap();
        tree.add_subview(stack, list).unwrap();
        tree.set_root(root).unwrap();
        tree.layout(screen()).unwrap();

        assert_eq!(tree.get(stack).unwrap().frame.height, 568.0);
        assert_eq!(tree.get(label).unwrap().frame.height, 24.0);
        assert_eq!(tree.get(list).unwrap().frame.y, 28.0);
        assert_eq!(tree.get(list).unwrap().frame.height, 540.0);
    }

    #[test]
    fn edge_constraints_size_and_position_a_view() {
        let mut tree = ViewTree::new();
        let root = tree.create(ViewKind::Container);
        let button = tree.create(ViewKind::Button {
            title: "Save".into(),
        });
        tree.add_subview(root, button).unwrap();
        tree.set_constraint(button, LayoutAttribute::Leading, 16.0)
            .unwrap();
        tree.set_constraint(button, LayoutAttribute::Trailing, -16.0)
            .unwrap();
        tree.set_constraint(button, LayoutAttribute::Top, 12.0)
            .unwrap();
        tree.set_constraint(button, LayoutAttribute::Height, 40.0)
            .unwrap();
        tree.set_root(root).unwrap();
        tree.layout(screen()).unwrap();

        assert_eq!(
            tree.get(button).unwrap().frame,
            Rect {
                x: 16.0,
                y: 12.0,
                width: 288.0,
                height: 40.0,
            }
        );
    }

    #[test]
    fn center_constraints_offset_a_fixed_size_view() {
        let mut tree = ViewTree::new();
        let root = tree.create(ViewKind::Container);
        let label = tree.create(ViewKind::Label {
            text: "Centered".into(),
        });
        tree.add_subview(root, label).unwrap();
        tree.set_constraint(label, LayoutAttribute::CenterX, 12.0)
            .unwrap();
        tree.set_constraint(label, LayoutAttribute::CenterY, -6.0)
            .unwrap();
        tree.set_constraint(label, LayoutAttribute::Width, 80.0)
            .unwrap();
        tree.set_constraint(label, LayoutAttribute::Height, 30.0)
            .unwrap();
        tree.set_root(root).unwrap();
        tree.layout(screen()).unwrap();

        assert_eq!(
            tree.get(label).unwrap().frame,
            Rect {
                x: 132.0,
                y: 263.0,
                width: 80.0,
                height: 30.0,
            }
        );
    }

    #[test]
    fn sibling_constraints_position_a_view_after_another() {
        let mut tree = ViewTree::new();
        let root = tree.create(ViewKind::Container);
        let label = tree.create(ViewKind::Label {
            text: "Name".into(),
        });
        let button = tree.create(ViewKind::Button {
            title: "Save".into(),
        });
        tree.add_subview(root, label).unwrap();
        tree.add_subview(root, button).unwrap();
        tree.set_constraint(label, LayoutAttribute::Top, 12.0)
            .unwrap();
        tree.set_constraint(button, LayoutAttribute::Leading, 16.0)
            .unwrap();
        tree.set_constraint(button, LayoutAttribute::Width, 100.0)
            .unwrap();
        tree.set_constraint(button, LayoutAttribute::Height, 44.0)
            .unwrap();
        tree.set_relative_constraint(
            button,
            LayoutAttribute::Top,
            label,
            LayoutAttribute::Bottom,
            8.0,
        )
        .unwrap();
        tree.set_root(root).unwrap();
        tree.layout(screen()).unwrap();

        assert_eq!(tree.get(label).unwrap().frame.y, 12.0);
        assert_eq!(tree.get(button).unwrap().frame.x, 16.0);
        assert_eq!(tree.get(button).unwrap().frame.y, 44.0);
    }

    #[test]
    fn sibling_constraint_cycles_are_rejected() {
        let mut tree = ViewTree::new();
        let root = tree.create(ViewKind::Container);
        let first = tree.create(ViewKind::Label {
            text: "First".into(),
        });
        let second = tree.create(ViewKind::Label {
            text: "Second".into(),
        });
        tree.add_subview(root, first).unwrap();
        tree.add_subview(root, second).unwrap();
        tree.set_relative_constraint(
            first,
            LayoutAttribute::Top,
            second,
            LayoutAttribute::Bottom,
            8.0,
        )
        .unwrap();
        tree.set_relative_constraint(
            second,
            LayoutAttribute::Top,
            first,
            LayoutAttribute::Bottom,
            8.0,
        )
        .unwrap();
        tree.set_root(root).unwrap();

        assert_eq!(tree.layout(screen()), Err(TreeError::ConstraintCycle));
    }

    #[test]
    fn constraints_reject_non_finite_values_and_negative_dimensions() {
        let mut tree = ViewTree::new();
        let view = tree.create(ViewKind::Container);
        assert_eq!(
            tree.set_constraint(view, LayoutAttribute::Leading, f32::INFINITY),
            Err(TreeError::InvalidConstraint)
        );
        assert_eq!(
            tree.set_constraint(view, LayoutAttribute::Width, -1.0),
            Err(TreeError::InvalidConstraint)
        );
    }

    #[test]
    fn stack_configuration_rejects_invalid_spacing() {
        let mut tree = ViewTree::new();
        let stack = tree.create(ViewKind::Stack {
            axis: StackAxis::Vertical,
            spacing: 0.0,
        });
        assert_eq!(
            tree.set_stack_config(stack, StackAxis::Vertical, f32::NAN),
            Err(TreeError::InvalidStackSpacing)
        );
        assert_eq!(
            tree.set_stack_config(stack, StackAxis::Vertical, -1.0),
            Err(TreeError::InvalidStackSpacing)
        );
    }

    #[test]
    fn reparenting_removes_from_old_parent() {
        let mut tree = ViewTree::new();
        let a = tree.create(ViewKind::Container);
        let b = tree.create(ViewKind::Container);
        let c = tree.create(ViewKind::Label { text: "x".into() });
        tree.add_subview(a, c).unwrap();
        tree.add_subview(b, c).unwrap();
        assert!(tree.get(a).unwrap().children.is_empty());
        assert_eq!(tree.get(b).unwrap().children, vec![c]);
    }

    #[test]
    fn hit_test_finds_button_under_point() {
        let mut tree = ViewTree::new();
        let root = tree.create(ViewKind::Container);
        let label = tree.create(ViewKind::Label { text: "Hi".into() });
        let button = tree.create(ViewKind::Button {
            title: "Tap".into(),
        });
        tree.add_subview(root, label).unwrap();
        tree.add_subview(root, button).unwrap();
        tree.set_root(root).unwrap();
        tree.layout(screen()).unwrap();

        // Button spans y in [24, 68).
        assert_eq!(tree.hit_test(10.0, 30.0), Some(button));
        assert_eq!(tree.hit_test(10.0, 5.0), Some(label));
        assert_eq!(tree.hit_test(10.0, 500.0), Some(root));
        assert_eq!(tree.hit_test(-5.0, 30.0), None);
    }

    #[test]
    fn table_fills_the_space_below_its_siblings() {
        let mut tree = ViewTree::new();
        let root = tree.create(ViewKind::Container);
        let label = tree.create(ViewKind::Label {
            text: "Header".into(),
        });
        let list = table(&mut tree, 50);
        tree.add_subview(root, label).unwrap();
        tree.add_subview(root, list).unwrap();
        tree.set_root(root).unwrap();
        tree.layout(screen()).unwrap();

        // The label takes 24 points; the table takes the remaining 544, with no row cap.
        assert_eq!(tree.get(list).unwrap().frame.y, 24.0);
        assert_eq!(tree.get(list).unwrap().frame.height, 568.0 - 24.0);
    }

    #[test]
    fn tapping_a_table_row_selects_it() {
        let mut tree = ViewTree::new();
        let list = table(&mut tree, 3);
        tree.set_root(list).unwrap();
        tree.layout(screen()).unwrap();

        // Row 1 spans y in [44, 88).
        let event = tree.pointer_up(50.0, 50.0);
        assert_eq!(event, Some(Event::Select { view: list, row: 1 }));
        match &tree.get(list).unwrap().kind {
            ViewKind::Table { selected, .. } => assert_eq!(*selected, Some(1)),
            other => panic!("expected table, got {other:?}"),
        }
    }

    #[test]
    fn tapping_below_the_last_row_selects_nothing() {
        let mut tree = ViewTree::new();
        // The table fills the screen, but only two rows exist, so y=100 is empty space.
        let list = table(&mut tree, 2);
        tree.set_root(list).unwrap();
        tree.layout(screen()).unwrap();
        assert_eq!(tree.pointer_up(10.0, 100.0), None);
    }

    #[test]
    fn scrolling_clamps_and_shifts_row_hit_testing() {
        let mut tree = ViewTree::new();
        let root = tree.create(ViewKind::Container);
        let list = table(&mut tree, 20);
        tree.add_subview(root, list).unwrap();
        tree.set_root(root).unwrap();
        tree.layout(screen()).unwrap();

        tree.scroll_by(list, 10_000.0).unwrap();
        // 20 rows * 44 = 880 content, visible 568, so max scroll is 312.
        assert_eq!(tree.get(list).unwrap().scroll_y, 312.0);

        // At y=10 after scrolling 312, the offset is 322, which is row 7.
        assert_eq!(tree.table_row_at(list, 10.0), Some(7));

        tree.scroll_by(list, -10_000.0).unwrap();
        assert_eq!(tree.get(list).unwrap().scroll_y, 0.0);
        assert_eq!(tree.table_row_at(list, 10.0), Some(0));
    }

    #[test]
    fn clearing_rows_resets_selection_and_scroll() {
        let mut tree = ViewTree::new();
        let list = table(&mut tree, 30);
        tree.set_root(list).unwrap();
        tree.layout(screen()).unwrap();
        tree.select_row(list, 3).unwrap();
        tree.scroll_by(list, 100.0).unwrap();

        tree.clear_table_rows(list).unwrap();
        let view = tree.get(list).unwrap();
        assert_eq!(view.scroll_y, 0.0);
        assert!(matches!(&view.kind, ViewKind::Table { rows, selected: None } if rows.is_empty()));
    }

    #[test]
    fn appended_rows_keep_their_details() {
        let mut tree = ViewTree::new();
        let list = tree.create(ViewKind::Table {
            rows: Vec::new(),
            selected: None,
        });
        tree.append_table_row(list, header("Fruits")).unwrap();
        tree.append_table_row(
            list,
            TableRow {
                title: "Apple".into(),
                detail: "red".into(),
                is_header: false,
                accessory: Accessory::Checkmark,
            },
        )
        .unwrap();

        match &tree.get(list).unwrap().kind {
            ViewKind::Table { rows, .. } => {
                assert_eq!(rows.len(), 2);
                assert!(rows[0].is_header);
                assert_eq!(rows[1].detail, "red");
                assert_eq!(rows[1].accessory, Accessory::Checkmark);
            }
            other => panic!("expected table, got {other:?}"),
        }
    }

    #[test]
    fn headers_cannot_be_selected_or_tapped() {
        let mut tree = ViewTree::new();
        let list = tree.create(ViewKind::Table {
            rows: Vec::new(),
            selected: None,
        });
        tree.append_table_row(list, header("Fruits")).unwrap();
        tree.append_table_row(list, plain("Apple")).unwrap();
        tree.append_table_row(list, plain("Banana")).unwrap();
        tree.set_root(list).unwrap();
        tree.layout(screen()).unwrap();

        // Row 0 (the header) spans y in [0, 44): tapping it selects nothing.
        assert_eq!(tree.pointer_up(10.0, 10.0), None);
        assert_eq!(
            tree.select_row(list, 0),
            Err(TreeError::NotSelectable(list, 0))
        );

        // Row 1 is an ordinary row.
        assert_eq!(
            tree.pointer_up(10.0, 50.0),
            Some(Event::Select { view: list, row: 1 })
        );
    }

    #[test]
    fn table_operations_reject_other_kinds() {
        let mut tree = ViewTree::new();
        let label = tree.create(ViewKind::Label { text: "x".into() });
        assert_eq!(
            tree.clear_table_rows(label),
            Err(TreeError::WrongKind(label))
        );
        assert_eq!(
            tree.append_table_row(label, plain("a")),
            Err(TreeError::WrongKind(label))
        );
        assert_eq!(tree.scroll_by(label, 1.0), Err(TreeError::WrongKind(label)));
    }

    #[test]
    fn canvas_fills_remaining_height_and_checks_pixel_size() {
        let mut tree = ViewTree::new();
        let root = tree.create(ViewKind::Container);
        let label = tree.create(ViewKind::Label {
            text: "Score".into(),
        });
        let canvas = tree.create(ViewKind::Canvas {
            width: 0,
            height: 0,
            pixels: Vec::new(),
        });
        tree.add_subview(root, label).unwrap();
        tree.add_subview(root, canvas).unwrap();
        tree.set_root(root).unwrap();
        tree.layout(screen()).unwrap();
        assert_eq!(tree.get(canvas).unwrap().frame.y, 24.0);
        assert_eq!(tree.get(canvas).unwrap().frame.height, 568.0 - 24.0);

        // A 2x2 canvas needs 16 bytes.
        assert_eq!(
            tree.set_canvas_pixels(canvas, 2, 2, vec![0; 15]),
            Err(TreeError::InvalidCanvas)
        );
        tree.set_canvas_pixels(canvas, 2, 2, vec![255; 16]).unwrap();
        match &tree.get(canvas).unwrap().kind {
            ViewKind::Canvas {
                width,
                height,
                pixels,
            } => {
                assert_eq!((*width, *height, pixels.len()), (2, 2, 16));
            }
            other => panic!("expected canvas, got {other:?}"),
        }
        assert_eq!(
            tree.set_canvas_pixels(label, 1, 1, vec![0; 4]),
            Err(TreeError::WrongKind(label))
        );
    }

    #[test]
    fn explicit_constraints_place_a_child_inside_its_parent() {
        let mut tree = ViewTree::new();
        let root = tree.create(ViewKind::Container);
        let button = tree.create(ViewKind::Button { title: "Go".into() });
        tree.add_subview(root, button).unwrap();
        tree.set_root(root).unwrap();
        tree.set_constraint(button, LayoutAttribute::Leading, 40.0).unwrap();
        tree.set_constraint(button, LayoutAttribute::Top, 100.0).unwrap();
        tree.set_constraint(button, LayoutAttribute::Width, 120.0).unwrap();
        tree.set_constraint(button, LayoutAttribute::Height, 30.0).unwrap();
        tree.layout(Rect { x: 0.0, y: 0.0, width: 390.0, height: 844.0 }).unwrap();

        let frame = tree.get(button).unwrap().frame;
        assert_eq!((frame.x, frame.y, frame.width, frame.height), (40.0, 100.0, 120.0, 30.0));
    }

    #[test]
    fn label_height_grows_with_wrapped_lines() {
        // 390 points fits 39 characters at the estimated width.
        assert_eq!(estimate_label_lines("short", 390.0), 1);
        let long = "What is the best way to test your application against over one hundred devices?";
        assert!(estimate_label_lines(long, 390.0) >= 2);
        assert_eq!(estimate_label_lines("", 390.0), 1);
    }

    #[test]
    fn text_backend_prints_tree() {
        let mut tree = ViewTree::new();
        let root = tree.create(ViewKind::Container);
        let label = tree.create(ViewKind::Label {
            text: "Hello".into(),
        });
        tree.add_subview(root, label).unwrap();
        tree.set_root(root).unwrap();
        tree.layout(Rect {
            x: 0.0,
            y: 0.0,
            width: 100.0,
            height: 100.0,
        })
        .unwrap();

        let mut backend = TextBackend::default();
        backend.present(&tree).unwrap();
        assert!(backend.output.contains("Label \"Hello\""));
    }
}
